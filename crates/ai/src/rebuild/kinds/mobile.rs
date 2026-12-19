//! Phone apps: cloned from the fused Study (supplied pictures, live observation and the
//! package itself, merged with provenance). The Ready gate builds the clone with Xcode,
//! runs it in the iOS Simulator, and compares the launched screen against every studied
//! screen picture; screens the gate could not reach or read are unknowns, never passes.

use super::*;
use craft_anything_engine::mobile_study::{FusedScreen, FusedStudy, UiElement};
use craft_anything_engine::tools::web_common::{Image, decode_picture};
use craft_anything_engine::workspace::Claim;
use craft_anything_platform::process::{Process, StdinMode};
use std::collections::BTreeSet;

pub struct MobileKind;

/// What every mobile brief asks for, so the gate and the Study mean the same thing.
pub const STUDY_BRIEF: &str = "This is a phone app. capture/study.json is the fused Study: every screen the original has, with its picture, its controls and their values, and where each fact was seen. Recreate every studied screen in app/ with the same visible text and controls. Where the Study reports a conflict, two sources disagreed: follow the live account (the losing evidence is kept in the Study for reference). Secrets are already removed from the Study; never ask for, store or type credentials — a sign-in or paywall screen is reproduced as a screen with local stand-in state, not a real account. After each build Craft Anything builds the clone, runs it in the iOS Simulator or on an Android emulator or device, and compares the launched screen with the studied screens; fix every mismatch it reports and build again until the checks pass.";

impl MobileKind {
    pub const ID: &'static str = "mobile";
}

/// Words that ask for a phone app by name.
const PHONE_WORDS: &[&str] = &[" iphone app ", " ios app ", " android app ", " mobile app ", " phone app ", " ipa ", " apk "];

/// Words that ask for the Android stack by name.
const COMPOSE_WORDS: &[&str] = &[" jetpack compose ", " compose android ", " android compose ", " kotlin android "];

/// Whether detection context points at Android (words, or an `.apk` target).
fn is_android_cx(cx: &DetectCx) -> bool {
    if COMPOSE_WORDS.iter().any(|word| cx.words.contains(word)) || cx.words.contains(" android app ") || cx.words.contains(" apk ") {
        return true;
    }
    matches!(cx.target, TargetRef::Local { path } if path.to_string_lossy().to_lowercase().ends_with(".apk"))
}

/// Whether this project is an Android clone (its stack, or an `.apk` target).
fn is_android_project(ws: &Workspace) -> bool {
    ws.manifest.stack == "Jetpack Compose"
        || matches!(&ws.manifest.target, TargetRef::Local { path } if path.to_string_lossy().to_lowercase().ends_with(".apk"))
}

impl TargetKind for MobileKind {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn words(&self) -> KindWords {
        KindWords {
            button: "Open the app",
            icon: "smartphone",
            ready: "Your phone app is ready",
            change_hint: "Ask for a change, e.g. \"add a settings screen\" or \"bigger buttons\"",
        }
    }

    fn detect(&self, cx: &DetectCx) -> Option<u32> {
        let mut best: Option<u32> = None;
        let mut offer = |score: u32| best = Some(best.map_or(score, |held| held.max(score)));
        if let TargetRef::Local { path } = cx.target {
            let lower = path.to_string_lossy().to_lowercase();
            if lower.ends_with(".ipa") || lower.ends_with(".apk") {
                offer(95);
            } else if lower.ends_with(".app") {
                offer(85);
            }
        }
        if cx.stack == "SwiftUI" || cx.stack == "Jetpack Compose" {
            offer(80);
        }
        if PHONE_WORDS.iter().any(|word| cx.words.contains(word)) {
            offer(70);
        }
        if cx.words.contains(" swiftui ") || cx.words.contains(" swift ui ") {
            offer(85);
        }
        best
    }

    fn default_stack(&self, cx: &DetectCx) -> &'static str {
        if is_android_cx(cx) { "Jetpack Compose" } else { "SwiftUI" }
    }

    fn named_stack(&self, cx: &DetectCx) -> Option<&'static str> {
        if cx.words.contains(" swiftui ") || cx.words.contains(" swift ui ") {
            Some("SwiftUI")
        } else if COMPOSE_WORDS.iter().any(|word| cx.words.contains(word)) {
            Some("Jetpack Compose")
        } else {
            None
        }
    }

    fn goal(&self) -> &'static str {
        "a phone app with the same screens and behaviour as the original"
    }

    fn brief_sections(&self, cx: &BriefCx) -> Vec<String> {
        if cx.ws.manifest.own_project() {
            return Vec::new();
        }
        let mut sections = vec![STUDY_BRIEF.to_string()];
        if cx.deep && matches!(cx.ws.manifest.target, TargetRef::Local { .. }) {
            sections.push(
                "In Deep mode the package itself was studied statically, and its account is the binary source in capture/study.json. You may look inside the original bundle kept at capture/original-bundle/ with the apple_* or android_* tools (Info.plist, nib screens, asset catalogs, manifest and resources) to check names and screens; write your own code and assets, never copy the original's."
                    .to_string(),
            );
        }
        sections
    }

    fn self_screenshots(&self) -> bool {
        false
    }

    fn pictured(&self, _ws: &Workspace) -> bool {
        false
    }

    fn checks(&self, ws: &Workspace) -> Vec<Box<dyn Check>> {
        if is_android_project(ws) { vec![Box::new(EmulatorReadyCheck)] } else { vec![Box::new(SimulatorReadyCheck)] }
    }
}

