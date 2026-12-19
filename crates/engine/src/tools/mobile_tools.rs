//! Mobile live hosts and the fused Study, from outside the app: iPhone and iOS Simulator
//! hosts through the stock Xcode tools (`simctl` for simulators, `devicectl` for devices),
//! screen capture plus hierarchy conversion into a redacted observation, the explorer's
//! pause-at-auth decision, and fusion of every source into one Study. Everything runs via
//! [`craft_anything_platform::process`] with closed stdin, deadlines and cancellation, and
//! returns evidence on the authority of the device. Raw hierarchy text is redacted before it
//! leaves this module; credentials are never read, stored or typed.

use super::native_common::spec;
use crate::mobile_study::{
    Explorer, ExplorerStep, FusedStudy, HandoffReason, ScreenObservation, StudySource, UiElement, classify_screen, fuse, redact_for_study, screen_key,
};
use crate::tool::{Ctx, Effects, Requires, ToolOutput, ToolSpec, Toolset, parse_params, schema_of};
use craft_anything_evidence::{Authority, Confidence, Coverage, Environment, ErrorCode, Evidence, EvidenceBuilder, Limitation, Location, Subject, ToolError};
use craft_anything_platform::process::Process;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

pub fn specs() -> Vec<ToolSpec> {
    vec![
        spec(
            "apple_hosts_list",
            "iPhone hosts",
            "List the iOS hosts this computer can observe: simulators (`xcrun simctl list devices -j`) and paired devices (`xcrun devicectl list devices -j`), each with its id, name, kind and state. Needs macOS with the Xcode command-line tools; a missing tool is reported as a limitation, never as an empty list passed off as success.",
            "See which iPhones and simulators can be watched.",
            Toolset::Apple,
            Effects::EVIDENCE | Effects::LAUNCHES_PROCESS,
            Requires::Nothing,
            schema_of::<Empty>,
            apple_hosts_list,
        ),
        spec(
            "apple_screen_capture",
            "Photograph an iPhone screen",
            "Observe one screen of the running app on a host from apple_hosts_list: for a simulator, a screenshot through `simctl io screenshot`; when a hierarchy JSON file from an on-host agent is given, its controls become the observation's elements. The observation is redacted (tokens, cookies, e-mail addresses and secure-field values never reach the Study) and classified for the explorer: sign-in, second-factor and paywall screens come back as a handoff to the person. Device screenshots are not available through stock Xcode tools and are reported as a limitation. Pair with app_explorer_observe to drive a traversal.",
            "Look at one screen of an iPhone app, safely.",
            Toolset::Apple,
            Effects::EVIDENCE | Effects::LAUNCHES_PROCESS | Effects::WRITES_FILESYSTEM,
            Requires::Nothing,
            schema_of::<CaptureParams>,
            apple_screen_capture,
        ),
        spec(
            "app_explorer_observe",
            "Explorer: next screen",
            "The automatic explorer's decision for one screen, from its title and controls: continue driving, or hand over to the person (sign-in, second factor, paywall). State is passed in and returned (visited screens, a pending handoff); while handed over, every screen keeps handing over until resume=true. The explorer never asks for, stores or types credentials.",
            "Decide whether traversal may continue or must pause for the person.",
            Toolset::Application,
            Effects::EVIDENCE,
            Requires::Nothing,
            schema_of::<ExploreParams>,
            app_explorer_observe,
        ),
        spec(
            "app_study_fuse",
            "Fuse the mobile Study",
            "Fuse observations from every source (supplied pictures, live sessions, the package itself) into one Study: each observation is redacted first, then fused with provenance per fact, live observation winning conflicts and losing evidence retained. Reads the observations JSON array from observations_path, writes the fused Study to output_path, and reports every conflict.",
            "Merge everything learned about a phone app into one study.",
            Toolset::Application,
            Effects::EVIDENCE | Effects::WRITES_FILESYSTEM,
            Requires::Nothing,
            schema_of::<FuseParams>,
            app_study_fuse,
        ),
        spec(
            "adb_screen_capture",
            "Photograph an Android screen",
            "Observe one screen of the running app on an Android phone or emulator: a screenshot (`screencap -p`) and the controls from `uiautomator dump` (label, role and frame per control), redacted (tokens, cookies, e-mail addresses and secure-field values never reach the Study) and classified for the explorer: sign-in, second-factor and paywall screens come back as a handoff to the person. Pair with app_explorer_observe and adb_tap to drive a traversal. Frame coordinates let the caller tap a control by its centre.",
            "Look at one screen of an Android app, safely.",
            Toolset::Adb,
            Effects::EVIDENCE | Effects::LAUNCHES_PROCESS | Effects::WRITES_FILESYSTEM,
            Requires::Nothing,
            schema_of::<AndroidCaptureParams>,
            adb_screen_capture,
        ),
        spec(
            "adb_tap",
            "Tap an Android screen",
            "Tap one point of an Android phone or emulator screen (`input tap x y`, coordinates within 0–10000). This changes the device: it is the traversal explorer's hand. It never types text and never enters credentials; a handoff screen is for the person, and traversal resumes through app_explorer_observe.",
            "Tap the phone screen where a traversal needs to go.",
            Toolset::Adb,
            Effects::EVIDENCE | Effects::LAUNCHES_PROCESS | Effects::MUTATES_DEVICE,
            Requires::Engine("adb"),
            schema_of::<TapParams>,
            adb_tap,
        ),
    ]
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum HostKind {
    Simulator,
    Device,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct IosHost {
    id: String,
    name: String,
    kind: HostKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// The simulators in `simctl list devices -j` output, skipping runtimes that are not
/// installed on this computer. Pure, so the shape stays testable without a Mac.
fn parse_simctl_devices(value: &Value) -> Vec<IosHost> {
    let mut hosts = Vec::new();
    let Some(runtimes) = value.get("devices").and_then(Value::as_object) else { return hosts };
    for (runtime, devices) in runtimes {
        let Some(devices) = devices.as_array() else { continue };
        let runtime_name = runtime.rsplit('.').next().unwrap_or(runtime).to_string();
        for device in devices {
            if device.get("isAvailable").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let Some(id) = device.get("udid").and_then(Value::as_str) else { continue };
            hosts.push(IosHost {
                id: id.to_string(),
                name: device.get("name").and_then(Value::as_str).unwrap_or("Simulator").to_string(),
                kind: HostKind::Simulator,
                state: device.get("state").and_then(Value::as_str).map(str::to_string),
                detail: Some(runtime_name.clone()),
            });
        }
    }
    hosts
}

/// The paired devices in `devicectl list devices -j` output. Pure, like the simulator parser.
fn parse_devicectl_devices(value: &Value) -> Vec<IosHost> {
    let mut hosts = Vec::new();
    let Some(devices) = value.get("devices").and_then(Value::as_array) else { return hosts };
    for device in devices {
        let hardware = device.get("hardwareProperties");
        let properties = device.get("deviceProperties");
        let id = hardware.and_then(|h| h.get("identifier")).and_then(Value::as_str).or_else(|| properties.and_then(|p| p.get("udid")).and_then(Value::as_str));
        let Some(id) = id else { continue };
        let name = properties
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .or_else(|| hardware.and_then(|h| h.get("productType")).and_then(Value::as_str))
            .unwrap_or("iPhone");
        hosts.push(IosHost {
            id: id.to_string(),
            name: name.to_string(),
            kind: HostKind::Device,
            state: device.get("connectionProperties").and_then(|c| c.get("tunnelState")).and_then(Value::as_str).map(str::to_string),
            detail: hardware.and_then(|h| h.get("platform")).and_then(Value::as_str).map(str::to_string),
        });
    }
    hosts
}

fn reason_words(reason: HandoffReason) -> &'static str {
    match reason {
        HandoffReason::SignIn => "sign-in",
        HandoffReason::SecondFactor => "second-factor",
        HandoffReason::Paywall => "paywall",
    }
}

fn wrong_os() -> ToolError {
    ToolError::new(ErrorCode::FeatureMissing, format!("iOS hosts need macOS and are not available on this host ({}).", craft_anything_evidence::host_triple()))
        .with_remediation("Run this on a macOS machine with the Xcode command-line tools installed.")
        .with_details(json!({"reason": "wrong_os", "host": craft_anything_evidence::host_triple()}))
}

fn xcrun_path() -> Result<PathBuf, ToolError> {
    craft_anything_platform::which::which("xcrun").ok_or_else(|| {
        ToolError::new(ErrorCode::EngineMissing, "xcrun was not found.")
            .with_remediation("Install the Xcode command-line tools (xcode-select --install) or Xcode.")
    })
}

fn cancel_of(ctx: &Ctx<'_>) -> craft_anything_platform::process::Cancel {
    let cancel = ctx.cancel.clone();
    std::sync::Arc::new(move || cancel.is_cancelled())
}

fn host_env(ctx: &Ctx<'_>) -> Environment {
    Environment {
        clean_room: ctx.session.clean_room(),
        engine: "xcrun".into(),
        engine_version: None,
        host: craft_anything_evidence::host_triple(),
        language_id: None,
    }
}

fn done(evidence: Evidence) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::evidence(evidence))
}

