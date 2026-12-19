//! Study: look at the target before the first build (capture a website, triage a program, start
//! Ghidra's analysis in Deep mode) and write the notes the builder reads.

use super::*;
use craft_anything_engine::mobile_study::{InputMode, ScreenObservation, StudySource, UiElement, fuse, redact_for_study};

/// An Electron program is the Chromium and Node runtime, and analysing that takes hours: the app's
/// own logic is the JavaScript in `resources/app.asar` beside it, which the study maps (#947).
pub(super) fn is_electron_runtime(program: &Path) -> bool {
    program.parent().is_some_and(|dir| dir.join("resources/app.asar").is_file())
}

/// Whether runtime study may start the program: only one this computer can start. A Windows `.exe`
/// found in a game's folder on Linux or macOS is studied ([`studies_as_program`]), never started.
pub(super) fn may_start(program: &Path) -> bool {
    program.is_file() && is_program(program)
}

/// The program a later run reopens for its builder: the one the study looked at, in Deep mode on a
/// local target, when it is still there. None otherwise (Clean room never opens the original).
pub(super) fn program_to_reopen(target: &TargetRef, kind: &dyn TargetKind, deep: bool) -> Option<PathBuf> {
    // Clean room is decided first: locating the program reads the original's folder.
    if !deep {
        return None;
    }
    let TargetRef::Local { path } = target else { return None };
    let program = locate(path, kind.studies_folder()).0;
    program.exists().then_some(program)
}

/// The builder's tools run on another computer: a coding agent over SSH starts its own tool
/// server there. An API builder over SSH (a tunnelled model) still calls tools in this process.
pub(super) fn tools_run_remotely(over_ssh: bool, api_loop: bool) -> bool {
    over_ssh && !api_loop
}

impl Worker {
    /// A run after the first skips the study, so its session has nothing open and the builder's
    /// first `native_*` calls said "Nothing is open yet" (#1421). Open what the study looked at, so
    /// the builder's tool server gets it. A failure only says why: the builder can still open it.
    /// `remote`: the builder's tools run on another computer ([`tools_run_remotely`]), whose tool
    /// server isn't handed this computer's targets, so opening (and hashing) it here helps nothing.
    /// `deep`: this run's mode, the same read that decided its capture is usable.
    pub(super) fn reopen_target(&mut self, ws: &mut Workspace, kind: &dyn TargetKind, remote: bool, deep: bool) -> Result<(), ToolError> {
        if remote {
            return Ok(());
        }
        // Nothing to look for when something is open already.
        if !self.engine.session().shared_targets().is_empty() {
            return Ok(());
        }
        let Some(program) = program_to_reopen(&ws.manifest.target, kind, deep) else { return Ok(()) };
        if let Err(e) = self.call("core_target_open", json!({"path": program.display().to_string()})) {
            if e.code == ErrorCode::Cancelled {
                return Err(e);
            }
            self.step(ws, Step::Build, Status::Building, &format!("Couldn't open {} again for the builder: {}", program.display(), e.message))?;
        }
        Ok(())
    }