/// How alike the launched clone and the studied screens are, as claims and unknowns.
/// A screen matches only as the launched screen; every other studied screen is reported
/// as not reached, and unread hierarchy as unknown — missing evidence never counts alike.
pub struct GateComparison {
    pub claims: Vec<Claim>,
    pub unknowns: Vec<String>,
    pub similarity: Option<f64>,
    pub matched: Option<String>,
}

/// Compare the clone's launched screenshot (and its controls, when they could be read)
/// with every studied screen. `base` resolves the Study's relative picture references.
pub fn compare_screens(studied: &[FusedScreen], base: &Path, shot: Option<&Image>, clone_elements: &[UiElement], bar: f64) -> GateComparison {
    let mut claims = Vec::new();
    let mut unknowns = Vec::new();
    let mut scores: Vec<(String, f64)> = Vec::new();
    for screen in studied {
        let pictures: Vec<PathBuf> = screen
            .screenshots
            .iter()
            .map(|shot| {
                let path = PathBuf::from(&shot.value);
                if path.is_absolute() { path } else { base.join(path) }
            })
            .collect();
        if pictures.is_empty() {
            unknowns.push(format!("Screen “{}” has no studied picture to compare.", screen.key));
            continue;
        }
        let Some(shot) = shot else {
            unknowns.push(format!("Screen “{}” could not be compared: the clone's launch was not pictured.", screen.key));
            continue;
        };
        match screenshot::picture_likeness(shot, &pictures) {
            screenshot::Likeness::Best { score, .. } => scores.push((screen.key.clone(), score)),
            screenshot::Likeness::Unreadable => unknowns.push(format!("Screen “{}” has a studied picture that could not be read.", screen.key)),
            screenshot::Likeness::NoPictures => unknowns.push(format!("Screen “{}” has no studied picture to compare.", screen.key)),
        }
    }
    let matched = scores.iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal)).map(|(key, score)| (key.clone(), *score));
    let similarity = matched.as_ref().map(|(_, score)| *score);
    for screen in studied {
        let Some((_, score)) = scores.iter().find(|(key, _)| key == &screen.key) else { continue };
        let is_matched = matched.as_ref().is_some_and(|(key, _)| key == &screen.key);
        if is_matched {
            claims.push(Claim::new(
                format!("Screen “{}” looks like the original", screen.key),
                *score >= bar,
                if *score >= bar { String::new() } else { format!("It looks about {score:.0}% alike; the gate needs {bar:.0}%.") },
            ));
        } else {
            let launched = matched.as_ref().map_or_else(|| "none".to_string(), |(key, _)| key.clone());
            claims.push(Claim::new(
                format!("Screen “{}” looks like the original", screen.key),
                false,
                format!("The launched screen matches “{launched}” instead; this screen was not reached."),
            ));
        }
        if is_matched {
            if clone_elements.is_empty() {
                unknowns.push(format!("Screen “{}” controls could not be compared: the clone's hierarchy could not be read on the Simulator.", screen.key));
            } else {
                let ours: BTreeSet<String> =
                    clone_elements.iter().map(|element| element.label.trim().to_lowercase()).filter(|label| !label.is_empty()).collect();
                let missing: Vec<&str> = screen
                    .elements
                    .iter()
                    .map(|element| element.label.trim())
                    .filter(|label| !label.is_empty() && !ours.contains(&label.to_lowercase()))
                    .collect();
                claims.push(Claim::new(
                    format!("Screen “{}” controls match", screen.key),
                    missing.is_empty(),
                    if missing.is_empty() { String::new() } else { format!("Missing controls: {}.", missing.join(", ")) },
                ));
            }
        } else if !clone_elements.is_empty() {
            unknowns.push(format!("Screen “{}” controls could not be compared: the screen was not reached.", screen.key));
        }
    }
    GateComparison { claims, unknowns, similarity, matched: matched.map(|(key, _)| key) }
}

/// The last non-empty lines of a program's output, for a failure note.
fn tail_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines.get(lines.len().saturating_sub(count)..).unwrap_or_default().join("\n")
}