/// Run the Xcode tools, mapping a missing or failing program to an engine error whose
/// message names the command, like the other external-tool wrappers.
fn run_xcrun(ctx: &Ctx<'_>, args: &[&str]) -> Result<craft_anything_platform::process::Output, ToolError> {
    let xcrun = xcrun_path()?;
    Process::new(&xcrun)
        .args(args.iter().copied())
        .stdin(craft_anything_platform::process::StdinMode::Closed)
        .timeout(Duration::from_secs(120))
        .cancel(cancel_of(ctx))
        .label("xcrun")
        .run()
}

fn apple_hosts_list(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let _: Empty = parse_params(params)?;
    if !cfg!(target_os = "macos") {
        return Err(wrong_os());
    }
    let mut limitations = Vec::new();
    let mut hosts: Vec<IosHost> = Vec::new();

    match run_xcrun(ctx, &["simctl", "list", "devices", "-j"]) {
        Ok(out) if out.success => match serde_json::from_slice::<Value>(&out.stdout) {
            Ok(parsed) => hosts.extend(parse_simctl_devices(&parsed)),
            Err(error) => limitations
                .push(Limitation::new("simctl_output_unparsable", format!("`simctl list devices` output was not JSON ({error}); no simulators are listed."))),
        },
        Ok(out) => limitations.push(Limitation::new("simctl_list_failed", format!("`simctl list devices` failed: {}", out.stderr_text().trim()))),
        Err(error) => limitations.push(Limitation::new("simctl_unavailable", format!("`simctl` could not run: {}", error.message))),
    }

    match run_xcrun(ctx, &["devicectl", "list", "devices", "-j"]) {
        Ok(out) if out.success => match serde_json::from_slice::<Value>(&out.stdout) {
            Ok(parsed) => hosts.extend(parse_devicectl_devices(&parsed)),
            Err(error) => limitations.push(Limitation::new(
                "devicectl_output_unparsable",
                format!("`devicectl list devices` output was not JSON ({error}); no devices are listed."),
            )),
        },
        Ok(out) => limitations.push(Limitation::new(
            "devicectl_list_failed",
            format!("`devicectl list devices` failed (older Xcode has no devicectl): {}", out.stderr_text().trim()),
        )),
        Err(error) => limitations.push(Limitation::new("devicectl_unavailable", format!("`devicectl` could not run: {}", error.message))),
    }

    let simulators = hosts.iter().filter(|host| host.kind == HostKind::Simulator).count();
    let devices = hosts.len() - simulators;
    let booted = hosts.iter().filter(|host| host.state.as_deref() == Some("Booted")).count();
    let locations: Vec<Location> = hosts.iter().map(|host| Location::new("device", &host.id).with_label(host.name.clone())).collect();
    let summary = format!("{} iOS host(s): {simulators} simulator(s), {devices} device(s), {booted} booted.", hosts.len());
    let evidence = EvidenceBuilder::new("apple_hosts_list", Subject { kind: "engine".into(), sha256: None, name: Some("xcrun".into()) }, host_env(ctx))
        .params(json!({}))
        .authority(Authority::OutsideService)
        .confidence(Confidence::Observed)
        .result(json!({"hosts": hosts, "count": hosts.len(), "simulators": simulators, "devices": devices, "booted": booted}))
        .summary(summary)
        .locations(locations)
        .limitations(limitations)
        .coverage(Coverage::complete(hosts.len() as u64))
        .build()?;
    done(evidence)
}