    /// Look at the target before the first build. `deep` is this run's mode, fixed at its start:
    /// the notes and the capture's recorded mode both come from it.
    pub(super) fn study(&mut self, ws: &mut Workspace, kind: &dyn TargetKind, deep: bool) -> Result<(), ToolError> {
        // The capture about to be written belongs to this run's mode. Clear the old record first:
        // a study that fails partway must not leave a capture a later run trusts.
        ws.manifest.capture_deep = None;
        ws.save()?;
        if !deep {
            remove_deep_only(&ws.capture_dir())?;
        }
        match ws.manifest.target.clone() {
            TargetRef::Website { url } => {
                self.step(ws, Step::Study, Status::Inspecting, &format!("Opening {url} in a private browser…"))?;
                self.call("web_site_open", json!({"url": url}))?;
                self.step(ws, Step::Study, Status::Inspecting, "Photographing the page and reading its layout…")?;
                let capture = ws.capture_dir();
                if capture.exists() {
                    crate::fsio::present(std::fs::remove_dir_all(&capture), "Removing the capture folder");
                }
                // The widths the check compares at, so every picture has its pair.
                let widths = self.engine.session().settings.build.widths();
                self.call("web_site_capture", json!({"output_directory": capture.display().to_string(), "widths": widths, "noise_pass": true}))?;
                // Menus, pop-ups and tabs, one at a time, on a computer and on a phone (where a menu
                // button often replaces the navigation); a page without them (or a failure) is fine.
                self.step(ws, Step::Study, Status::Inspecting, "Opening its menus, pop-ups and tabs…")?;
                let mut views = vec![(kinds::website::STATES_DIR.to_string(), widths.first().copied().unwrap_or(1440))];
                views.extend(kinds::website::phone_width(&widths).map(|w| (kinds::website::phone_states_dir(w), w)));
                for (dir, width) in views {
                    let states = capture.join(dir);
                    if let Err(e) = self.call("web_page_states_capture", json!({"output_directory": states.display().to_string(), "width": width})) {
                        self.step(ws, Step::Study, Status::Inspecting, &format!("Couldn't open its menus and pop-ups at {width} px: {}", e.message))?;
                    }
                }
                self.capture_routes(ws, &url, &widths)?;
                if deep {
                    self.how_it_works(ws, &url)?;
                }
            }
            TargetRef::Local { path } if kind.id() == kinds::MobileKind::ID => self.study_mobile(ws, &path, deep)?,
            TargetRef::Local { path } if !deep => self.study_from_outside(ws, &path)?,
            TargetRef::Local { path } => {
                self.step(ws, Step::Study, Status::Inspecting, "Looking inside it (nothing is run)…")?;
                let (program, folder) = locate(&path, kind.studies_folder());
                let mut notes = format!("# What we found in {}\n\n", path.display());
                if program != path {
                    notes.push_str(&format!("{} starts {}, so that's what we looked at.\n\n", path.display(), program.display()));
                }
                match self.call("core_target_triage", json!({"path": program.display().to_string()})) {
                    Ok(out) => notes.push_str(&describe(&out)),
                    Err(e) => notes.push_str(&format!("A first look failed: {}\n", e.message)),
                }
                if !program.is_file() && deep {
                    self.step(
                        ws,
                        Step::Study,
                        Status::Inspecting,
                        "Couldn't find the program to decompile, so Ghidra can't be used. Pick the game's or app's main folder or its program.",
                    )?;
                    notes.push_str(&format!("\n## Ghidra\n\nNo program was found in {}, so Ghidra couldn't be used.\n", path.display()));
                }
                if let Some(done) = self.prepare_ghidra(&program, &ws.root) {
                    // Deep mode always waits for Ghidra: the builder then decompiles with it straight away.
                    let started = std::time::Instant::now();
                    // One line: the app's progress card shows how long it has been going.
                    self.step(ws, Step::Study, Status::Inspecting, "Ghidra is analysing the program (only the first time; a big game takes a while)…")?;
                    let result = loop {
                        match done.recv_timeout(Duration::from_secs(30)) {
                            Ok(r) => break r,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => self.stop.check()?,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Err("the analysis stopped unexpectedly".into()),
                        }
                    };
                    notes.push_str(&match result {
                        Ok(()) => format!(
                            "\n## Ghidra\n\nDeep mode: Ghidra has analysed {} ({} min), so decompiling it is quick.\n",
                            program.display(),
                            started.elapsed().as_secs() / 60
                        ),
                        Err(e) => format!("\n## Ghidra\n\nGhidra couldn't analyse {} ({e}), so decompiling uses the built-in decompiler.\n", program.display()),
                    });
                }
                if let Some(f) = folder {
                    self.step(ws, Step::Study, Status::Inspecting, "Listing its maps, pictures, models and sounds…")?;
                    if let Some(found) = game::detect(&f) {
                        notes.push_str(&format!("\n## Made with {}\n\nThe giveaway: {}.", found.label(), found.clue));
                        if let Some(n) = &found.note {
                            notes.push_str(&format!(" {n}"));
                        }
                        notes.push('\n');
                    }
                    notes.push_str(&inventory(&f));
                }
                // A program's app.asar or package.json sits beside it, so look in its folder too.
                let js_root = if program.is_file() { program.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf) } else { None };
                let packaged = |root: &Path| root.join("resources/app.asar").exists() || root.join("package.json").exists();
                let js_input =
                    if path.extension().is_some_and(|e| e == "asar") || packaged(&path) { Some(path.clone()) } else { js_root.filter(|r| packaged(r)) };
                if let Some(input) = js_input
                    && let Ok(out) = self.call("js_app_map", json!({"input_path": input.display().to_string(), "limit": 50}))
                {
                    notes.push_str("\n## JavaScript application\n\n");
                    notes.push_str(&describe(&out));
                }
                let capture = ws.capture_dir();
                std::fs::create_dir_all(&capture).map_err(|e| ToolError::io(capture.display(), e))?;
                let runtime = self.engine.session().settings.runtime_study;
                let mut console = false;
                if runtime && may_start(&program) && kinds::runs::is_console(&program) {
                    // A console program draws no window: run it with each input instead.
                    self.step(ws, Step::Study, Status::Inspecting, "Running it with a few inputs to see what it prints…")?;
                    if let Some(section) = self.capture_runs(&program, &capture)? {
                        notes.push_str(&section);
                        console = true;
                    }
                }
                if !console && runtime && may_start(&program) {
                    notes.push_str(&self.picture_window(ws, &program, &capture)?);
                }
                craft_anything_engine::project::write_atomic(&capture.join("README.md"), notes.as_bytes())?;
            }
            TargetRef::None => {
                let capture = ws.capture_dir();
                std::fs::create_dir_all(&capture).map_err(|e| ToolError::io(capture.display(), e))?;
                craft_anything_engine::project::write_atomic(&capture.join("README.md"), b"# No target\n\nBuild from the request alone.\n")?;
            }
        }
        ws.manifest.capture_deep = Some(deep);
        ws.save()?;
        Ok(())
    }

    /// Phone apps: fuse what is at hand into capture/study.json — supplied pictures (a folder
    /// target, or a `screenshots/` folder beside the package), the package itself in Deep mode
    /// (its bundle's name, screens and assets, extracted to capture/original-bundle/), and a
    /// note on live hosts for live sessions to fuse in later. Nothing here runs the original.
    pub(super) fn study_mobile(&mut self, ws: &mut Workspace, path: &Path, deep: bool) -> Result<(), ToolError> {
        self.step(ws, Step::Study, Status::Inspecting, "Studying the phone app: pictures, the package, and live hosts…")?;
        let capture = ws.capture_dir();
        std::fs::create_dir_all(&capture).map_err(|error| ToolError::io(capture.display(), error))?;
        let mut sources: Vec<StudySource> = Vec::new();
        let mut observations: Vec<ScreenObservation> = Vec::new();
        let mut notes = format!("# Study of {}\n\n", path.display());

        let supplied_dir = if path.is_dir() && !path.extension().is_some_and(|ext| ext == "app") {
            Some(path.to_path_buf())
        } else {
            path.parent().map(|parent| parent.join("screenshots")).filter(|dir| dir.is_dir())
        };
        if let Some(dir) = supplied_dir {
            let pictures = supplied_pictures(&dir);
            if !pictures.is_empty() {
                let count = pictures.len();
                sources.push(StudySource {
                    id: "supplied".into(),
                    mode: InputMode::Supplied,
                    label: format!("{} supplied picture(s) from {}", count, dir.display()),
                    captured_at_ms: None,
                });
                observations.extend(pictures.into_iter().map(|picture| ScreenObservation {
                    source_id: "supplied".into(),
                    screen: picture.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_else(|| "screen".into()),
                    title: None,
                    elements: Vec::new(),
                    screenshot: Some(picture.display().to_string()),
                    network: Vec::new(),
                }));
                notes.push_str(&format!("Supplied pictures: {count} in {}.\n\n", dir.display()));
            }
        }

        if deep {
            match binary_observation(path, &capture.join("original-bundle")) {
                Ok((source, observation, extracted)) => {
                    notes.push_str(&format!(
                        "Package studied: {}. {extracted} bundle file(s) are kept in capture/original-bundle/ for checking names and screens.\n\n",
                        source.label
                    ));
                    sources.push(source);
                    observations.push(observation);
                }
                Err(problem) => {
                    notes.push_str(&format!("The package could not be studied inside ({problem}); the Study holds only what was seen from outside.\n\n"))
                }
            }
        } else {
            notes.push_str("Clean room: the package itself was not opened. Deep mode adds its account as the binary source.\n\n");
        }

        match self.call("apple_hosts_list", json!({})) {
            Ok(ToolOutput::Evidence(evidence)) => {
                let hosts = evidence.result.get("count").and_then(Value::as_u64).unwrap_or(0);
                notes.push_str(&format!(
                    "Live hosts on this computer: {hosts} (apple_hosts_list). Live sessions fuse in with apple_screen_capture, app_explorer_observe and app_study_fuse; nothing live is invented here.\n\n"
                ));
            }
            Ok(ToolOutput::Value(_)) => {
                notes.push_str("Live iOS hosts could not be listed here; live sessions can still be fused in when a host is available.\n\n")
            }
            Err(error) => notes.push_str(&format!(
                "Live iOS hosts could not be listed here ({}); live sessions can still be fused in when a host is available.\n\n",
                error.message
            )),
        }

        let observations: Vec<ScreenObservation> = observations.into_iter().map(redact_for_study).collect();
        let study = fuse(sources, observations);
        let study_text =
            serde_json::to_string_pretty(&study).map_err(|error| ToolError::internal(format!("The Study could not be written as JSON: {error}")))?;
        craft_anything_engine::project::write_atomic(&capture.join("study.json"), study_text.as_bytes())?;
        notes.push_str(&format!(
            "Fused Study: {} screen(s), {} conflict(s) (live observation wins; losing evidence is kept in study.json).\n",
            study.screens.len(),
            study.conflicts.len()
        ));
        craft_anything_engine::project::write_atomic(&capture.join("README.md"), notes.as_bytes())?;
        Ok(())
    }

    /// Deep mode: how the site works, not only how it looks, into capture/how-it-works.md: what its
    /// JavaScript is made of (with readable sources where its maps allow) and ten seconds of what the
    /// start page does (requests, console, WebSocket messages). A part that fails is said, not fatal.
    pub(super) fn how_it_works(&mut self, ws: &mut Workspace, url: &str) -> Result<(), ToolError> {
        self.step(ws, Step::Study, Status::Inspecting, "Reading its JavaScript and watching what it does…")?;
        // The routes left the browser on another page; these look at the start page.
        if let Err(e) = self.call("web_site_open", json!({"url": url})) {
            log_reopen_failure(url, &e);
        }
        let mut notes = String::from("# How it works\n\nDeep mode: what the site's JavaScript is made of and what its start page did while we watched.\n");
        let looks = [
            ("Its JavaScript", "web_page_js_analyze", json!({"load_source_maps": true})),
            ("Ten seconds of it", "web_page_watch", json!({"watch_ms": 10_000, "with_websocket_outlines": true})),
        ];
        for (title, tool, params) in looks {
            notes.push_str(&format!("\n## {title}\n\n"));
            notes.push_str(&match self.call(tool, params) {
                Ok(out) => describe(&out),
                Err(e) => format!("{tool} didn't work: {}\n", e.message),
            });
        }
        // A recording of the start page's traffic, with the answers it gave, so a rebuilt front end
        // can be given a stand-in backend (#1838). The run already watches it; this keeps the bodies
        // within their own cap, with declared secrets and credential headers redacted as
        // everywhere else. Request bodies are kept too, so two operations sent to one endpoint (a
        // GraphQL POST, say) can be told apart when the stand-in answers them. A failure is said in
        // the notes, not fatal to the study.
        match self.call("web_walkthrough_record", recording_params(url)) {
            Ok(ToolOutput::Evidence(evidence)) => {
                let requests = evidence.result.pointer("/network/requests").and_then(Value::as_array).cloned().unwrap_or_default();
                let file = ws.capture_dir().join(RECORDING);
                match craft_anything_engine::tools::browser_tools::write_recording(&requests, &file) {
                    Ok(()) => notes.push_str(&format!(
                        "\n## A recording of its traffic\n\ncapture/{RECORDING} holds {} request(s) and the answers the site gave while we watched: a stand-in backend built from it (web_standin_build) answers your front end the way the original did.\n",
                        requests.len()
                    )),
                    Err(e) => notes.push_str(&format!("\n## A recording of its traffic\n\nWriting it didn't work: {}\n", e.message)),
                }
            }
            Ok(_) => notes.push_str(&format!("\n## A recording of its traffic\n\nNothing was recorded, so there's no recording in capture/{RECORDING}.\n")),
            Err(e) => notes.push_str(&format!(
                "\n## A recording of its traffic\n\nRecording it didn't work ({}), so there's no recording in capture/{RECORDING}.\n",
                e.message
            )),
        }
        craft_anything_engine::project::write_atomic(&ws.capture_dir().join(HOW_IT_WORKS), notes.as_bytes())
    }

    /// Clean room: nothing inside the original is read (no files, folder or code). When Settings
    /// allows running it and the person picked the program itself, it is started once and its
    /// window pictured, as anyone could see it.
    fn study_from_outside(&mut self, ws: &mut Workspace, path: &Path) -> Result<(), ToolError> {
        self.step(ws, Step::Study, Status::Inspecting, "Clean room: nothing inside it is read…")?;
        let capture = ws.capture_dir();
        std::fs::create_dir_all(&capture).map_err(|e| ToolError::io(capture.display(), e))?;
        let mut notes = format!(
            "# Clean room\n\nNothing inside {} was read: its files, its folder and its code stay closed, and the tools that look inside are off. Build from the person's request and description and the pictures in reference/, and ask them with core_person_ask when something isn't clear.\n",
            path.display()
        );
        let runtime = self.engine.session().settings.runtime_study;
        if runtime && may_start(path) {
            notes.push_str(&self.picture_window(ws, path, &capture)?);
        }
        craft_anything_engine::project::write_atomic(&capture.join("README.md"), notes.as_bytes())
    }

    /// Runtime study (Settings): start the program once and picture its window into capture/, for
    /// the notes.
    fn picture_window(&mut self, ws: &mut Workspace, program: &Path, capture: &Path) -> Result<String, ToolError> {
        self.step(ws, Step::Study, Status::Inspecting, "Starting it for a moment to picture its window…")?;
        let shot = capture.join("window.png");
        let tree = capture.join("ui-tree.json");
        let params =
            json!({"program": program.display().to_string(), "wait_secs": 15, "output": shot.display().to_string(), "ui_tree": tree.display().to_string()});
        let picture = "capture/window.png is a picture of its window 15 seconds after it started: match its layout, colours and proportions.\n";
        let mut notes = String::from("\n## How it looks running\n\n");
        notes.push_str(&match self.call("native_window_capture", params) {
            Ok(_) if tree.is_file() => format!(
                "{picture}capture/ui-tree.json lists the controls in its windows at that moment, in order (role, title, identifier, value, position and size in pixels): use it for the names, order and placement of its menus, buttons and fields.\n"
            ),
            Ok(_) => picture.to_string(),
            Err(e) => format!("Starting it for a picture didn't work ({}), so there's no picture of it running.\n", e.message),
        });
        Ok(notes)
    }

    /// The site's other pages (up to `build.max_pages` same-site pages: links from the start
    /// page, then links from those pages while there's room), each captured into
    /// capture/routes/<name>/ and listed in capture/routes.json. A page that can't be captured is
    /// left out; it never stops the study.
    fn capture_routes(&mut self, ws: &mut Workspace, start: &str, widths: &[u32]) -> Result<(), ToolError> {
        let capture = ws.capture_dir();
        let read = |dir: &Path| {
            let path = dir.join("capture.json");
            crate::fsio::present(std::fs::read(&path), "Reading a capture file").and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        };
        let found = read(&capture).unwrap_or(Value::Null);
        let max = self.engine.session().settings.build.max_pages.min(kinds::website::MAX_ROUTES);
        let picked = kinds::website::pick_routes(&found, start, max);
        let mut kept = self.capture_pages(ws, &picked, widths)?;
        // One level deeper: pages linked from the ones just captured, while there's room.
        if kept.len() < max && !kept.is_empty() {
            let captures: Vec<Value> = kept.iter().filter_map(|r| read(&capture.join("routes").join(&r.slug))).collect();
            let deeper = kinds::website::pick_deeper_routes(&captures, start, &kept, max - kept.len());
            kept.extend(self.capture_pages(ws, &deeper, widths)?);
        }
        if !kept.is_empty() {
            let json = serde_json::to_vec_pretty(&kept).map_err(|e| ToolError::internal(e.to_string()))?;
            craft_anything_engine::project::write_atomic(&capture.join(kinds::website::ROUTES_FILE), &json)?;
        }
        Ok(())
    }

    /// Capture each page into capture/routes/<slug>/; returns the ones that worked.
    fn capture_pages(&mut self, ws: &mut Workspace, picked: &[kinds::website::Route], widths: &[u32]) -> Result<Vec<kinds::website::Route>, ToolError> {
        let capture = ws.capture_dir();
        let mut kept = Vec::new();
        if !picked.is_empty() {
            // web_site_capture creates its own folder, inside one that exists.
            std::fs::create_dir_all(capture.join("routes")).map_err(|e| ToolError::io(capture.display(), e))?;
        }
        for (i, r) in picked.iter().enumerate() {
            self.step(ws, Step::Study, Status::Inspecting, &format!("Photographing more pages ({} of {}): {}…", i + 1, picked.len(), r.path))?;
            let dir = capture.join("routes").join(&r.slug);
            let got = self.call("web_site_open", json!({"url": r.url})).and_then(|_| {
                self.call(
                    "web_site_capture",
                    json!({"output_directory": dir.display().to_string(), "include_html": false, "widths": widths, "noise_pass": true}),
                )
            });
            match got {
                Ok(_) => kept.push(r.clone()),
                // Said in the feed, not hidden: the page is left out and the study goes on.
                Err(e) => self.step(ws, Step::Study, Status::Inspecting, &format!("Couldn't photograph {}: {}", r.path, e.message))?,
            }
        }
        Ok(kept)
    }

    /// Deep mode with Ghidra installed: run Ghidra's one-time analysis of `program` on its own
    /// thread; the receiver gets its result. The builder's tools share the analysis (waiting for it
    /// rather than starting another), and it carries on if the person pauses, so nothing is lost.
    /// It stops once `project` is deleted or the person stops it, and isn't started for a project
    /// it was stopped for until a new request (#948).
    pub(super) fn prepare_ghidra(&self, program: &Path, project: &Path) -> Option<Receiver<Result<(), String>>> {
        // A folder (nothing in it recognised as the program) isn't something Ghidra can open.
        if !program.is_file() || is_electron_runtime(program) || craft_anything_engine::tools::deep::stopped(project) {
            return None;
        }
        let settings = {
            let s = self.engine.session();
            if s.clean_room() || s.settings.ghidra_launcher().is_none() {
                return None;
            }
            s.settings.clone()
        };
        let program = program.to_path_buf();
        let project = project.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let (feed, events, wake) = (self.feed.clone(), self.tx.clone(), self.wake.clone());
        std::thread::Builder::new()
            .name("ghidra-prepare".into())
            .spawn(move || {
                let result = std::fs::read(&program).map_err(|e| e.to_string()).and_then(|bytes| {
                    let sha = craft_anything_evidence::sha256_hex(&bytes);
                    // Said in the feed (once per change), so a wait for an earlier analysis shows.
                    let last = Mutex::new(String::new());
                    let said = |m: &str| {
                        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
                        if *last != m {
                            *last = m.to_string();
                            emit_event(&feed, &events, &wake, RunEvent::Step { step: Step::Study, text: m.to_string() });
                        }
                    };
                    craft_anything_engine::tools::deep::prepare(&settings, &bytes, &sha, &project, &said)
                });
                if let Err(e) = &result {
                    log::warn!("Ghidra's analysis of {} failed: {e}", program.display());
                }
                let _ = tx.send(result);
            })
            .ok()?;
        Some(rx)
    }
}