/// Run a program for the gate, honouring the round's pause and time limit through the stop.
fn run_gate_program(cx: &CheckCx, program: &Path, args: &[String], timeout_secs: u64) -> Result<(bool, String), ToolError> {
    let stop = cx.stop();
    let out = Process::new(program)
        .args(args.iter().map(String::as_str))
        .stdin(StdinMode::Closed)
        .timeout(Duration::from_secs(timeout_secs))
        .cancel_when(move || stop.paused() || stop.expired())
        .label(program.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "program".into()))
        .run()?;
    let mut text = out.stderr_text();
    if text.trim().is_empty() {
        text = out.stdout_text();
    }
    Ok((out.success, text))
}

fn failed(cx: &CheckCx, note: String, unknowns: Vec<String>) -> Result<CheckResult, ToolError> {
    failed_id(SimulatorReadyCheck::ID, cx, note, unknowns)
}

fn failed_id(id: &str, cx: &CheckCx, note: String, unknowns: Vec<String>) -> Result<CheckResult, ToolError> {
    Ok(CheckResult { unknowns, ..CheckResult::new(id, cx.round, false, note) })
}

/// Load the fused Study both Ready gates compare against, or the failed result that says
/// why there is nothing to compare yet.
fn load_gate_study(cx: &CheckCx, capture: &Path, id: &str) -> Result<FusedStudy, CheckResult> {
    let study_path = capture.join("study.json");
    let study: FusedStudy = match std::fs::read(&study_path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(study) => study,
            Err(error) => {
                return Err(CheckResult {
                    unknowns: vec!["studied screens".into()],
                    ..CheckResult::new(
                        id,
                        cx.round,
                        false,
                        format!(
                            "The Study at capture/study.json could not be read ({error}), so no screen can be compared. Re-run the study, then build again."
                        ),
                    )
                });
            }
        },
        Err(_) => {
            return Err(CheckResult {
                unknowns: vec!["studied screens".into()],
                ..CheckResult::new(
                    id,
                    cx.round,
                    false,
                    "Nothing has been studied yet (capture/study.json is missing), so no screen can be compared. Study the original first, then build again."
                        .to_string(),
                )
            });
        }
    };
    if study.screens.is_empty() {
        return Err(CheckResult {
            unknowns: vec!["studied screens".into()],
            ..CheckResult::new(
                id,
                cx.round,
                false,
                "The Study holds no screens, so the clone has nothing to match. Study the original's screens first, then build again.".to_string(),
            )
        });
    }
    Ok(study)
}

/// The Ready gate for a phone clone: build with Xcode, install and launch in the iOS
/// Simulator, photograph the launched screen, and compare it with every studied screen.
/// Anything that could not be built, run or compared is a failure or an unknown with a
/// plain reason — never a pass dressed up as success.
pub struct SimulatorReadyCheck;

impl SimulatorReadyCheck {
    pub const ID: &'static str = "mobile_ready";
}

impl Check for SimulatorReadyCheck {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn run(&self, cx: &mut CheckCx) -> Result<CheckResult, ToolError> {
        let capture = cx.ws.capture_dir();
        let study = match load_gate_study(cx, &capture, Self::ID) {
            Ok(study) => study,
            Err(result) => return Ok(result),
        };