// ---------------------------------------------------------------------------------------------
// Hierarchy conversion

const MAX_ELEMENTS: usize = 5000;
const MAX_DEPTH: usize = 32;
const MAX_HIERARCHY_BYTES: u64 = 64 * 1024 * 1024;

/// Flatten an on-host hierarchy JSON value into elements. Accepts an array, a wrapper
/// object holding one (`elements`, `children`, `nodes`, `hierarchy`), or nested elements
/// with `children`; each element's role is its `role`/`type`/`class` and its label its
/// `label`/`title`/`name`, its value its `value`/`text`. Anything else yields no elements
/// rather than guessing.
fn parse_hierarchy(value: &Value) -> Vec<UiElement> {
    let mut elements = Vec::new();
    collect_elements(value, 0, &mut elements);
    elements
}

fn collect_elements(value: &Value, depth: usize, elements: &mut Vec<UiElement>) {
    if elements.len() >= MAX_ELEMENTS || depth > MAX_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                collect_elements(item, depth, elements);
            }
        }
        Value::Object(entries) => {
            let text_of = |keys: &[&str]| keys.iter().find_map(|key| entries.get(*key)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let role = text_of(&["role", "type", "class", "kind"]).unwrap_or("element").to_string();
            let label = text_of(&["label", "title", "name", "text"]);
            if let Some(label) = label {
                elements.push(UiElement { role, label: label.to_string(), value: text_of(&["value", "currentValue"]).map(str::to_string), frame: None });
            }
            for key in ["children", "elements", "nodes", "hierarchy"] {
                if let Some(children) = entries.get(key) {
                    collect_elements(children, depth + 1, elements);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// Screen capture

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CaptureParams {
    /// Host id from apple_hosts_list (a simulator UDID or a device identifier).
    pub host_id: String,
    /// Whether the host is a simulator or a real device.
    #[serde(default = "default_host_kind")]
    pub kind: HostKind,
    /// The screen's name or title; the observation is filed under it.
    pub screen: String,
    /// Folder the screenshot is written to (absolute path).
    pub output_directory: String,
    /// On-host hierarchy JSON file (absolute path), when an agent on the host produced one.
    #[serde(default)]
    pub hierarchy_path: Option<String>,
    /// The screen's title, when it differs from `screen`.
    #[serde(default)]
    pub title: Option<String>,
    /// Source id this live session is filed under (provenance).
    #[serde(default)]
    pub source_id: Option<String>,
}

fn default_host_kind() -> HostKind {
    HostKind::Simulator
}

fn abs_dir(raw: &str, what: &str) -> Result<PathBuf, ToolError> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(ToolError::invalid(format!("{what} must be an absolute path: {raw}")).with_remediation("Pass an absolute path."));
    }
    Ok(path)
}

fn apple_screen_capture(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: CaptureParams = parse_params(params)?;
    if p.host_id.trim().is_empty() {
        return Err(ToolError::invalid("host_id must name a host from apple_hosts_list."));
    }
    if !cfg!(target_os = "macos") {
        return Err(wrong_os());
    }
    let output_dir = abs_dir(&p.output_directory, "output_directory")?;
    std::fs::create_dir_all(&output_dir).map_err(|error| ToolError::io(output_dir.display(), error))?;

    let mut limitations = Vec::new();
    let key = screen_key(&p.screen);
    let shot_name = format!("ios-{}.png", if key.is_empty() { "screen".to_string() } else { key.clone() });
    let shot_path = output_dir.join(&shot_name);
    let mut screenshot: Option<String> = None;
    match p.kind {
        HostKind::Simulator => {
            let shot_arg = shot_path.display().to_string();
            match run_xcrun(ctx, &["simctl", "io", &p.host_id, "screenshot", &shot_arg]) {
                Ok(out) if out.success && shot_path.is_file() => screenshot = Some(shot_path.display().to_string()),
                Ok(out) => {
                    limitations.push(Limitation::new("simulator_screenshot_failed", format!("`simctl io screenshot` failed: {}", out.stderr_text().trim())))
                }
                Err(error) => {
                    limitations.push(Limitation::new("simulator_screenshot_unavailable", format!("`simctl io screenshot` could not run: {}", error.message)))
                }
            }
        }
        HostKind::Device => limitations.push(Limitation::new(
            "device_screenshot_unavailable",
            "Stock Xcode tools cannot photograph a real device's screen; no screenshot was taken. A hierarchy file, if given, is still observed.",
        )),
    }

    let mut elements: Vec<UiElement> = Vec::new();
    if let Some(hierarchy_path) = &p.hierarchy_path {
        let path = abs_dir(hierarchy_path, "hierarchy_path")?;
        let bytes = craft_anything_platform::fs::read_file_capped(&path, MAX_HIERARCHY_BYTES)?;
        let parsed: Value =
            serde_json::from_slice(&bytes).map_err(|error| ToolError::new(ErrorCode::GarbledOutput, format!("{} was not JSON: {error}", path.display())))?;
        elements = parse_hierarchy(&parsed);
        if elements.is_empty() {
            limitations.push(Limitation::new(
                "hierarchy_empty",
                format!("{} held no recognisable elements (expected objects with a label, title or name).", path.display()),
            ));
        }
    }

    if screenshot.is_none() && p.hierarchy_path.is_none() {
        return Err(ToolError::new(ErrorCode::ProgramFailed, "No screen was observed: the screenshot failed and no hierarchy was given.")
            .with_remediation("Check the host is running (apple_hosts_list), or supply a hierarchy file from an on-host agent."));
    }

    let source_id = p.source_id.filter(|id| !id.trim().is_empty()).unwrap_or_else(|| "ios-live".to_string());
    let observation = redact_for_study(ScreenObservation {
        source_id: source_id.clone(),
        screen: p.screen.clone(),
        title: p.title.clone(),
        elements,
        screenshot,
        network: Vec::new(),
    });
    let step = classify_screen(observation.title.as_deref().unwrap_or(&p.screen), &observation.elements);
    let summary = match step {
        ExplorerStep::Continue => format!("Screen {} observed on {} ({} element(s)).", p.screen, p.host_id, observation.elements.len()),
        ExplorerStep::Handoff(reason) => format!(
            "Screen {} is a {} gate: traversal hands over to the person. {} element(s) observed on {}.",
            p.screen,
            reason_words(reason),
            observation.elements.len(),
            p.host_id
        ),
    };
    let evidence = EvidenceBuilder::new("apple_screen_capture", Subject { kind: "device".into(), sha256: None, name: Some(p.host_id.clone()) }, host_env(ctx))
        .params(json!({"host_id": p.host_id, "kind": p.kind, "screen": p.screen, "source_id": source_id}))
        .authority(Authority::OutsideService)
        .confidence(Confidence::Observed)
        .result(json!({"observation": observation, "explorer_step": step}))
        .summary(summary)
        .limitations(limitations)
        .coverage(Coverage::complete(1))
        .build()?;
    done(evidence)
}

// ---------------------------------------------------------------------------------------------
// Explorer decision and Study fusion

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExploreParams {
    /// The screen's name or title.
    pub screen: String,
    /// The screen's title, when it differs from `screen`.
    #[serde(default)]
    pub title: Option<String>,
    /// The controls currently on the screen.
    #[serde(default)]
    pub elements: Vec<UiElement>,
    /// Screens the explorer has already visited (keys).
    #[serde(default)]
    pub visited: Vec<String>,
    /// A handoff still in force from an earlier screen.
    #[serde(default)]
    pub pending_handoff: Option<HandoffReason>,
    /// The person passed the gate; clear any pending handoff before deciding.
    #[serde(default)]
    pub resume: bool,
}

fn app_explorer_observe(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: ExploreParams = parse_params(params)?;
    let mut explorer = Explorer { visited: p.visited, pending_handoff: p.pending_handoff };
    if p.resume {
        explorer.resume();
    }
    let classified = classify_screen(p.title.as_deref().unwrap_or(&p.screen), &p.elements);
    let key = screen_key(p.title.as_deref().unwrap_or(&p.screen));
    let step = explorer.observe(&key, classified);
    let summary = match step {
        ExplorerStep::Continue => format!("Explorer continues at {}.", p.screen),
        ExplorerStep::Handoff(reason) => format!("Explorer hands over at {} ({}); resume after the person passes.", p.screen, reason_words(reason)),
    };
    let evidence = EvidenceBuilder::new("app_explorer_observe", Subject { kind: "device".into(), sha256: None, name: Some(p.screen.clone()) }, host_env(ctx))
        .params(json!({"screen": p.screen, "resume": p.resume}))
        .authority(Authority::OutsideService)
        .confidence(Confidence::Observed)
        .result(json!({"step": step, "visited": explorer.visited, "pending_handoff": explorer.pending_handoff, "handed_over": explorer.handed_over()}))
        .summary(summary)
        .coverage(Coverage::complete(1))
        .build()?;
    done(evidence)
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FuseParams {
    /// Every source the observations came from.
    pub sources: Vec<StudySource>,
    /// JSON array file of observations (absolute path).
    pub observations_path: String,
    /// Where the fused Study JSON is written (absolute path).
    pub output_path: String,
}

fn app_study_fuse(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: FuseParams = parse_params(params)?;
    let observations_file = abs_dir(&p.observations_path, "observations_path")?;
    let bytes = craft_anything_platform::fs::read_file_capped(&observations_file, MAX_HIERARCHY_BYTES)?;
    let raw: Vec<ScreenObservation> = serde_json::from_slice(&bytes)
        .map_err(|error| ToolError::new(ErrorCode::GarbledOutput, format!("{} was not a JSON array of observations: {error}", observations_file.display())))?;
    let offered = raw.len();
    let observations: Vec<ScreenObservation> = raw.into_iter().map(redact_for_study).collect();
    let study: FusedStudy = fuse(p.sources.clone(), observations);
    let retained: usize = study.screens.iter().map(|screen| screen.observations.len()).sum();
    let dropped = offered - retained;

    let output_path = abs_dir(&p.output_path, "output_path")?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| ToolError::io(parent.display(), error))?;
    }
    let text = serde_json::to_string_pretty(&study).map_err(|error| ToolError::internal(format!("The fused Study could not be written as JSON: {error}")))?;
    craft_anything_platform::write_atomic(&output_path, text.as_bytes())?;

    let mut limitations = Vec::new();
    if dropped > 0 {
        limitations.push(Limitation::new(
            "observations_dropped",
            format!("{dropped} observation(s) named no declared source or had no usable screen and were left out of the Study."),
        ));
    }
    let summary = format!("Fused Study: {} screen(s) from {} source(s), {} conflict(s).", study.screens.len(), study.sources.len(), study.conflicts.len());
    let evidence =
        EvidenceBuilder::new("app_study_fuse", Subject { kind: "study".into(), sha256: None, name: Some(output_path.display().to_string()) }, host_env(ctx))
            .params(json!({"observations_path": p.observations_path, "output_path": p.output_path, "sources": p.sources.len()}))
            .authority(Authority::OutsideService)
            .confidence(Confidence::Observed)
            .result(json!({
                "study_path": output_path.display().to_string(),
                "screens": study.screens.len(),
                "conflicts": study.conflicts,
                "observations_offered": offered,
                "observations_retained": retained,
            }))
            .summary(summary)
            .limitations(limitations)
            .coverage(Coverage::complete(retained as u64))
            .build()?;
    done(evidence)
}

// ---------------------------------------------------------------------------------------------
// Android capture and tap (the mirror of the iOS capture, over adb)

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AndroidCaptureParams {
    /// Device serial from adb_devices_find (a phone or an emulator).
    pub serial: String,
    /// The screen's name or title; the observation is filed under it.
    pub screen: String,
    /// Folder the screenshot is written to (absolute path).
    pub output_directory: String,
    /// Source id this live session is filed under (provenance).
    #[serde(default)]
    pub source_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TapParams {
    /// Device serial from adb_devices_find.
    pub serial: String,
    /// Horizontal tap point, 0–10000.
    pub x: u32,
    /// Vertical tap point, 0–10000.
    pub y: u32,
}

fn adb_handle(ctx: &Ctx<'_>) -> Result<craft_anything_engines::adb::Adb, ToolError> {
    let path = super::external_disasm_tools::locate_as(ctx, "adb", ErrorCode::EngineMissing)?;
    Ok(craft_anything_engines::adb::Adb::new(path).cancel(cancel_of(ctx)))
}

fn android_env(ctx: &Ctx<'_>) -> Environment {
    Environment {
        clean_room: ctx.session.clean_room(),
        engine: "adb".into(),
        engine_version: None,
        host: craft_anything_evidence::host_triple(),
        language_id: None,
    }
}

/// Confirm the serial names an online device, with the same plain errors as the adb tools.
fn ensure_online(adb: &craft_anything_engines::adb::Adb, serial: &str) -> Result<(), ToolError> {
    let devices = adb.devices()?;
    match devices.iter().find(|device| device.serial == serial) {
        Some(device) if device.is_online() => Ok(()),
        Some(device) if device.state == "unauthorized" => {
            Err(ToolError::new(ErrorCode::NoPermission, format!("Device {serial} has not authorised this computer."))
                .with_remediation("On the phone, accept the USB debugging prompt, then try again."))
        }
        Some(device) => Err(ToolError::new(ErrorCode::NotFound, format!("Device {serial} is {}, not ready.", device.state))),
        None => Err(ToolError::new(ErrorCode::NotFound, format!("No device or emulator with serial {serial} is attached."))
            .with_remediation("Run adb_devices_find to see what is attached.")),
    }
}

/// Unescape the XML entities `uiautomator dump` emits in attribute values.
fn xml_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()));
                code.and_then(char::from_u32)
            }
        };
        match decoded {
            Some(ch) => out.push(ch),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn parse_bounds(bounds: &str) -> Option<[f64; 4]> {
    let numbers: Vec<f64> = bounds.split(|ch: char| !ch.is_ascii_digit() && ch != '-' && ch != '.').filter_map(|part| part.parse().ok()).collect();
    if numbers.len() == 4 { Some([numbers[0], numbers[1], numbers[2], numbers[3]]) } else { None }
}

/// The labelled controls in `uiautomator dump` XML: each `<node>` with text or a content
/// description, its class short name as role, and its bounds as frame. Bounded and
/// quote-aware; anything unrecognisable is skipped, never guessed.
fn parse_uiautomator(xml: &str) -> Vec<UiElement> {
    let mut elements = Vec::new();
    let bytes = xml.as_bytes();
    let mut cursor = 0;
    while elements.len() < MAX_ELEMENTS {
        let Some(open) = xml[cursor..].find("<node") else { break };
        let start = cursor + open + "<node".len();
        if bytes.get(start).is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_') {
            cursor = start;
            continue;
        }
        // Find the end of this tag, respecting quoted attribute values.
        let mut end = start;
        let mut quoted = false;
        while end < bytes.len() {
            match bytes[end] {
                b'"' => quoted = !quoted,
                b'>' if !quoted => break,
                _ => {}
            }
            end += 1;
        }
        if end >= bytes.len() {
            break;
        }
        let attributes = &xml[start..end];
        let attribute = |name: &str| -> String {
            let needle = format!(" {name}=\"");
            let Some(at) = attributes.find(&needle) else { return String::new() };
            let value_start = at + needle.len();
            let value_end = attributes[value_start..].find('"').map_or(attributes.len(), |offset| value_start + offset);
            xml_unescape(&attributes[value_start..value_end])
        };
        let label = {
            let text = attribute("text");
            if text.trim().is_empty() { attribute("content-desc") } else { text }
        };
        if !label.trim().is_empty() {
            let class = attribute("class");
            let role = class.rsplit('.').next().filter(|short| !short.is_empty()).unwrap_or("element").to_string();
            elements.push(UiElement { role, label: label.trim().to_string(), value: None, frame: parse_bounds(&attribute("bounds")) });
        }
        cursor = end + 1;
    }
    elements
}