/// Deep mode's notes on how a website works, in capture/.
pub(super) const HOW_IT_WORKS: &str = "how-it-works.md";
/// The start page's traffic as a HAR recording, so `web_standin_build` can replay its answers.
pub(super) const RECORDING: &str = "original.har";

/// The walkthrough that records a website's start page, exactly as `web_walkthrough_record` takes
/// it: one `goto` step (the actions are told apart by their `kind`, not by an object around them),
/// and the bodies a stand-in answers from. Kept here so a test can read it as `WalkthroughParams`.
pub(super) fn recording_params(url: &str) -> serde_json::Value {
    json!({
        "actions": [{"kind": "goto", "url": url, "wait_ms": 10_000}],
        "capture_network": true,
        "keep_bodies": {"response_body": true, "request_body": true},
        "timeout_secs": 120,
    })
}

/// The rendered HTML a Deep website capture keeps; a Clean room capture records only what a
/// visitor sees.
const PAGE_HTML: &str = "page.html";

/// Remove what only a Deep study writes before a Clean room study replaces the capture: its
/// builder must not find what only Deep mode may see. A missing file is fine; any other failure
/// stops the study rather than leave it behind.
fn remove_deep_only(capture: &Path) -> Result<(), ToolError> {
    for file in [HOW_IT_WORKS, PAGE_HTML] {
        let path = capture.join(file);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(ToolError::io(path.display(), e)),
        }
    }
    let runs = capture.join(kinds::runs::RUNS_DIR);
    match std::fs::remove_dir_all(&runs) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(ToolError::io(runs.display(), e)),
    }
    Ok(())
}