        let Some(xcodebuild) = craft_anything_platform::which::which("xcodebuild") else {
            return failed(
                cx,
                "Xcode tools were not found on this computer, so the clone cannot be built or run in the Simulator. Install Xcode (or the Xcode command-line tools with the iOS Simulator runtimes), then build again.".into(),
                vec!["built with Xcode".into(), "run in the iOS Simulator".into()],
            );
        };
        let app_dir = cx.ws.app_dir();
        let project = std::fs::read_dir(&app_dir)
            .ok()
            .and_then(|entries| entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "xcodeproj")).min())
            .ok_or_else(|| "No Xcode project (.xcodeproj) found in app/ yet.".to_string());
        let project = match project {
            Ok(project) => project,
            Err(note) => return failed(cx, note, vec!["built with Xcode".into()]),
        };
        let scheme = project.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        let round_dir = cx.ws.root.join("checks").join(format!("round-{}", cx.round));
        std::fs::create_dir_all(&round_dir).map_err(|error| ToolError::io(round_dir.display(), error))?;
        let derived = round_dir.join("derived-ios");
        let build_args = [
            "build".to_string(),
            "-project".into(),
            project.display().to_string(),
            "-scheme".into(),
            scheme,
            "-destination".into(),
            "generic/platform=iOS Simulator".into(),
            "-derivedDataPath".into(),
            derived.display().to_string(),
        ];
        let (built, build_out) = run_gate_program(cx, &xcodebuild, &build_args, 900)?;
        if !built {
            return failed(cx, format!("Build failed: {}", tail_lines(&build_out, 6)), vec!["built with Xcode".into()]);
        }
        let built_app = std::fs::read_dir(derived.join("Build/Products")).ok().and_then(|products| {
            let mut apps: Vec<PathBuf> = products
                .flatten()
                .filter_map(|product| std::fs::read_dir(product.path()).ok())
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
                .collect();
            apps.sort();
            apps.into_iter().next()
        });
        let Some(built_app) = built_app else {
            return failed(cx, "The build succeeded but produced no .app to run in the Simulator.".into(), vec!["run in the iOS Simulator".into()]);
        };

        let xcrun = craft_anything_platform::which::which("xcrun");
        let Some(simctl_host) = simulator_host(cx) else {
            return failed(
                cx,
                "No iOS Simulator is available on this computer, so the clone cannot be run. Install an iOS Simulator runtime in Xcode, then build again."
                    .into(),
                vec!["run in the iOS Simulator".into()],
            );
        };
        let xcrun = xcrun.unwrap_or_else(|| PathBuf::from("xcrun"));
        let simctl = |cx: &CheckCx, args: &[String], timeout: u64| run_gate_program(cx, &xcrun, &args, timeout);
        // Booting an already-booted simulator fails harmlessly; bootstatus below is the wait that decides.
        let _ = simctl(cx, &["simctl".into(), "boot".into(), simctl_host.clone()], 120);
        let (booted, boot_out) = simctl(cx, &["simctl".into(), "bootstatus".into(), simctl_host.clone(), "-b".into()], 300)?;
        if !booted {
            return failed(cx, format!("The iOS Simulator did not finish starting: {}", tail_lines(&boot_out, 3)), vec!["run in the iOS Simulator".into()]);
        }
        let (installed, install_out) = simctl(cx, &["simctl".into(), "install".into(), simctl_host.clone(), built_app.display().to_string()], 300)?;
        if !installed {
            return failed(
                cx,
                format!("The clone could not be installed in the Simulator: {}", tail_lines(&install_out, 3)),
                vec!["installed in the Simulator".into()],
            );
        }
        let Some(bundle_id) = bundle_identifier(&built_app) else {
            return failed(
                cx,
                "The built app's bundle identifier could not be read from its Info.plist, so it cannot be launched.".into(),
                vec!["run in the iOS Simulator".into()],
            );
        };
        let (launched, launch_out) = simctl(cx, &["simctl".into(), "launch".into(), simctl_host.clone(), bundle_id], 120)?;
        if !launched {
            return failed(cx, format!("The clone did not launch in the Simulator: {}", tail_lines(&launch_out, 3)), vec!["launched in the Simulator".into()]);
        }
        std::thread::sleep(Duration::from_secs(2));
        let shot_path = round_dir.join("ios-launch.png");
        let (shot_ok, _shot_out) = simctl(cx, &["simctl".into(), "io".into(), simctl_host, "screenshot".into(), shot_path.display().to_string()], 120)?;
        // An unpictured launch compares nothing; compare_screens records that as unknowns.
        let shot = if shot_ok { std::fs::read(&shot_path).ok().and_then(|bytes| decode_picture(&bytes).ok()) } else { None };

        let bar = cx.build_settings().good_enough;
        let comparison = compare_screens(&study.screens, &capture, shot.as_ref(), &[], bar);
        let matched_note = comparison
            .matched
            .as_ref()
            .map_or_else(|| "No studied screen matched the launched screen.".to_string(), |key| format!("The launched screen matches “{key}”."));
        let unknown_note =
            if comparison.unknowns.is_empty() { String::new() } else { format!(" {} thing(s) could not be compared.", comparison.unknowns.len()) };
        let note = format!("Built and ran in the iOS Simulator. {matched_note}{unknown_note}");
        let artifacts =
            if shot_path.is_file() { vec![shot_path.strip_prefix(&cx.ws.root).map_or_else(|_| shot_path.clone(), Path::to_path_buf)] } else { Vec::new() };
        Ok(CheckResult {
            artifacts,
            similarity: comparison.similarity,
            good_enough: Some(bar),
            claims: comparison.claims,
            unknowns: comparison.unknowns,
            ..CheckResult::new(self.id(), cx.round, true, note)
        })
    }
}

/// The Ready gate for an Android clone, the mirror of the Simulator gate: build the debug
/// APK with Gradle, install and launch it on an attached emulator or device, photograph
/// and read the launched screen through `adb_screen_capture` (stock `uiautomator` hierarchy
/// included), and compare it with every studied screen. Unbuilt, unlaunched or uncompared
/// is reported plainly, never as ready.
pub struct EmulatorReadyCheck;

impl EmulatorReadyCheck {
    pub const ID: &'static str = "mobile_emulator_ready";
}

