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
pub const STUDY_BRIEF: &str = "This is a phone app. capture/study.json is the fused Study: every screen the original has, with its picture, its controls and their values, and where each fact was seen. Recreate every studied screen in app/ with the same visible text and controls. Where the Study reports a conflict, two sources disagreed: follow the live account (the losing evidence is kept in the Study for reference). Secrets are already removed from the Study; never ask for, store or type credentials — a sign-in or paywall screen is reproduced as a screen with local stand-in state, not a real account. After each build Craft Anything builds the clone, runs it in the iOS Simulator and compares the launched screen with the studied screens; fix every mismatch it reports and build again until the checks pass.";

impl MobileKind {
    pub const ID: &'static str = "mobile";
}

/// Words that ask for a phone app by name.
const PHONE_WORDS: &[&str] = &[" iphone app ", " ios app ", " android app ", " mobile app ", " phone app ", " ipa ", " apk "];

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
        if cx.stack == "SwiftUI" {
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

    fn default_stack(&self, _cx: &DetectCx) -> &'static str {
        "SwiftUI"
    }

    fn named_stack(&self, cx: &DetectCx) -> Option<&'static str> {
        if cx.words.contains(" swiftui ") || cx.words.contains(" swift ui ") { Some("SwiftUI") } else { None }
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

    fn checks(&self, _ws: &Workspace) -> Vec<Box<dyn Check>> {
        vec![Box::new(SimulatorReadyCheck)]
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
    let _ = cx;
    Ok(CheckResult { unknowns, ..CheckResult::new(SimulatorReadyCheck::ID, cx.round, false, note) })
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
        let study_path = capture.join("study.json");
        let study: FusedStudy = match std::fs::read(&study_path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(study) => study,
                Err(error) => {
                    return failed(
                        cx,
                        format!(
                            "The Study at capture/study.json could not be read ({error}), so no screen can be compared. Re-run the study, then build again."
                        ),
                        vec!["studied screens".into()],
                    );
                }
            },
            Err(_) => {
                return failed(
                    cx,
                    "Nothing has been studied yet (capture/study.json is missing), so no screen can be compared. Study the original first, then build again."
                        .into(),
                    vec!["studied screens".into()],
                );
            }
        };
        if study.screens.is_empty() {
            return failed(
                cx,
                "The Study holds no screens, so the clone has nothing to match. Study the original's screens first, then build again.".into(),
                vec!["studied screens".into()],
            );
        }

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