/// A short text view of a tool result for the study notes.
pub(super) fn describe(out: &ToolOutput) -> String {
    match out {
        ToolOutput::Evidence(e) => {
            let body = serde_json::to_string_pretty(&e.result).unwrap_or_default();
            format!("{}\n\nEvidence {}.\n\n```json\n{}\n```\n", e.summary, e.id, body.chars().take(20_000).collect::<String>())
        }
        ToolOutput::Value(v) => format!("```json\n{}\n```\n", serde_json::to_string_pretty(v).unwrap_or_default().chars().take(20_000).collect::<String>()),
    }
}

/// Say that the site could not be opened again, naming it without any credential in its address.
pub(super) fn log_reopen_failure(url: &str, e: &ToolError) {
    // Only the error's code: its text can repeat a local path or a credential.
    log::warn!("Opening {} again failed: {:?}", crate::detect::shown_address(url), e.code);
}

// ---------------------------------------------------------------------------------------------
// Mobile study helpers

const MAX_SUPPLIED_PICTURES: usize = 100;
const MAX_BUNDLE_FILES: usize = 2000;
const MAX_BUNDLE_BYTES: u64 = 256 * 1024 * 1024;

/// The picture files directly in a supplied folder, in name order, bounded.
fn supplied_pictures(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut pictures: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.extension().is_some_and(|ext| matches!(ext.to_string_lossy().to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
        })
        .collect();
    pictures.sort();
    pictures.truncate(MAX_SUPPLIED_PICTURES);
    pictures
}