impl Check for EmulatorReadyCheck {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn run(&self, cx: &mut CheckCx) -> Result<CheckResult, ToolError> {
        let capture = cx.ws.capture_dir();
        let study = match load_gate_study(cx, &capture, Self::ID) {
            Ok(study) => study,
            Err(result) => return Ok(result),
        };
        let app_dir = cx.ws.app_dir();
        let gradlew = app_dir.join("gradlew");
        let gradle = if gradlew.is_file() { Some(gradlew) } else { craft_anything_platform::which::which("gradle") };
        let Some(gradle) = gradle else {
            return failed_id(
                Self::ID,
                cx,
                "Gradle was not found (no gradlew in app/ and no gradle on PATH), so the clone cannot be built. Install a JDK and Gradle, or add the Gradle wrapper to app/, then build again.".into(),
                vec!["built with Gradle".into()],
            );
        };
        let (built, build_out) = match run_gate_program(cx, &gradle, &["-p".into(), app_dir.display().to_string(), "assembleDebug".into()], 900) {
            Ok(pair) => pair,
            Err(error) => return failed_id(Self::ID, cx, format!("The Gradle build could not start: {}", error.message), vec!["built with Gradle".into()]),
        };
        if !built {
            return failed_id(Self::ID, cx, format!("Build failed: {}", tail_lines(&build_out, 6)), vec!["built with Gradle".into()]);
        }
        let Some(apk) = find_debug_apk(&app_dir) else {
            return failed_id(Self::ID, cx, "The build succeeded but produced no debug APK to install.".into(), vec!["installed on the emulator".into()]);
        };

        let serial = match android_host(cx) {
            Ok(serial) => serial,
            Err(note) => return failed_id(Self::ID, cx, note, vec!["run on an emulator or device".into()]),
        };
        if let Err(error) = cx.call("adb_app_install", json!({"serial": serial, "apk_path": apk.display().to_string(), "replace": true})) {
            return failed_id(
                Self::ID,
                cx,
                format!("The clone could not be installed on {serial}: {}", error.message),
                vec!["installed on the emulator".into()],
            );
        }
        let package = match cx.call("android_package_show", json!({"path": apk.display().to_string()})) {
            Ok(ToolOutput::Evidence(evidence)) => find_package(&evidence.result),
            _ => None,
        };
        let Some(package) = package else {
            return failed_id(
                Self::ID,
                cx,
                "The APK's package name could not be read, so the clone cannot be launched.".into(),
                vec!["launched on the emulator".into()],
            );
        };
        if let Err(error) = cx.call("adb_app_launch", json!({"serial": serial, "package": package})) {
            return failed_id(Self::ID, cx, format!("The clone did not launch on {serial}: {}", error.message), vec!["launched on the emulator".into()]);
        }
        std::thread::sleep(Duration::from_secs(2));
        let round_dir = cx.ws.root.join("checks").join(format!("round-{}", cx.round));
        std::fs::create_dir_all(&round_dir).map_err(|error| ToolError::io(round_dir.display(), error))?;
        let (shot, elements, capture_failed) = match cx
            .call("adb_screen_capture", json!({"serial": serial, "screen": "launch", "output_directory": round_dir.display().to_string()}))
        {
            Ok(ToolOutput::Evidence(evidence)) => {
                let observation = &evidence.result["observation"];
                let shot = observation
                    .get("screenshot")
                    .and_then(Value::as_str)
                    .and_then(|path| std::fs::read(path).ok())
                    .and_then(|bytes| decode_picture(&bytes).ok());
                let elements: Vec<UiElement> = serde_json::from_value(observation.get("elements").cloned().unwrap_or_else(|| json!([]))).unwrap_or_default();
                (shot, elements, false)
            }
            _ => (None, Vec::new(), true),
        };

        let bar = cx.build_settings().good_enough;
        let mut comparison = compare_screens(&study.screens, &capture, shot.as_ref(), &elements, bar);
        if capture_failed {
            comparison.unknowns.push("the launched screen could not be photographed or read on the device".into());
        }
        let matched_note = comparison
            .matched
            .as_ref()
            .map_or_else(|| "No studied screen matched the launched screen.".to_string(), |key| format!("The launched screen matches “{key}”."));
        let unknown_note =
            if comparison.unknowns.is_empty() { String::new() } else { format!(" {} thing(s) could not be compared.", comparison.unknowns.len()) };
        let note = format!("Built and ran on Android ({serial}). {matched_note}{unknown_note}");
        let artifacts = round_dir.join("adb-launch.png");
        let artifacts =
            if artifacts.is_file() { vec![artifacts.strip_prefix(&cx.ws.root).map_or_else(|_| artifacts.clone(), Path::to_path_buf)] } else { Vec::new() };
        Ok(CheckResult {
            artifacts,
            similarity: comparison.similarity,
            good_enough: Some(bar),
            claims: comparison.claims,
            unknowns: comparison.unknowns,
            ..CheckResult::new(self.id(), cx.round, true, note)
        })
    }
}

/// The debug APK a Gradle build produced, searched a few folders down (the app module's
/// `build/outputs/apk/debug/`), first in name order for determinism.
fn find_debug_apk(app_dir: &Path) -> Option<PathBuf> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        if depth == 0 || found.len() >= 64 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let joined = path.join("build/outputs/apk/debug");
                if joined.is_dir() {
                    if let Ok(apks) = std::fs::read_dir(&joined) {
                        found.extend(apks.flatten().map(|entry| entry.path()).filter(|candidate| candidate.extension().is_some_and(|ext| ext == "apk")));
                    }
                }
                walk(&path, depth - 1, found);
            }
        }
    }
    let mut found = vec![app_dir.join("build/outputs/apk/debug")];
    let mut apks: Vec<PathBuf> = found
        .drain(..)
        .filter(|dir| dir.is_dir())
        .flat_map(|dir| std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "apk"))
        .collect();
    walk(app_dir, 3, &mut apks);
    apks.sort();
    apks.into_iter().next()
}