fn adb_screen_capture(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: AndroidCaptureParams = parse_params(params)?;
    let serial = craft_anything_engines::adb::validate_serial(&p.serial)?;
    let adb = adb_handle(ctx)?;
    ensure_online(&adb, serial)?;

    let output_dir = abs_dir(&p.output_directory, "output_directory")?;
    std::fs::create_dir_all(&output_dir).map_err(|error| ToolError::io(output_dir.display(), error))?;
    let mut limitations = Vec::new();

    let shot_path = output_dir.join(format!("adb-{}.png", {
        let key = screen_key(&p.screen);
        if key.is_empty() { "screen".to_string() } else { key }
    }));
    let mut screenshot: Option<String> = None;
    match adb.exec_out(serial, "screencap -p") {
        Ok(out) if out.stdout.len() >= 8 && out.stdout.get(1..4) == Some(b"PNG") => {
            craft_anything_platform::write_atomic(&shot_path, &out.stdout)?;
            screenshot = Some(shot_path.display().to_string());
        }
        Ok(out) => limitations.push(Limitation::new("android_screenshot_failed", format!("`screencap -p` did not return a PNG: {}", out.stderr_text().trim()))),
        Err(error) => limitations.push(Limitation::new("android_screenshot_unavailable", format!("`screencap -p` could not run: {}", error.message))),
    }

    let mut elements: Vec<UiElement> = Vec::new();
    match adb.shell(serial, "uiautomator dump /sdcard/window_dump.xml") {
        Ok(_) => match adb.exec_out(serial, "cat /sdcard/window_dump.xml") {
            Ok(out) if out.success => {
                elements = parse_uiautomator(&out.stdout_text());
                if out.stdout_truncated {
                    limitations
                        .push(Limitation::new("hierarchy_truncated", "The hierarchy dump was truncated by the output cap; later controls may be missing."));
                }
                if elements.is_empty() {
                    limitations.push(Limitation::new("hierarchy_empty", "The hierarchy dump held no labelled controls."));
                }
            }
            Ok(out) => limitations.push(Limitation::new("hierarchy_read_failed", format!("Reading the hierarchy dump failed: {}", out.stderr_text().trim()))),
            Err(error) => limitations.push(Limitation::new("hierarchy_unavailable", format!("Reading the hierarchy dump could not run: {}", error.message))),
        },
        Err(error) => limitations.push(Limitation::new("hierarchy_unavailable", format!("`uiautomator dump` could not run: {}", error.message))),
    }

    if screenshot.is_none() && elements.is_empty() {
        return Err(ToolError::new(ErrorCode::ProgramFailed, "No screen was observed: the screenshot failed and no controls were read.")
            .with_remediation("Check the device is awake and unlocked (adb_devices_find), then try again."));
    }

    let source_id = p.source_id.filter(|id| !id.trim().is_empty()).unwrap_or_else(|| "android-live".to_string());
    let observation =
        redact_for_study(ScreenObservation { source_id: source_id.clone(), screen: p.screen.clone(), title: None, elements, screenshot, network: Vec::new() });
    let step = classify_screen(&p.screen, &observation.elements);
    let summary = match step {
        ExplorerStep::Continue => format!("Screen {} observed on {} ({} element(s)).", p.screen, serial, observation.elements.len()),
        ExplorerStep::Handoff(reason) => format!(
            "Screen {} is a {} gate: traversal hands over to the person. {} element(s) observed on {}.",
            p.screen,
            reason_words(reason),
            observation.elements.len(),
            serial
        ),
    };
    let evidence =
        EvidenceBuilder::new("adb_screen_capture", Subject { kind: "device".into(), sha256: None, name: Some(serial.to_string()) }, android_env(ctx))
            .params(json!({"serial": serial, "screen": p.screen, "source_id": source_id}))
            .authority(Authority::OutsideService)
            .confidence(Confidence::Observed)
            .result(json!({"observation": observation, "explorer_step": step}))
            .summary(summary)
            .limitations(limitations)
            .coverage(Coverage::complete(1))
            .build()?;
    done(evidence)
}