fn plist_string<'a>(dict: &'a [(String, craft_anything_formats::plist::Value)], key: &str) -> Option<&'a str> {
    dict.iter().find(|(name, _)| name == key).and_then(|(_, value)| match value {
        craft_anything_formats::plist::Value::String(text) => Some(text.as_str()),
        _ => None,
    })
}

/// The binary source's account of a package or bundle folder: the app's name, its bundle
/// id, and one element per bundled screen file (`.nib`, `.storyboardc`, Android layouts).
/// The bundle's files are extracted under `extract_to` (bounded) for Deep-mode checking.
fn binary_observation(path: &Path, extract_to: &Path) -> Result<(StudySource, ScreenObservation, u64), String> {
    use craft_anything_formats::zip;
    let source = |label: String| StudySource { id: "binary".into(), mode: InputMode::Binary, label, captured_at_ms: None };
    let lower = path.to_string_lossy().to_lowercase();

    if path.is_dir() {
        // An unpacked .app bundle: Info.plist at its root, screen files beside it.
        let plist_bytes = std::fs::read(path.join("Info.plist")).map_err(|error| error.to_string())?;
        let dict = match craft_anything_formats::plist::parse(&plist_bytes).map_err(|error| error.to_string())? {
            craft_anything_formats::plist::Value::Dict(dict) => dict,
            _ => return Err("the bundle's Info.plist is not a dictionary".into()),
        };
        let name = plist_string(&dict, "CFBundleDisplayName").or_else(|| plist_string(&dict, "CFBundleName")).unwrap_or("App").to_string();
        let mut elements = Vec::new();
        if let Some(bundle_id) = plist_string(&dict, "CFBundleIdentifier") {
            elements.push(UiElement { role: "bundle-id".into(), label: bundle_id.to_string(), value: None, frame: None });
        }
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                let entry_name = entry.file_name().to_string_lossy().into_owned();
                if entry_name.ends_with(".nib") || entry_name.ends_with(".storyboardc") {
                    elements.push(UiElement { role: "screen-file".into(), label: entry_name, value: None, frame: None });
                }
            }
        }
        let observation =
            ScreenObservation { source_id: "binary".into(), screen: name.clone(), title: Some(name.clone()), elements, screenshot: None, network: Vec::new() };
        return Ok((source(format!("{name} bundle folder")), observation, 0));
    }

    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let archive = zip::parse(&bytes, 20_000).map_err(|error| error.to_string())?;
    let mut elements = Vec::new();
    let mut extracted = 0u64;
    let mut total_bytes = 0u64;

    if lower.ends_with(".ipa") {
        let bundle = archive
            .entries
            .iter()
            .find_map(|entry| entry.name.strip_prefix("Payload/").and_then(|rest| rest.split('/').next()).filter(|name| name.ends_with(".app")))
            .ok_or("no app bundle under Payload/")?
            .to_string();
        let info_name = format!("Payload/{bundle}/Info.plist");
        let info_entry = archive.entries.iter().find(|entry| entry.name == info_name).ok_or("the bundle has no Info.plist")?;
        let info_bytes = zip::read_entry(&bytes, info_entry, 1 << 20).map_err(|error| error.to_string())?;
        let dict = match craft_anything_formats::plist::parse(&info_bytes).map_err(|error| error.to_string())? {
            craft_anything_formats::plist::Value::Dict(dict) => dict,
            _ => return Err("the bundle's Info.plist is not a dictionary".into()),
        };
        let name = plist_string(&dict, "CFBundleDisplayName").or_else(|| plist_string(&dict, "CFBundleName")).unwrap_or("App").to_string();
        if let Some(bundle_id) = plist_string(&dict, "CFBundleIdentifier") {
            elements.push(UiElement { role: "bundle-id".into(), label: bundle_id.to_string(), value: None, frame: None });
        }
        for entry in &archive.entries {
            let rest = entry.name.strip_prefix("Payload/").unwrap_or(&entry.name);
            if (entry.name.ends_with(".nib") || entry.name.ends_with(".storyboardc")) && rest.starts_with(&bundle) {
                elements.push(UiElement {
                    role: "screen-file".into(),
                    label: entry.name.rsplit('/').next().unwrap_or(&entry.name).to_string(),
                    value: None,
                    frame: None,
                });
            }
        }
        extracted = extract_entries(&bytes, &archive, extract_to, &format!("Payload/{bundle}/"), &mut total_bytes)?;
        let observation =
            ScreenObservation { source_id: "binary".into(), screen: name.clone(), title: Some(name.clone()), elements, screenshot: None, network: Vec::new() };
        Ok((source(format!("{name} package ({bundle})")), observation, extracted))
    } else if lower.ends_with(".apk") {
        if !archive.entries.iter().any(|entry| entry.name == "AndroidManifest.xml") {
            return Err("no AndroidManifest.xml".into());
        }
        let layouts = archive.entries.iter().filter(|entry| entry.name.starts_with("res/layout") && entry.name.ends_with(".xml")).count();
        elements.push(UiElement { role: "layouts".into(), label: format!("{layouts} layout file(s)"), value: None, frame: None });
        for entry in &archive.entries {
            if entry.name.starts_with("res/layout") && entry.name.ends_with(".xml") {
                elements.push(UiElement {
                    role: "screen-file".into(),
                    label: entry.name.rsplit('/').next().unwrap_or(&entry.name).to_string(),
                    value: None,
                    frame: None,
                });
            }
        }
        extracted = extract_entries(&bytes, &archive, extract_to, "", &mut total_bytes)?;
        let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_else(|| "App".into());
        let observation =
            ScreenObservation { source_id: "binary".into(), screen: name.clone(), title: Some(name.clone()), elements, screenshot: None, network: Vec::new() };
        Ok((source(format!("{name} package (APK)")), observation, extracted))
    } else {
        Err("not an .ipa, .apk or .app bundle".into())
    }
}

/// Extract the entries under `prefix` into `extract_to`, bounded by file count and total
/// bytes, refusing names that would escape the folder. Returns the file count written.
fn extract_entries(
    bytes: &[u8],
    archive: &craft_anything_formats::zip::ZipArchive,
    extract_to: &Path,
    prefix: &str,
    total_bytes: &mut u64,
) -> Result<u64, String> {
    use craft_anything_formats::zip;
    let mut written = 0u64;
    for entry in &archive.entries {
        if written >= MAX_BUNDLE_FILES as u64 || *total_bytes >= MAX_BUNDLE_BYTES {
            break;
        }
        let Some(rest) = entry.name.strip_prefix(prefix) else { continue };
        if rest.is_empty() || entry.is_dir {
            continue;
        }
        if rest.split('/').any(|part| part == ".." || part.is_empty()) {
            continue;
        }
        let Ok(data) = zip::read_entry(bytes, entry, MAX_BUNDLE_BYTES) else { continue };
        *total_bytes += data.len() as u64;
        if *total_bytes > MAX_BUNDLE_BYTES {
            break;
        }
        let target = extract_to.join(rest);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&target, &data).map_err(|error| error.to_string())?;
        written += 1;
    }
    Ok(written)
}