/// The first `package` string in an `android_package_show` result, wherever the manifest
/// account keeps it.
fn find_package(value: &Value) -> Option<String> {
    match value {
        Value::Object(entries) => {
            if let Some(package) = entries.get("package").and_then(Value::as_str).filter(|name| name.contains('.')) {
                return Some(package.to_string());
            }
            entries.values().find_map(find_package)
        }
        Value::Array(items) => items.iter().find_map(find_package),
        _ => None,
    }
}

/// The first online Android host serial, preferring an emulator, through the engine's own
/// device list. The error note says plainly when adb or a host is missing.
fn android_host(cx: &CheckCx) -> Result<String, String> {
    let output = cx.call("adb_devices_find", json!({})).map_err(|error| error.message)?;
    let ToolOutput::Evidence(evidence) = output else {
        return Err("Android devices could not be listed.".into());
    };
    let Some(devices) = evidence.result.get("devices").and_then(Value::as_array) else {
        return Err("Android devices could not be listed.".into());
    };
    let online = |device: &Value| device.get("state").and_then(Value::as_str) == Some("device");
    let serial_of = |device: &Value| device.get("serial").and_then(Value::as_str).map(str::to_string);
    devices
        .iter()
        .find(|device| online(device) && device.get("serial").and_then(Value::as_str).is_some_and(|serial| serial.starts_with("emulator-")))
        .and_then(serial_of)
        .or_else(|| devices.iter().find(|device| online(device)).and_then(serial_of))
        .ok_or_else(|| {
            "No Android emulator or device is attached and online. Start an emulator (or connect a phone with USB debugging), then build again.".to_string()
        })
}