fn adb_tap(ctx: &mut Ctx<'_>, params: Value) -> Result<ToolOutput, ToolError> {
    let p: TapParams = parse_params(params)?;
    let serial = craft_anything_engines::adb::validate_serial(&p.serial)?;
    if p.x > 10_000 || p.y > 10_000 {
        return Err(ToolError::invalid(format!("Tap point ({}, {}) is outside the screen bounds 0–10000.", p.x, p.y)));
    }
    let adb = adb_handle(ctx)?;
    ensure_online(&adb, serial)?;
    let out = adb.shell(serial, &format!("input tap {} {}", p.x, p.y))?;
    if !out.success {
        return Err(ToolError::new(ErrorCode::ProgramFailed, format!("`input tap` failed: {}", out.stderr_text().trim()))
            .with_remediation("Check the device is awake and unlocked, then try again."));
    }
    let evidence = EvidenceBuilder::new("adb_tap", Subject { kind: "device".into(), sha256: None, name: Some(serial.to_string()) }, android_env(ctx))
        .params(json!({"serial": serial, "x": p.x, "y": p.y}))
        .authority(Authority::OutsideService)
        .confidence(Confidence::Observed)
        .result(json!({"tapped": [p.x, p.y]}))
        .summary(format!("Tapped ({}, {}) on {serial}.", p.x, p.y))
        .coverage(Coverage::complete(1))
        .build()?;
    done(evidence)
}

