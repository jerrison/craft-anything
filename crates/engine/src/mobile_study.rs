//! The fused mobile Study: everything learned about a phone app before and while cloning it,
//! merged from every available source with provenance kept per fact. See `docs/adr/0001`..`0003`
//! and the glossary: supplied captures, live sessions and the package itself all write
//! observations in; fusion keeps one account per screen, live observation wins conflicts, and
//! losing evidence is retained with its source.

use craft_anything_evidence::ToolError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Marker replacing a secret or personal value in anything the builder may read.
pub const REDACTED: &str = "«redacted»";

/// One way evidence about the original arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum InputMode {
    /// Screenshots or a recording the person supplies.
    Supplied,
    /// The real app, watched running on a phone or the simulator.
    Live,
    /// The app's own package file (`.ipa`, `.apk`), studied statically.
    Binary,
}

impl InputMode {
    /// Conflict precedence: live observation wins, then supplied captures, then the package.
    pub fn precedence(self) -> u8 {
        match self {
            InputMode::Live => 3,
            InputMode::Supplied => 2,
            InputMode::Binary => 1,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            InputMode::Supplied => "supplied",
            InputMode::Live => "live",
            InputMode::Binary => "binary",
        }
    }
}

/// One delivery of evidence within an input mode: a set of supplied pictures, one live
/// session, or one package file. Provenance names sources by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StudySource {
    pub id: String,
    pub mode: InputMode,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at_ms: Option<u64>,
}

/// One control or piece of text on a screen, as one source saw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiElement {
    /// What kind of control it is (`button`, `text`, `secure-field`, …).
    pub role: String,
    /// Its visible label or text.
    pub label: String,
    /// What it currently shows, when it shows a value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Its frame (`[x1, y1, x2, y2]`) when the source reported one, so a traversal can tap it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<[f64; 4]>,
}

/// One network call a live session saw, with secrets already removed from the address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkEntry {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

/// One source's account of one screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenObservation {
    /// The source this came from ([`StudySource::id`]).
    pub source_id: String,
    /// The screen's key or title; fusion groups by its normalised form.
    pub screen: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<UiElement>,
    /// Where this source's picture of the screen is kept, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<NetworkEntry>,
}

/// A fused fact and the source it was won from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provenanced<T> {
    pub value: T,
    pub source_id: String,
}

/// One element of a fused screen: the winning account, with every source that saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FusedElement {
    pub role: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Provenanced<String>>,
    pub source_ids: Vec<String>,
}

/// The network shape of a fused screen, merged across sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FusedNetwork {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<u16>,
    pub source_ids: Vec<String>,
}

/// One screen of the fused Study, with every observation retained behind it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FusedScreen {
    /// Normalised screen key.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Provenanced<String>>,
    pub elements: Vec<FusedElement>,
    /// Every source's picture, winning source first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<Provenanced<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<FusedNetwork>,
    /// All observations fused into this screen, losing ones included.
    pub observations: Vec<ScreenObservation>,
}

/// One side of a conflict: what a source said, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConflictSide {
    pub source_id: String,
    pub mode: InputMode,
    pub value: String,
}

/// Two sources giving different accounts of the same screen fact. The winner is live
/// observation when a live source is involved (ADR 0003); the loser is kept, not deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StudyConflict {
    pub screen: String,
    /// Which fact disagreed (`title`, or `element:<role>:<label>:value`).
    pub field: String,
    pub winner: ConflictSide,
    pub loser: ConflictSide,
}

/// The fused Study for one clone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FusedStudy {
    pub sources: Vec<StudySource>,
    pub screens: Vec<FusedScreen>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<StudyConflict>,
}

/// The key fusion groups observations by: lower-case, runs of non-alphanumerics folded to
/// one dash, edges trimmed. Empty when nothing usable remains.
pub fn screen_key(text: &str) -> String {
    let mut key = String::with_capacity(text.len());
    let mut dashed = true; // trims leading dashes
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                key.push(lower);
            }
            dashed = false;
        } else if !dashed {
            key.push('-');
            dashed = true;
        }
    }
    while key.ends_with('-') {
        key.pop();
    }
    key
}