/// The first usable Simulator host id, preferring a booted one, through the engine's own
/// host list so the gate and the tools agree on what a host is.
fn simulator_host(cx: &CheckCx) -> Option<String> {
    let output = cx.call("apple_hosts_list", json!({})).ok()?;
    let ToolOutput::Evidence(evidence) = output else { return None };
    let hosts = evidence.result.get("hosts")?.as_array()?;
    let simulator = |host: &Value| host.get("kind").and_then(Value::as_str) == Some("simulator");
    hosts
        .iter()
        .filter(|host| simulator(host))
        .find(|host| host.get("state").and_then(Value::as_str) == Some("Booted"))
        .or_else(|| hosts.iter().find(|host| simulator(host)))
        .and_then(|host| host.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

/// The bundle identifier in a built .app's Info.plist, read with `plutil`.
fn bundle_identifier(app: &Path) -> Option<String> {
    let plutil = craft_anything_platform::which::which("plutil")?;
    let plist = app.join("Info.plist");
    let out = Process::new(&plutil).args(["-convert", "json", "-o", "-"]).arg(&plist).stdin(StdinMode::Closed).timeout(Duration::from_secs(30)).run().ok()?;
    if !out.success {
        return None;
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).ok()?;
    parsed.get("CFBundleIdentifier")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_engine::mobile_study::Provenanced;
    use craft_anything_engine::tools::web_common::encode_png;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Image {
        Image { width, height, rgba: rgba.repeat((width * height) as usize) }
    }

    fn studied_screen(key: &str, shot: &Path, labels: &[&str]) -> FusedScreen {
        FusedScreen {
            key: key.to_string(),
            title: None,
            elements: labels
                .iter()
                .map(|label| craft_anything_engine::mobile_study::FusedElement {
                    role: "button".into(),
                    label: (*label).to_string(),
                    value: None,
                    source_ids: vec!["shots".into()],
                })
                .collect(),
            screenshots: vec![Provenanced { value: shot.display().to_string(), source_id: "shots".into() }],
            network: Vec::new(),
            observations: Vec::new(),
        }
    }

    #[test]
    fn an_ipa_target_is_detected_as_mobile_over_the_app_fallback() {
        let target = TargetRef::Local { path: PathBuf::from("/tmp/Demo.ipa") };
        let cx = DetectCx::new("clone this", &target, "");
        assert_eq!(MobileKind.detect(&cx), Some(95));
        let registry = KindRegistry::default();
        assert_eq!(registry.detect("clone this", &target, "").map(|kind| kind.id()), Some("mobile"));
        let (kind, stack) = registry.choose("clone this", &target, false).unwrap();
        assert_eq!(kind.id(), "mobile");
        assert_eq!(stack, "SwiftUI");
    }

    #[test]
    fn phone_words_and_the_swiftui_stack_detect_mobile_without_a_package() {
        let none = TargetRef::None;
        let by_words = DetectCx::new("rebuild this iPhone app in SwiftUI", &none, "");
        assert!(MobileKind.detect(&by_words).is_some_and(|score| score > 1), "phone words must beat the app fallback");
        let by_stack = DetectCx::new("clone this", &none, "SwiftUI");
        assert!(MobileKind.detect(&by_stack).is_some_and(|score| score > 1));
        let unrelated = DetectCx::new("clone this website", &none, "");
        assert!(MobileKind.detect(&unrelated).is_none(), "a website request is not a phone app");
    }

    /// The launched screen matches its studied picture; other studied screens are reported
    /// not reached, and unread hierarchy stays unknown instead of passing silently.
    #[test]
    fn comparison_matches_the_launched_screen_and_leaves_the_rest_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let home_shot = dir.path().join("home.png");
        let settings_shot = dir.path().join("settings.png");
        std::fs::write(&home_shot, encode_png(&solid(80, 120, [220, 30, 30, 255])).unwrap()).unwrap();
        std::fs::write(&settings_shot, encode_png(&solid(80, 120, [30, 30, 220, 255])).unwrap()).unwrap();
        let studied = vec![studied_screen("home", &home_shot, &["Play", "Library"]), studied_screen("settings", &settings_shot, &["Dark mode"])];
        let clone = solid(80, 120, [220, 30, 30, 255]);

        let compared = compare_screens(&studied, dir.path(), Some(&clone), &[], 85.0);
        assert_eq!(compared.matched.as_deref(), Some("home"));
        assert!(compared.similarity.is_some_and(|score| score >= 85.0), "same picture must score high: {:?}", compared.similarity);
        let home_claim = compared.claims.iter().find(|claim| claim.title.contains("home") && claim.title.contains("looks")).unwrap();
        assert!(home_claim.passed, "{}", home_claim.detail);
        let settings_claim = compared.claims.iter().find(|claim| claim.title.contains("settings")).unwrap();
        assert!(!settings_claim.passed);
        assert!(compared.unknowns.iter().any(|unknown| unknown.contains("controls")), "unread hierarchy must be unknown: {:?}", compared.unknowns);

        let with_controls = vec![
            UiElement { role: "button".into(), label: "Play".into(), value: None, frame: None },
            UiElement { role: "button".into(), label: "Library".into(), value: None, frame: None },
        ];
        let compared = compare_screens(&studied, dir.path(), Some(&clone), &with_controls, 85.0);
        let controls_claim = compared.claims.iter().find(|claim| claim.title.contains("controls")).unwrap();
        assert!(controls_claim.passed, "{}", controls_claim.detail);
    }

    /// Without an Xcode project in app/ the gate fails plainly and names the missing piece,
    /// on any computer, instead of reporting readiness.
    #[test]
    fn gate_fails_plainly_without_an_xcode_project() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path(), "Demo", "clone this iPhone app", TargetRef::None).unwrap();
        let study = FusedStudy {
            sources: vec![craft_anything_engine::mobile_study::StudySource {
                id: "shots".into(),
                mode: craft_anything_engine::mobile_study::InputMode::Supplied,
                label: "shots".into(),
                captured_at_ms: None,
            }],
            screens: vec![studied_screen("home", &dir.path().join("home.png"), &[])],
            conflicts: Vec::new(),
        };
        std::fs::create_dir_all(ws.capture_dir()).unwrap();
        std::fs::write(ws.capture_dir().join("study.json"), serde_json::to_string(&study).unwrap()).unwrap();
        let worker = crate::rebuild::tests::check_worker(&ws, false);
        let mut cx = CheckCx { worker: &worker, ws: &ws, round: 1, until: None };
        let result = SimulatorReadyCheck.run(&mut cx).unwrap();
        assert!(!result.passed);
        assert!(!result.good(85.0));
        assert!(result.note.contains("Xcode project") || result.note.contains("Xcode tools"), "unexpected note: {}", result.note);
        assert!(!result.unknowns.is_empty());
    }

    /// Study from a folder of supplied pictures: one screen per picture, filed under the
    /// supplied source, in a fused study.json the gate can read.
    #[test]
    fn study_fuses_supplied_pictures_from_a_folder_target() {
        let dir = tempfile::tempdir().unwrap();
        let shots = dir.path().join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(shots.join("home.png"), b"not really a png").unwrap();
        std::fs::write(shots.join("settings.png"), b"also not").unwrap();
        std::fs::write(shots.join("notes.txt"), b"ignored").unwrap();
        let ws = Workspace::create(dir.path(), "Demo", "clone this iPhone app", TargetRef::Local { path: shots.clone() }).unwrap();
        let mut worker = crate::rebuild::tests::check_worker(&ws, false);
        worker.study(&mut ws.clone(), &MobileKind, false).unwrap();
        let study: FusedStudy = serde_json::from_slice(&std::fs::read(ws.capture_dir().join("study.json")).unwrap()).unwrap();
        assert_eq!(study.screens.len(), 2, "one screen per supplied picture: {:?}", study.screens.iter().map(|s| &s.key).collect::<Vec<_>>());
        assert!(study.sources.iter().any(|source| source.id == "supplied"));
        assert!(study.screens.iter().all(|screen| !screen.screenshots.is_empty()));
    }

    #[test]
    fn an_apk_target_is_detected_as_mobile_on_the_android_stack() {
        let target = TargetRef::Local { path: PathBuf::from("/tmp/Demo.apk") };
        let registry = KindRegistry::default();
        let (kind, stack) = registry.choose("clone this", &target, false).unwrap();
        assert_eq!(kind.id(), "mobile");
        assert_eq!(stack, "Jetpack Compose");
        let words = DetectCx::new("rebuild this Android app with Jetpack Compose", &TargetRef::None, "");
        assert_eq!(MobileKind.default_stack(&words), "Jetpack Compose");
        assert_eq!(MobileKind.named_stack(&words), Some("Jetpack Compose"));
    }

    #[test]
    fn android_projects_bring_the_emulator_gate_not_the_simulator_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(dir.path(), "Demo", "clone this Android app", TargetRef::Local { path: PathBuf::from("/tmp/Demo.apk") }).unwrap();
        ws.manifest.stack = "Jetpack Compose".into();
        let checks = MobileKind.checks(&ws);
        assert_eq!(checks.iter().map(|check| check.id()).collect::<Vec<_>>(), ["mobile_emulator_ready"]);
    }

    #[test]
    fn debug_apk_is_found_in_the_module_output_folder() {
        let dir = tempfile::tempdir().unwrap();
        let debug = dir.path().join("app/build/outputs/apk/debug");
        std::fs::create_dir_all(&debug).unwrap();
        std::fs::write(debug.join("app-debug.apk"), b"apk").unwrap();
        assert_eq!(find_debug_apk(dir.path()).map(|path| path.file_name().unwrap().to_string_lossy().into_owned()), Some("app-debug.apk".into()));
        assert!(find_debug_apk(&dir.path().join("missing")).is_none());
    }

    /// Without a Gradle project the emulator gate fails plainly naming Gradle, instead of
    /// reporting readiness.
    #[test]
    fn emulator_gate_fails_plainly_without_a_gradle_project() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path(), "Demo", "clone this Android app", TargetRef::None).unwrap();
        std::fs::create_dir_all(ws.capture_dir()).unwrap();
        let study = FusedStudy { sources: Vec::new(), screens: vec![studied_screen("home", &dir.path().join("home.png"), &[])], conflicts: Vec::new() };
        std::fs::write(ws.capture_dir().join("study.json"), serde_json::to_string(&study).unwrap()).unwrap();
        let worker = crate::rebuild::tests::check_worker(&ws, false);
        let mut cx = CheckCx { worker: &worker, ws: &ws, round: 1, until: None };
        let result = EmulatorReadyCheck.run(&mut cx).unwrap();
        assert!(!result.passed);
        assert!(!result.good(85.0));
        assert!(result.note.contains("Gradle"), "unexpected note: {}", result.note);
    }

    /// Study in Deep mode reads the .ipa bundle: display name and bundle id become
    /// elements, screen files are named, and the bundle is extracted for checking.
    #[test]
    fn study_reads_an_ipas_bundle_in_deep_mode() {
        let dir = tempfile::tempdir().unwrap();
        let plist = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleDisplayName</key><string>Demo App</string>
<key>CFBundleIdentifier</key><string>com.example.demo</string>
</dict></plist>"#;
        let ipa = craft_anything_testkit::electron::zip_stored(&[
            ("Payload/Demo.app/Info.plist", plist.as_slice()),
            ("Payload/Demo.app/Main.nib", b"nib-bytes"),
            ("Payload/Demo.app/Demo", b"\xcf\xfa\xed\xfe"),
        ]);
        let package = dir.path().join("Demo.ipa");
        std::fs::write(&package, &ipa).unwrap();
        let ws = Workspace::create(dir.path(), "Demo", "clone this iPhone app", TargetRef::Local { path: package }).unwrap();
        let mut worker = crate::rebuild::tests::check_worker(&ws, true);
        worker.study(&mut ws.clone(), &MobileKind, true).unwrap();
        let study: FusedStudy = serde_json::from_slice(&std::fs::read(ws.capture_dir().join("study.json")).unwrap()).unwrap();
        assert!(study.sources.iter().any(|source| source.id == "binary"), "deep study must include the binary source");
        let screen = &study.screens[0];
        assert_eq!(screen.key, "demo-app");
        assert!(screen.elements.iter().any(|element| element.label == "com.example.demo"));
        assert!(screen.elements.iter().any(|element| element.label == "Main.nib"));
        assert!(ws.capture_dir().join("original-bundle/Info.plist").is_file(), "bundle extracted for checking");
    }
}