#[cfg(test)]
mod tests {
    use super::super::native_common::test_support::{call, call_err};
    use super::*;
    use crate::mobile_study::InputMode;

    fn engine() -> crate::Engine {
        crate::Engine::new(crate::testing::session())
    }

    #[test]
    fn simctl_parser_keeps_available_devices_per_runtime() {
        let value = json!({
            "devices": {
                "com.apple.CoreSimulator.SimRuntime.iOS-17-2": [
                    {"udid": "AAAAAAAA-1111", "name": "iPhone 15", "state": "Booted", "isAvailable": true},
                    {"udid": "BBBBBBBB-2222", "name": "iPad", "state": "Shutdown", "isAvailable": false},
                ],
                "com.apple.CoreSimulator.SimRuntime.watchOS-10-0": [
                    {"udid": "CCCCCCCC-3333", "name": "Watch", "state": "Shutdown", "isAvailable": true},
                ],
            }
        });
        let hosts = parse_simctl_devices(&value);
        assert_eq!(hosts.len(), 2, "unavailable runtimes are skipped");
        assert!(hosts.iter().any(|host| host.id == "AAAAAAAA-1111" && host.state.as_deref() == Some("Booted")));
        assert!(hosts.iter().all(|host| host.kind == HostKind::Simulator));
        assert!(hosts.iter().any(|host| host.detail.as_deref() == Some("watchOS-10-0")));
    }