/// Fuse every observation into one Study. Observations naming an unknown source, or with
/// no usable screen key, are left out: provenance must name a declared source.
pub fn fuse(sources: Vec<StudySource>, observations: Vec<ScreenObservation>) -> FusedStudy {
    let by_id: BTreeMap<&str, &StudySource> = sources.iter().map(|source| (source.id.as_str(), source)).collect();
    let mut grouped: BTreeMap<String, Vec<ScreenObservation>> = BTreeMap::new();
    for observation in observations {
        if !by_id.contains_key(observation.source_id.as_str()) {
            continue;
        }
        let key = screen_key(&observation.screen);
        if key.is_empty() {
            continue;
        }
        grouped.entry(key).or_default().push(observation);
    }

    let side = |source_id: &str, value: &str| ConflictSide {
        source_id: source_id.to_string(),
        mode: by_id.get(source_id).map_or(InputMode::Binary, |s| s.mode),
        value: value.to_string(),
    };
    let mut screens = Vec::new();
    let mut conflicts = Vec::new();
    for (key, mut screen_observations) in grouped {
        // Winning order: live before supplied before binary, newest first within a mode,
        // source id as the deterministic tie-break.
        screen_observations.sort_by(|a, b| {
            let (source_a, source_b) = (by_id[a.source_id.as_str()], by_id[b.source_id.as_str()]);
            source_b
                .mode
                .precedence()
                .cmp(&source_a.mode.precedence())
                .then(source_b.captured_at_ms.unwrap_or(0).cmp(&source_a.captured_at_ms.unwrap_or(0)))
                .then_with(|| a.source_id.cmp(&b.source_id))
        });

        let mut title: Option<Provenanced<String>> = None;
        for observation in &screen_observations {
            let Some(text) = observation.title.as_ref().filter(|t| !t.trim().is_empty()) else { continue };
            match &title {
                None => title = Some(Provenanced { value: text.clone(), source_id: observation.source_id.clone() }),
                Some(winner) if winner.value != *text => conflicts.push(StudyConflict {
                    screen: key.clone(),
                    field: "title".into(),
                    winner: side(&winner.source_id, &winner.value),
                    loser: side(&observation.source_id, text),
                }),
                Some(_) => {}
            }
        }

        struct ElementAcc {
            identity: String,
            role: String,
            label: String,
            value: Option<Provenanced<String>>,
            source_ids: Vec<String>,
        }
        let mut elements: Vec<ElementAcc> = Vec::new();
        for observation in &screen_observations {
            for element in &observation.elements {
                let identity = format!("{}:{}", element.role.trim().to_lowercase(), element.label.trim().to_lowercase());
                let index = elements.iter().position(|acc| acc.identity == identity).unwrap_or_else(|| {
                    elements.push(ElementAcc {
                        identity: identity.clone(),
                        role: element.role.clone(),
                        label: element.label.clone(),
                        value: None,
                        source_ids: Vec::new(),
                    });
                    elements.len() - 1
                });
                let acc = &mut elements[index];
                if !acc.source_ids.contains(&observation.source_id) {
                    acc.source_ids.push(observation.source_id.clone());
                }
                if let Some(value) = &element.value {
                    match &acc.value {
                        None => acc.value = Some(Provenanced { value: value.clone(), source_id: observation.source_id.clone() }),
                        Some(winner) if winner.value != *value => {
                            let (winner_source, winner_text) = (winner.source_id.clone(), winner.value.clone());
                            let field = format!("element:{}:{}:value", acc.role, acc.label);
                            conflicts.push(StudyConflict {
                                screen: key.clone(),
                                field,
                                winner: side(&winner_source, &winner_text),
                                loser: side(&observation.source_id, value),
                            });
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        let fused_elements: Vec<FusedElement> =
            elements.into_iter().map(|acc| FusedElement { role: acc.role, label: acc.label, value: acc.value, source_ids: acc.source_ids }).collect();

        let screenshots = screen_observations
            .iter()
            .filter_map(|observation| observation.screenshot.as_ref().map(|shot| Provenanced { value: shot.clone(), source_id: observation.source_id.clone() }))
            .collect();

        let mut network: Vec<FusedNetwork> = Vec::new();
        for observation in &screen_observations {
            for entry in &observation.network {
                let method = entry.method.to_uppercase();
                let index = network.iter().position(|e| e.method == method && e.url == entry.url).unwrap_or_else(|| {
                    network.push(FusedNetwork { method: method.clone(), url: entry.url.clone(), statuses: Vec::new(), source_ids: Vec::new() });
                    network.len() - 1
                });
                let merged = &mut network[index];
                if !merged.source_ids.contains(&observation.source_id) {
                    merged.source_ids.push(observation.source_id.clone());
                }
                if let Some(status) = entry.status
                    && !merged.statuses.contains(&status)
                {
                    merged.statuses.push(status);
                }
            }
        }
        for entry in &mut network {
            entry.statuses.sort_unstable();
        }

        screens.push(FusedScreen { key, title, elements: fused_elements, screenshots, network, observations: screen_observations });
    }
    conflicts.sort_by(|a, b| {
        a.screen
            .cmp(&b.screen)
            .then_with(|| a.field.cmp(&b.field))
            .then_with(|| a.loser.source_id.cmp(&b.loser.source_id))
            .then_with(|| a.loser.value.cmp(&b.loser.value))
    });
    FusedStudy { sources, screens, conflicts }
}

/// Whether a JSON object key names a secret or personal value, so its value must never reach
/// the builder. Fail-closed: compound keys containing a secret segment count, whatever the
/// exact spelling (`access_token`, `x-api-key`, `sessionCookie`).
const SECRET_SEGMENTS: &[&str] = &[
    "token",
    "tokens",
    "secret",
    "secrets",
    "password",
    "passwd",
    "pwd",
    "auth",
    "authorization",
    "cookie",
    "cookies",
    "session",
    "sessions",
    "credential",
    "credentials",
    "apikey",
];
const SECRET_SUBSTRINGS: &[&str] = &["token", "secret", "password", "passwd", "cookie", "session", "credential", "apikey", "authorization"];

/// A key split into lower-case segments on punctuation and camel-case humps, so
/// `sessionCookie` reads as `session` + `cookie` and `x-api-key` as three segments.
fn key_segments(key: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for ch in key.chars() {
        if ch.is_alphanumeric() {
            if ch.is_uppercase() && previous_lower && !current.is_empty() {
                segments.push(current.to_lowercase());
                current.clear();
            }
            current.push(ch);
            previous_lower = ch.is_lowercase() || ch.is_ascii_digit();
        } else {
            if !current.is_empty() {
                segments.push(current.to_lowercase());
                current.clear();
            }
            previous_lower = false;
        }
    }
    if !current.is_empty() {
        segments.push(current.to_lowercase());
    }
    segments
}

pub fn is_secret_key(key: &str) -> bool {
    let segments = key_segments(key);
    if segments.iter().any(|segment| SECRET_SEGMENTS.contains(&segment.as_str())) {
        return true;
    }
    if segments.len() > 1 && segments.iter().any(|segment| segment == "key") {
        return true;
    }
    let lower = key.to_lowercase();
    SECRET_SUBSTRINGS.iter().any(|hint| lower.contains(hint))
}

/// Whether a free-text token (a query or cookie name, a JSON-ish key) names a secret,
/// including spellings no list enumerates: any token carrying a secret hint counts.
fn secretish_token(token: &str) -> bool {
    if is_secret_key(token) {
        return true;
    }
    let lower = token.to_lowercase();
    SECRET_SUBSTRINGS.iter().any(|hint| lower.contains(hint))
}

fn is_key_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

fn is_value_end(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | '"' | '\'' | '}' | ']' | ')')
}

/// The length of an authorization scheme (`Bearer`, `Basic`) at `chars[i]`, when it stands
/// as its own word followed by a value.
fn scheme_at(chars: &[char], i: usize) -> Option<usize> {
    if i > 0 && chars[i - 1].is_alphanumeric() {
        return None;
    }
    for scheme in ["bearer", "basic"] {
        let end = i + scheme.len();
        if end < chars.len() && chars[i..end].iter().collect::<String>().to_lowercase() == scheme && chars[end] == ' ' {
            return Some(scheme.len());
        }
    }
    None
}

/// Whether a run of token characters is a JWT: three base64url parts, the first a JSON
/// header (`eyJ…`).
fn is_jwt(run: &str) -> bool {
    let mut parts = run.split('.');
    let Some(first) = parts.next() else { return false };
    first.len() >= 8
        && first.starts_with("eyJ")
        && parts.count() >= 2
        && run.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')))
}

fn is_email(run: &str) -> bool {
    let Some((local, domain)) = run.split_once('@') else { return false };
    !local.is_empty()
        && local.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'))
        && domain.rsplit_once('.').is_some_and(|(before, tld)| !before.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
        && domain.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
}

/// Redact secrets and personal data from free text: authorization schemes, secret-named
/// `key=value` pairs (query strings and cookie pairs included), JWT-shaped tokens, and
/// e-mail addresses. Unrecognised spellings of a secret-named key still redact.
/// Redact the value after every authorization scheme (`Bearer …`, `Basic …`), keeping the
/// scheme word itself. Runs before the pair pass so `Authorization: Bearer …` loses the
/// token, not the word `Bearer`.
fn redact_schemes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(scheme_len) = scheme_at(&chars, i) {
            let mut value_start = i + scheme_len;
            while value_start < chars.len() && chars[value_start] == ' ' {
                value_start += 1;
            }
            let mut value_end = value_start;
            while value_end < chars.len() && !is_value_end(chars[value_end]) {
                value_end += 1;
            }
            if value_end > value_start {
                out.extend(&chars[i..value_start]);
                out.push_str(REDACTED);
                i = value_end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn redact_text(text: &str) -> String {
    // First pass: secret-named key/value pairs, char by char (schemes already redacted).
    let schemed = redact_schemes(text);
    let chars: Vec<char> = schemed.chars().collect();
    let mut flagged = String::with_capacity(schemed.len());
    let mut i = 0;
    while i < chars.len() {
        if is_key_char(chars[i]) && (i == 0 || !is_key_char(chars[i - 1])) {
            let start = i;
            let mut token_end = i;
            while token_end < chars.len() && is_key_char(chars[token_end]) {
                token_end += 1;
            }
            let token: String = chars[start..token_end].iter().collect();
            if secretish_token(&token) {
                let mut cursor = token_end;
                while cursor < chars.len() && matches!(chars[cursor], ' ' | '"' | '\'' | '`') {
                    cursor += 1;
                }
                if cursor < chars.len() && matches!(chars[cursor], '=' | ':') {
                    cursor += 1;
                    while cursor < chars.len() && matches!(chars[cursor], ' ' | '"' | '\'' | '`') {
                        cursor += 1;
                    }
                    // A cookie header's whole value goes, every pair in it included.
                    let whole_line = token.to_lowercase().contains("cookie");
                    let value_end = {
                        let mut end = cursor;
                        while end < chars.len() && if whole_line { chars[end] != '\n' } else { !is_value_end(chars[end]) } {
                            end += 1;
                        }
                        end
                    };
                    if value_end > cursor {
                        flagged.extend(&chars[start..cursor]);
                        flagged.push_str(REDACTED);
                        i = value_end;
                        continue;
                    }
                }
            }
        }
        flagged.push(chars[i]);
        i += 1;
    }
    // Second pass: whole token runs that are JWTs or e-mail addresses.
    let chars: Vec<char> = flagged.chars().collect();
    let mut out = String::with_capacity(flagged.len());
    let mut i = 0;
    while i < chars.len() {
        if is_key_char(chars[i]) || chars[i] == '@' || chars[i] == '%' || chars[i] == '+' {
            let start = i;
            while i < chars.len() && (is_key_char(chars[i]) || matches!(chars[i], '@' | '%' | '+')) {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            if is_jwt(&run) || is_email(&run) {
                out.push_str(REDACTED);
            } else {
                out.push_str(&run);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Redact a JSON value for builder evidence: secret-named keys lose their whole value,
/// strings pass through [`redact_text`].
pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(entries) => {
            let mut redacted = serde_json::Map::with_capacity(entries.len());
            for (key, entry) in entries {
                let cleaned = if is_secret_key(key) { Value::String(REDACTED.to_string()) } else { redact_value(entry) };
                redacted.insert(redact_text(key), cleaned);
            }
            Value::Object(redacted)
        }
        other => other.clone(),
    }
}

/// The ingest step: a raw observation becomes builder-safe by redacting its text fields.
/// Screenshot references are paths, not content, and stay as they are.
pub fn redact_for_study(mut observation: ScreenObservation) -> ScreenObservation {
    observation.title = observation.title.map(|t| redact_text(&t));
    for element in &mut observation.elements {
        element.label = redact_text(&element.label);
        // A secure field's value is a credential whatever it holds: never builder evidence.
        let secure = element.role.to_lowercase().contains("secure") || element.role.to_lowercase().contains("password");
        element.value = element.value.take().map(|v| if secure { REDACTED.to_string() } else { redact_text(&v) });
    }
    for entry in &mut observation.network {
        entry.url = redact_text(&entry.url);
    }
    observation
}

/// Why traversal stopped for a person: a place only they may pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffReason {
    SignIn,
    SecondFactor,
    Paywall,
}

/// What the explorer does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ExplorerStep {
    /// Keep driving.
    Continue,
    /// Stop and hand over to the person; resume only through [`Explorer::resume`].
    Handoff(HandoffReason),
}

/// Read a screen's text for a place only a person may pass: a password field or sign-in
/// wording, a one-time code prompt, or a purchase wall. Pausing too readily is safe (the
/// person resumes); driving through automatically is not.
pub fn classify_screen(title: &str, elements: &[UiElement]) -> ExplorerStep {
    let mut haystack = title.to_lowercase();
    for element in elements {
        haystack.push(' ');
        haystack.push_str(&element.label.to_lowercase());
        haystack.push(' ');
        haystack.push_str(&element.role.to_lowercase());
    }
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| haystack.contains(phrase));
    if has(&[
        "verification code",
        "one-time code",
        "one time code",
        "two-factor",
        "two factor",
        "2fa",
        "authenticator",
        "enter the code",
        "security code",
        "confirmation code",
    ]) {
        return ExplorerStep::Handoff(HandoffReason::SecondFactor);
    }
    if has(&["paywall", "free trial", "start trial", "trial ended", "upgrade to pro", "upgrade to premium", "subscribe to continue", "restore purchase"]) {
        return ExplorerStep::Handoff(HandoffReason::Paywall);
    }
    let password_field = elements.iter().any(|element| {
        let role = element.role.to_lowercase();
        role.contains("secure") || role.contains("password")
    });
    if password_field || has(&["sign in", "log in", "welcome back", "forgot password", "forgotten password", "create account", "create your account"]) {
        return ExplorerStep::Handoff(HandoffReason::SignIn);
    }
    ExplorerStep::Continue
}

/// The automatic explorer's memory: which screens it has visited, and whether it is
/// currently handed over to the person. It never stores or types credentials: a handoff
/// stays in force until [`Explorer::resume`] is called after the person passes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Explorer {
    pub visited: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_handoff: Option<HandoffReason>,
}

impl Explorer {
    pub fn new() -> Explorer {
        Explorer::default()
    }

    /// Record a screen and decide what happens next. While handed over, every further
    /// screen keeps returning the same handoff until resumed.
    pub fn observe(&mut self, screen_key: &str, step: ExplorerStep) -> ExplorerStep {
        if !screen_key.is_empty() && !self.visited.iter().any(|visited| visited == screen_key) {
            self.visited.push(screen_key.to_string());
        }
        if let Some(reason) = self.pending_handoff {
            return ExplorerStep::Handoff(reason);
        }
        if let ExplorerStep::Handoff(reason) = step {
            self.pending_handoff = Some(reason);
        }
        step
    }

    /// The person passed the gate; traversal may continue from the next screen.
    pub fn resume(&mut self) {
        self.pending_handoff = None;
    }

    pub fn handed_over(&self) -> bool {
        self.pending_handoff.is_some()
    }
}

/// Delete the raw local captures under `dir`: raw captures stay local only, and this is
/// the path that removes them. Returns how many files were removed;
/// a missing directory is already purged, and a symbolic-link root is refused.
pub fn purge_raw_captures(dir: &Path) -> Result<u64, ToolError> {
    let metadata = match std::fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(ToolError::io(dir.display(), error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(ToolError::invalid(format!("{} is a symbolic link, so it is not purged through the link.", dir.display()))
            .with_remediation("Purge the folder the link points to, or remove the link itself."));
    }
    if metadata.is_file() {
        std::fs::remove_file(dir).map_err(|error| ToolError::io(dir.display(), error))?;
        return Ok(1);
    }
    let removed = count_files(dir);
    std::fs::remove_dir_all(dir).map_err(|error| ToolError::io(dir.display(), error))?;
    Ok(removed)
}

/// How many regular files sit under `dir`, not following links out of it.
fn count_files(dir: &Path) -> u64 {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => stack.push(path),
                Ok(file_type) if file_type.is_file() => count += 1,
                _ => {}
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(id: &str, mode: InputMode) -> StudySource {
        StudySource { id: id.into(), mode, label: id.into(), captured_at_ms: None }
    }

    fn element(role: &str, label: &str, value: Option<&str>) -> UiElement {
        UiElement { role: role.into(), label: label.into(), value: value.map(Into::into), frame: None }
    }

    fn observation(source_id: &str, screen: &str) -> ScreenObservation {
        ScreenObservation { source_id: source_id.into(), screen: screen.into(), title: None, elements: Vec::new(), screenshot: None, network: Vec::new() }
    }

    #[test]
    fn screen_keys_fold_case_and_punctuation() {
        assert_eq!(screen_key("  Home — you're in! "), screen_key("home you re in"));
        assert!(screen_key("Home").starts_with("home"));
        assert_eq!(screen_key("!!!"), "");
    }

    /// Live observation wins a title conflict; the losing account stays in the study with
    /// its provenance, and the conflict is reported.
    #[test]
    fn live_title_wins_conflict_and_loser_is_retained() {
        let mut supplied = observation("shots", "Home");
        supplied.title = Some("Old Home".into());
        let mut live = observation("session-1", "home");
        live.title = Some("Home".into());
        let study = fuse(vec![source("shots", InputMode::Supplied), source("session-1", InputMode::Live)], vec![supplied, live]);
        assert_eq!(study.screens.len(), 1);
        let screen = &study.screens[0];
        let title = screen.title.as_ref().unwrap();
        assert_eq!(title.value, "Home");
        assert_eq!(title.source_id, "session-1");
        assert_eq!(screen.observations.len(), 2, "losing evidence is retained");
        assert_eq!(study.conflicts.len(), 1);
        assert_eq!(study.conflicts[0].field, "title");
        assert_eq!(study.conflicts[0].winner.source_id, "session-1");
        assert_eq!(study.conflicts[0].winner.mode, InputMode::Live);
        assert_eq!(study.conflicts[0].loser.source_id, "shots");
        assert_eq!(study.conflicts[0].loser.value, "Old Home");
    }

    /// Precedence is per screen: a screen only the supplied pictures reached still fuses
    /// from them, with no conflict invented against an absent live session.
    #[test]
    fn screen_seen_by_one_source_fuses_from_it() {
        let mut only = observation("shots", "Settings");
        only.elements = vec![element("button", "Dark mode", Some("On"))];
        let study = fuse(vec![source("shots", InputMode::Supplied), source("s1", InputMode::Live)], vec![only]);
        assert_eq!(study.screens.len(), 1);
        assert_eq!(study.screens[0].elements.len(), 1);
        assert_eq!(study.screens[0].elements[0].value.as_ref().unwrap().value, "On");
        assert!(study.conflicts.is_empty());
    }

    /// An element value seen live overrides the same element supplied; a value seen by
    /// only one source is not a conflict.
    #[test]
    fn live_element_value_wins_and_single_sightings_do_not_conflict() {
        let mut supplied = observation("shots", "Player");
        supplied.elements = vec![element("button", "Volume", Some("40%")), element("text", "Now playing", Some("Song A"))];
        let mut live = observation("s1", "Player");
        live.elements = vec![element("button", "Volume", Some("70%"))];
        let study = fuse(vec![source("shots", InputMode::Supplied), source("s1", InputMode::Live)], vec![supplied, live]);
        let screen = &study.screens[0];
        let volume = screen.elements.iter().find(|e| e.label == "Volume").unwrap();
        assert_eq!(volume.value.as_ref().unwrap().value, "70%");
        assert_eq!(volume.value.as_ref().unwrap().source_id, "s1");
        assert!(volume.source_ids.contains(&"shots".to_string()));
        assert_eq!(study.conflicts.len(), 1);
        assert!(study.conflicts[0].field.ends_with(":value"));
        assert_eq!(study.conflicts[0].loser.value, "40%");
    }

    /// Observations must name a declared source and a usable screen; anything else is left
    /// out rather than fused under invented provenance.
    #[test]
    fn unknown_sources_and_empty_keys_are_left_out() {
        let study = fuse(vec![source("shots", InputMode::Supplied)], vec![observation("ghost", "Home"), observation("shots", "!!!")]);
        assert!(study.screens.is_empty());
    }

    /// Network shape merges across sources by method and address, keeping both provenances.
    #[test]
    fn network_merges_across_sources() {
        let mut a = observation("pkg", "Home");
        a.network = vec![NetworkEntry { method: "get".into(), url: "https://api.example.test/feed".into(), status: Some(200) }];
        let mut b = observation("s1", "Home");
        b.network = vec![NetworkEntry { method: "GET".into(), url: "https://api.example.test/feed".into(), status: Some(304) }];
        let study = fuse(vec![source("pkg", InputMode::Binary), source("s1", InputMode::Live)], vec![a, b]);
        let network = &study.screens[0].network;
        assert_eq!(network.len(), 1);
        assert_eq!(network[0].statuses, vec![200, 304]);
        assert_eq!(network[0].source_ids.len(), 2);
    }

    #[test]
    fn redaction_removes_secrets_and_personal_data_from_text() {
        for (text, secret) in [
            ("Authorization: Bearer abc123secrettoken", "abc123secrettoken"),
            ("GET /feed?token=hunter2hunter2&page=1", "hunter2hunter2"),
            ("Cookie: sessionid=zzz999yyy888; theme=dark", "zzz999yyy888"),
            ("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signaturepart", "eyJhbGciOiJIUzI1NiJ9"),
            ("signed in as jane.doe@example.test", "jane.doe@example.test"),
            ("x-session-thing: please-rotate-me-42", "please-rotate-me-42"),
        ] {
            let out = redact_text(text);
            assert!(!out.contains(secret), "{secret} survived in {out:?} from {text:?}");
            assert!(out.contains(REDACTED), "{text:?} was not marked redacted: {out:?}");
        }
        assert_eq!(redact_text("Save changes to the playlist"), "Save changes to the playlist");
        assert_eq!(redact_text("theme=dark&page=2"), "theme=dark&page=2");
    }

    /// A secret-shaped spelling nobody enumerated still redacts: the key rule is about what
    /// the key means, not a list of exact names.
    #[test]
    fn redaction_catches_unenumerated_secret_spellings() {
        for text in ["refreshTokenValue=s3cr3t-value-here", "my_session_cookie_thing=s3cr3t-value-here", "\"apiKey\": \"s3cr3t-value-here\""] {
            let out = redact_text(text);
            assert!(!out.contains("s3cr3t-value-here"), "{text:?} leaked as {out:?}");
        }
    }

    #[test]
    fn secret_keys_are_recognised_by_meaning_not_spelling() {
        for key in ["access_token", "X-Api-Key", "sessionCookie", "license_key", "password", "Authorization"] {
            assert!(is_secret_key(key), "{key} should count as secret");
        }
        for key in ["label", "keyboard", "monkey", "key"] {
            assert!(!is_secret_key(key), "{key} should not count as secret");
        }
    }

    #[test]
    fn redact_value_strips_secret_keys_and_keeps_the_rest() {
        let value = json!({"access_token": "tok123", "label": "Hi", "nested": {"x-api-key": "k9", "items": ["a"]}});
        let out = redact_value(&value);
        let text = out.to_string();
        assert!(!text.contains("tok123") && !text.contains("k9"), "secrets survived: {text}");
        assert_eq!(out["label"], "Hi");
        assert_eq!(out["nested"]["items"][0], "a");
    }

    #[test]
    fn ingest_redacts_observation_text_but_keeps_picture_paths() {
        let mut obs = observation("s1", "Home");
        obs.title = Some("Hi jane@example.test".into());
        obs.elements = vec![element("text", "token=abc123secrettoken", None)];
        obs.screenshot = Some("capture/screen-1.png".into());
        obs.network = vec![NetworkEntry { method: "GET".into(), url: "https://x.test/?token=abc123secrettoken".into(), status: Some(200) }];
        let out = redact_for_study(obs);
        assert!(!out.title.unwrap().contains("jane@example.test"));
        assert!(!out.elements[0].label.contains("abc123secrettoken"));
        assert!(!out.network[0].url.contains("abc123secrettoken"));
        assert_eq!(out.screenshot.as_deref(), Some("capture/screen-1.png"));
    }

    #[test]
    fn explorer_pauses_at_sign_in_second_factor_and_paywall() {
        let password = vec![element("secure-field", "Password", None)];
        assert_eq!(classify_screen("Welcome back", &password), ExplorerStep::Handoff(HandoffReason::SignIn));
        let code = vec![element("text", "Enter the verification code we sent you", None)];
        assert_eq!(classify_screen("Check your messages", &code), ExplorerStep::Handoff(HandoffReason::SecondFactor));
        let wall = vec![element("button", "Start free trial", None), element("text", "Upgrade to Pro to continue", None)];
        assert_eq!(classify_screen("Go Pro", &wall), ExplorerStep::Handoff(HandoffReason::Paywall));
        let home = vec![element("button", "Play", None)];
        assert_eq!(classify_screen("Home", &home), ExplorerStep::Continue);
    }

    /// A handoff sticks: further screens keep handing over until a person resumes, and
    /// visited screens are remembered once each, in order.
    #[test]
    fn explorer_handoff_sticks_until_resumed() {
        let mut explorer = Explorer::new();
        assert_eq!(explorer.observe("home", ExplorerStep::Continue), ExplorerStep::Continue);
        assert_eq!(explorer.observe("sign-in", ExplorerStep::Handoff(HandoffReason::SignIn)), ExplorerStep::Handoff(HandoffReason::SignIn));
        assert!(explorer.handed_over());
        assert_eq!(explorer.observe("home", ExplorerStep::Continue), ExplorerStep::Handoff(HandoffReason::SignIn));
        explorer.resume();
        assert!(!explorer.handed_over());
        assert_eq!(explorer.observe("home", ExplorerStep::Continue), ExplorerStep::Continue);
        assert_eq!(explorer.visited, vec!["home".to_string(), "sign-in".to_string()]);
    }

    #[test]
    fn purge_removes_raw_captures_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(raw.join("session")).unwrap();
        std::fs::write(raw.join("session/shot.png"), b"x").unwrap();
        std::fs::write(raw.join("trace.har"), b"y").unwrap();
        let removed = purge_raw_captures(&raw).unwrap();
        assert!(removed >= 2);
        assert!(!raw.exists());
        assert_eq!(purge_raw_captures(&raw).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn purge_refuses_a_symlink_root() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(purge_raw_captures(&link).is_err());
        assert!(target.join("keep.txt").exists());
    }
}