    #[test]
    fn devicectl_parser_reads_identifier_name_and_tunnel_state() {
        let value = json!({
            "devices": [
                {
                    "hardwareProperties": {"identifier": "00008110-AAAA", "platform": "iOS", "productType": "iPhone15,2"},
                    "deviceProperties": {"name": "Alex's iPhone", "udid": "00008110-AAAA"},
                    "connectionProperties": {"tunnelState": "connected", "transportType": "wired"},
                },
                {"deviceProperties": {"name": "No identifiers"}},
            ]
        });
        let hosts = parse_devicectl_devices(&value);
        assert_eq!(hosts.len(), 1, "a device with no identifier is skipped, not invented");
        assert_eq!(hosts[0].id, "00008110-AAAA");
        assert_eq!(hosts[0].name, "Alex's iPhone");
        assert_eq!(hosts[0].state.as_deref(), Some("connected"));
    }

    #[test]
    fn hierarchy_parser_flattens_nested_elements() {
        let value = json!({
            "elements": [
                {"role": "button", "label": "Play"},
                {"type": "staticText", "text": "Now playing", "children": [{"title": "Song A", "value": "A"}]},
                {"unrelated": 42},
            ]
        });
        let elements = parse_hierarchy(&value);
        let labels: Vec<&str> = elements.iter().map(|element| element.label.as_str()).collect();
        assert_eq!(labels, vec!["Play", "Now playing", "Song A"]);
        assert_eq!(elements[2].value.as_deref(), Some("A"));
        assert!(parse_hierarchy(&json!({"nope": true})).is_empty());
    }

    /// The explorer tool is hardware-free: it classifies, sticks at a gate, and resumes
    /// only when told the person passed.
    #[test]
    fn explorer_tool_hands_over_at_sign_in_and_resumes() {
        let e = engine();
        let at_gate = call(&e, "app_explorer_observe", json!({"screen": "Welcome back", "elements": [{"role": "secure-field", "label": "Password"}]}));
        assert_eq!(at_gate["result"]["step"]["handoff"], "sign-in");
        assert_eq!(at_gate["result"]["handed_over"], true);

        let still = call(&e, "app_explorer_observe", json!({"screen": "Home", "visited": at_gate["result"]["visited"], "pending_handoff": "sign-in"}));
        assert_eq!(still["result"]["step"]["handoff"], "sign-in", "a pending handoff sticks across screens");

        let resumed =
            call(&e, "app_explorer_observe", json!({"screen": "Home", "visited": still["result"]["visited"], "pending_handoff": "sign-in", "resume": true}));
        assert_eq!(resumed["result"]["step"], "continue");
        assert_eq!(resumed["result"]["handed_over"], false);
    }

    /// Fusion through the tool: secrets in the offered observations never reach the Study
    /// file, live wins the conflict, and both are reported.
    #[test]
    fn fuse_tool_redacts_wins_live_and_reports_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let observations_path = dir.path().join("observations.json");
        let output_path = dir.path().join("study.json");
        std::fs::write(
            &observations_path,
            serde_json::to_string(&[
                json!({"source_id": "shots", "screen": "Home", "title": "Old Home"}),
                json!({"source_id": "live-1", "screen": "Home", "title": "Home", "network": [{"method": "GET", "url": "https://api.example.test/feed?token=topsecret123"}]}),
            ])
            .unwrap(),
        )
        .unwrap();
        let e = engine();
        let body = call(
            &e,
            "app_study_fuse",
            json!({
                "sources": [
                    {"id": "shots", "mode": InputMode::Supplied, "label": "supplied pictures"},
                    {"id": "live-1", "mode": InputMode::Live, "label": "simulator session"},
                ],
                "observations_path": observations_path.display().to_string(),
                "output_path": output_path.display().to_string(),
            }),
        );
        assert_eq!(body["result"]["screens"], 1);
        assert_eq!(body["result"]["conflicts"].as_array().unwrap().len(), 1);
        let study_text = std::fs::read_to_string(&output_path).unwrap();
        assert!(!study_text.contains("topsecret123"), "a token reached the Study file: {study_text}");
        assert!(study_text.contains("Home"), "the live title is in the Study");
    }

    /// Bad params fail before any host is touched, on every operating system.
    #[test]
    fn capture_rejects_an_empty_host_id() {
        let e = engine();
        let error = call_err(&e, "apple_screen_capture", json!({"host_id": "  ", "screen": "Home", "output_directory": "/tmp/craft-ios-capture-test"}));
        assert!(error.message.contains("host_id"), "unexpected error: {}", error.message);
    }

    #[test]
    fn uiautomator_parser_reads_labels_roles_frames_and_entities() {
        let xml = r#"<?xml version="1.0"?><hierarchy rotation="0"><node index="0" text="" resource-id="" class="android.widget.FrameLayout" bounds="[0,0][1080,2400]"><node index="1" text="Play &amp; Go" resource-id="id/play" class="android.widget.Button" content-desc="" bounds="[24,40][400,160]" /><node index="2" text="" class="android.widget.ImageButton" content-desc="Settings &quot;gear&quot;" bounds="[900,40][1040,160]" /><node index="3" text="" class="android.view.View" bounds="[0,0][10,10]" /></node></hierarchy>"#;
        let elements = parse_uiautomator(xml);
        assert_eq!(elements.len(), 2, "unlabelled nodes are skipped: {elements:?}");
        assert_eq!(elements[0].label, "Play & Go");
        assert_eq!(elements[0].role, "Button");
        assert_eq!(elements[0].frame, Some([24.0, 40.0, 400.0, 160.0]));
        assert_eq!(elements[1].label, "Settings \"gear\"");
        assert_eq!(elements[1].role, "ImageButton");
    }

    /// Tap validation happens before adb is located, so it holds on any machine.
    #[test]
    fn tap_rejects_out_of_range_points_and_bad_serials() {
        let e = engine();
        let error = call_err(&e, "adb_tap", json!({"serial": "emulator-5554", "x": 20_000, "y": 10}));
        // Without adb installed the engine refuses first; with it, the bounds rule speaks.
        assert!(error.message.contains("outside") || error.message.contains("adb"), "unexpected error: {}", error.message);
        let error = call_err(&e, "adb_screen_capture", json!({"serial": "not a serial!", "screen": "Home", "output_directory": "/tmp/x"}));
        assert!(!error.message.is_empty());
    }

    #[test]
    fn fuse_rejects_relative_paths() {
        let e = engine();
        let error = call_err(&e, "app_study_fuse", json!({"sources": [], "observations_path": "relative.json", "output_path": "/tmp/study.json"}));
        assert!(error.message.contains("absolute"), "unexpected error: {}", error.message);
    }
}
