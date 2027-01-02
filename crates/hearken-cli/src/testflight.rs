//! TestFlight "What to Test" validation, localization upload, and group
//! distribution.
//!
//! Plain-language notes are checked before any build or upload starts, so an
//! invalid note fails immediately. After upload, the build is waited on until
//! App Store Connect finishes processing it, its `betaBuildLocalizations`
//! entry is created or updated, every requested external tester group receives
//! the build (all external groups by default, alongside the Internal group
//! which App Store Connect notifies automatically), and the build is submitted
//! for Beta App Review when at least one external group was added.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use crate::ios_signing::{self, Api};

/// App Store Connect's maximum length for a build's "What to Test" text.
pub const MAX_WHAT_TO_TEST_LEN: usize = 4000;

/// Default TestFlight localization locale.
pub const DEFAULT_LOCALE: &str = "en-US";

/// Environment variable carrying the "What to Test" note when not passed as a
/// flag.
pub const WHATS_NEW_ENV: &str = "TESTFLIGHT_WHATS_NEW";

/// Environment variable selecting TestFlight groups (`all`, `internal`, or
/// comma-separated external group names).
pub const GROUPS_ENV: &str = "TESTFLIGHT_GROUPS";

/// Environment variable overriding the localization locale (default `en-US`).
pub const LOCALE_ENV: &str = "TESTFLIGHT_LOCALE";

/// Which TestFlight tester groups receive a build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GroupSelection {
    /// Internal group (automatic) plus every external beta group on the app.
    #[default]
    All,
    /// Internal group only; no external group assignment or beta review.
    InternalOnly,
    /// Internal group plus these specific external beta group names.
    Named(Vec<String>),
}

impl GroupSelection {
    /// Parses `all`, `internal`, or a comma-separated list of external group
    /// names.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            return Ok(GroupSelection::All);
        }
        if trimmed.eq_ignore_ascii_case("internal") {
            return Ok(GroupSelection::InternalOnly);
        }
        let names: Vec<String> = trimmed
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if names.is_empty() {
            return Err(
                "TestFlight --groups cannot be empty; use all, internal, or group names.".into(),
            );
        }
        Ok(GroupSelection::Named(names))
    }

    /// True when the build will reach external testers outside the Internal
    /// group.
    pub fn includes_external(&self) -> bool {
        !matches!(self, GroupSelection::InternalOnly)
    }
}

/// Options for `hearken ios-distribute`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DistributeOptions {
    /// Only validate the "What to Test" note; do not contact App Store Connect.
    pub check_notes: bool,
    /// Bundle ID override (otherwise read from `[package.metadata.hearken]`).
    pub bundle_id: Option<String>,
    /// Short version (`CFBundleShortVersionString`, e.g. `1.2.0`) to disambiguate
    /// builds when build numbers are reused across versions.
    pub version: Option<String>,
    /// Build number (`CFBundleVersion`) already uploaded or being uploaded.
    pub build: Option<String>,
    /// Inline "What to Test" text.
    pub whats_new: Option<String>,
    /// Path to a UTF-8 file containing the "What to Test" text.
    pub whats_new_file: Option<PathBuf>,
    /// Localization locale (defaults to `en-US`).
    pub locale: Option<String>,
    /// Tester groups (`all`, `internal`, or comma-separated external group names).
    pub groups: Option<GroupSelection>,
    /// Optional `.ipa` to upload first with `altool` before waiting and distributing.
    pub ipa: Option<PathBuf>,
    /// Allow an empty note when distributing to internal testers only.
    pub allow_empty_internal: bool,
}

/// Summary of what `distribute_build` did in App Store Connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DistributionSummary {
    pub build_id: String,
    pub note_updated: bool,
    pub internal_groups: Vec<String>,
    pub external_groups: Vec<String>,
    pub review_submitted: bool,
    pub review_already_submitted: bool,
}

impl DistributionSummary {
    pub fn format_line(&self, build_number: &str) -> String {
        let note_part = if self.note_updated {
            "What to Test note updated"
        } else {
            "no What to Test note set"
        };
        if self.external_groups.is_empty() {
            if self.internal_groups.is_empty() {
                return format!(
                    "Build {build_number} ({note_part}): available to Internal testers only."
                );
            }
            return format!(
                "Build {build_number} ({note_part}): added to internal groups {} (Internal testers only).",
                self.internal_groups.join(", ")
            );
        }
        let groups = self.external_groups.join(", ");
        let review = if self.review_submitted {
            "submitted for Beta App Review"
        } else if self.review_already_submitted {
            "already submitted for Beta App Review"
        } else {
            "not submitted for Beta App Review"
        };
        format!(
            "Build {build_number} ({note_part}): added to {groups} (plus Internal) and {review}."
        )
    }
}

/// Loads the "What to Test" text from inline flag, file flag, or environment.
pub fn resolve_whats_new(
    inline: Option<&str>,
    file: Option<&std::path::Path>,
) -> Result<Option<String>, String> {
    if inline.is_some() && file.is_some() {
        return Err("Pass either --whats-new or --whats-new-file, not both.".into());
    }
    if let Some(path) = file {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Could not read What to Test file {}: {e}", path.display()))?;
        return Ok(Some(text.trim().to_string()));
    }
    if let Some(text) = inline {
        return Ok(Some(text.trim().to_string()));
    }
    if let Ok(env) = std::env::var(WHATS_NEW_ENV) {
        let trimmed = env.trim().to_string();
        if !trimmed.is_empty() {
            return Ok(Some(trimmed));
        }
    }
    Ok(None)
}

/// Resolves the "What to Test" note and validates it according to the target
/// group selection.
///
/// External distribution always requires a non-empty, plain-language note.
/// Any non-empty note is also validated even for verification or internal runs
/// so wording mistakes are caught early.
pub fn checked_whats_new(note: Option<&str>, require_note: bool) -> Result<Option<String>, String> {
    let trimmed = note.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        if require_note {
            let problems = validate_what_to_test("");
            return Err(problems.join("\n"));
        }
        return Ok(None);
    }
    let problems = validate_what_to_test(trimmed);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    Ok(Some(trimmed.to_string()))
}

// ---------------------------------------------------------------------------
// Plain-language "What to Test" validator
// ---------------------------------------------------------------------------

/// Returns a list of problems with a TestFlight "What to Test" note.
/// An empty vector means the note is ready for testers.
pub fn validate_what_to_test(note: &str) -> Vec<String> {
    let text = note.trim();
    if text.is_empty() {
        return vec![
            "TestFlight builds need a What to Test note. Pass --whats-new=\"...\" (or --whats-new-file=FILE): what to try in this build, in plain words.".into(),
        ];
    }

    let mut problems = Vec::new();
    let char_count = text.chars().count();
    if char_count > MAX_WHAT_TO_TEST_LEN {
        problems.push(format!(
            "The note is {char_count} characters; TestFlight takes at most {MAX_WHAT_TO_TEST_LEN}."
        ));
    }

    if let Some(hit) = find_commit_hash(text) {
        problems.push(format!("Drop the commit hash \"{hit}\"."));
    }
    if let Some(hit) = find_pr_or_github_ref(text) {
        problems.push(format!(
            "Drop the pull request or GitHub reference \"{hit}\"."
        ));
    }
    if let Some(hit) = find_boilerplate(text) {
        problems.push(format!(
            "Drop the build boilerplate \"{hit}\": say what to try instead."
        ));
    }
    if let Some(hit) = find_commit_prefix(text) {
        problems.push(format!(
            "\"{hit}\" is a commit prefix; write for testers instead."
        ));
    }
    if let Some(hit) = find_keyboard_term(text) {
        problems.push(format!(
            "\"{hit}\" is a keyboard key; testers play on iPhone and iPad, so name the touch action or on-screen button."
        ));
    }
    for (hit, american) in find_british_spellings(text) {
        problems.push(format!("Use American spelling: \"{hit}\" ({american})."));
    }

    problems
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn has_word_boundary_before(bytes: &[u8], start: usize) -> bool {
    start == 0 || !is_word_byte(bytes[start - 1])
}

fn has_word_boundary_after(bytes: &[u8], end: usize) -> bool {
    end >= bytes.len() || !is_word_byte(bytes[end])
}

/// Scans ASCII word tokens `(start, end, slice)` in `text`.
fn word_tokens(text: &str) -> Vec<(usize, usize, &str)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if is_word_byte(bytes[i]) {
            let start = i;
            while i < bytes.len() && is_word_byte(bytes[i]) {
                i += 1;
            }
            out.push((start, i, &text[start..i]));
        } else {
            i += 1;
        }
    }
    out
}

/// Finds a 7..=40-char hex token containing both a digit and a letter `a-f`.
fn find_commit_hash(text: &str) -> Option<String> {
    for (_, _, tok) in word_tokens(text) {
        if (7..=40).contains(&tok.len())
            && tok.bytes().all(|b| b.is_ascii_hexdigit())
            && tok.bytes().any(|b| b.is_ascii_digit())
            && tok.bytes().any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F'))
        {
            return Some(tok.to_string());
        }
    }
    None
}

/// Finds `#123`, `PR 123`, `PR#123`, `pull request(s)`, or `github`.
fn find_pr_or_github_ref(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    // `#\d+`
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                return Some(text[i..j].to_string());
            }
        }
        i += 1;
    }
    // `\bPR\s*#?\d+` (case-insensitive)
    for (start, end, tok) in word_tokens(text) {
        if tok.eq_ignore_ascii_case("pr") {
            let mut j = end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'#' {
                j += 1;
            }
            let num_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > num_start {
                return Some(text[start..j].to_string());
            }
        }
    }
    // `\bpull requests?\b` or `\bgithub\b`
    if let Some(hit) = find_ci_phrase(text, "pull requests")
        .or_else(|| find_ci_phrase(text, "pull request"))
        .or_else(|| find_ci_phrase(text, "github"))
    {
        return Some(hit);
    }
    None
}

fn find_ci_phrase(text: &str, phrase: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let target = phrase.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut offset = 0;
    while let Some(pos) = lower[offset..].find(&target) {
        let start = offset + pos;
        let end = start + target.len();
        let need_start = target.as_bytes().first().is_some_and(|b| is_word_byte(*b));
        let need_end = target.as_bytes().last().is_some_and(|b| is_word_byte(*b));
        if (!need_start || has_word_boundary_before(bytes, start))
            && (!need_end || has_word_boundary_after(bytes, end))
        {
            return Some(text[start..end].to_string());
        }
        offset = start + 1;
    }
    None
}

fn find_boilerplate(text: &str) -> Option<String> {
    // `[skip ...]`
    let lower = text.to_ascii_lowercase();
    if let Some(start) = lower.find("[skip ") {
        if let Some(rel_end) = lower[start..].find(']') {
            return Some(text[start..=start + rel_end].to_string());
        }
    }
    for phrase in [
        "built from",
        "co-authored-by",
        "signed-off-by",
        "commits",
        "commit",
        "changelog",
        "refs/",
        "origin/",
    ] {
        if let Some(hit) = find_ci_phrase(text, phrase) {
            return Some(hit);
        }
    }
    None
}

/// Conventional commit prefixes at the start of any line:
/// `^(feat|fix|ci|chore|docs|refactor|test|perf|build|style)(\([^)]*\))?!?:`
fn find_commit_prefix(text: &str) -> Option<String> {
    const KINDS: &[&str] = &[
        "feat", "fix", "ci", "chore", "docs", "refactor", "test", "perf", "build", "style",
    ];
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        for kind in KINDS {
            if let Some(rest) = lower.strip_prefix(kind) {
                let mut idx = kind.len();
                let mut after = rest;
                if let Some(paren_rest) = after.strip_prefix('(') {
                    if let Some(close) = paren_rest.find(')') {
                        idx += 1 + close + 1;
                        after = &paren_rest[close + 1..];
                    } else {
                        continue;
                    }
                }
                if let Some(bang_rest) = after.strip_prefix('!') {
                    idx += 1;
                    after = bang_rest;
                }
                if after.starts_with(':') {
                    idx += 1;
                    return Some(line[..idx].to_string());
                }
            }
        }
    }
    None
}

fn find_keyboard_term(text: &str) -> Option<String> {
    const PHRASES: &[&str] = &[
        "ctrl",
        "control key",
        "alt key",
        "alt+",
        "shift key",
        "shift+",
        "cmd",
        "command key",
        "option key",
        "escape key",
        "hit escape",
        "tap escape",
        "use escape",
        "esc",
        "backspace",
        "spacebar",
        "space bar",
        "enter key",
        "return key",
        "tab key",
        "space key",
        "delete key",
        "home key",
        "end key",
        "insert key",
        "press enter",
        "pressing enter",
        "press return",
        "pressing return",
        "press tab",
        "pressing tab",
        "press space",
        "pressing space",
        "press escape",
        "pressing escape",
        "up arrow",
        "down arrow",
        "left arrow",
        "right arrow",
        "arrow keys",
        "arrow key",
        "page up",
        "page down",
        "keyboards",
        "keyboard",
        "hotkeys",
        "hotkey",
        "keystrokes",
        "keystroke",
    ];
    for phrase in PHRASES {
        if let Some(hit) = find_ci_phrase(text, phrase) {
            return Some(hit);
        }
    }
    // Function keys F1..F12 (uppercase F only, matching `/\bF(?:[1-9]|1[0-2])\b/`).
    for (_, _, tok) in word_tokens(text) {
        if let Some(num) = tok.strip_prefix('F') {
            if let Ok(n) = num.parse::<u8>() {
                if (1..=12).contains(&n) && !num.starts_with('0') {
                    return Some(tok.to_string());
                }
            }
        }
    }
    // "press T", "pressing 4": `[Pp]ress(?:ing)? [A-Z0-9]\b`
    let bytes = text.as_bytes();
    for (start, end, tok) in word_tokens(text) {
        if matches!(tok, "press" | "Press" | "pressing" | "Pressing")
            && end + 2 <= bytes.len()
            && bytes[end] == b' '
            && (bytes[end + 1].is_ascii_uppercase() || bytes[end + 1].is_ascii_digit())
            && has_word_boundary_after(bytes, end + 2)
        {
            return Some(text[start..end + 2].to_string());
        }
    }
    None
}

fn find_british_spellings(text: &str) -> Vec<(String, &'static str)> {
    let mut hits = Vec::new();
    let mut seen_rule: Vec<&'static str> = Vec::new();
    for (_, _, tok) in word_tokens(text) {
        let lower = tok.to_ascii_lowercase();
        let american: Option<&'static str> = match lower.as_str() {
            "colour" | "colours" | "coloured" | "colouring" | "colourful" => Some("color"),
            "favourite" | "favourites" => Some("favorite"),
            "behaviour" | "behaviours" => Some("behavior"),
            "honour" | "honours" | "honoured" => Some("honor"),
            "neighbour" | "neighbours" | "neighbouring" | "neighbourhood" => Some("neighbor"),
            "harbour" | "harbours" => Some("harbor"),
            "labour" => Some("labor"),
            "centre" | "centres" | "centred" => Some("center"),
            "metre" | "metres" | "kilometre" | "kilometres" => Some("meter / kilometer"),
            "litre" | "litres" => Some("liter"),
            "theatre" | "theatres" => Some("theater"),
            "travelled" | "travelling" | "traveller" | "travellers" => Some("traveled / traveling"),
            "cancelled" | "cancelling" => Some("canceled / canceling"),
            "labelled" | "labelling" => Some("labeled / labeling"),
            "signalled" | "signalling" => Some("signaled / signaling"),
            "tyre" | "tyres" => Some("tire"),
            "kerb" | "kerbs" => Some("curb"),
            "lorry" | "lorries" => Some("truck"),
            "licence" | "licences" => Some("license"),
            "defence" => Some("defense"),
            "catalogue" | "catalogues" => Some("catalog"),
            "aluminium" => Some("aluminum"),
            w if is_british_ise(w) => Some("-ize spelling"),
            _ => None,
        };
        if let Some(suggestion) = american {
            if !seen_rule.contains(&suggestion) {
                seen_rule.push(suggestion);
                hits.push((tok.to_string(), suggestion));
            }
        }
    }
    hits
}

fn is_british_ise(word: &str) -> bool {
    const STEMS: &[&str] = &[
        "organ", "real", "recogn", "custom", "priorit", "apolog", "optim", "minim", "maxim",
        "summar",
    ];
    const SUFFIXES: &[&str] = &["ise", "ises", "ised", "ising", "isation"];
    STEMS.iter().any(|stem| {
        word.strip_prefix(stem)
            .is_some_and(|rest| SUFFIXES.contains(&rest))
    })
}

// ---------------------------------------------------------------------------
// Pure App Store Connect payload & response helpers (unit-tested)
// ---------------------------------------------------------------------------

pub(crate) fn find_localization_id(reply: &Value, locale: &str) -> Option<String> {
    reply["data"].as_array()?.iter().find_map(|item| {
        let loc = item["attributes"]["locale"].as_str()?;
        if loc.eq_ignore_ascii_case(locale) {
            item["id"].as_str().map(String::from)
        } else {
            None
        }
    })
}

pub(crate) fn build_localization_create_body(build_id: &str, locale: &str, note: &str) -> Value {
    json!({
        "data": {
            "type": "betaBuildLocalizations",
            "attributes": {
                "locale": locale,
                "whatsNew": note,
            },
            "relationships": {
                "build": {
                    "data": {
                        "type": "builds",
                        "id": build_id,
                    }
                }
            }
        }
    })
}

pub(crate) fn build_localization_patch_body(localization_id: &str, note: &str) -> Value {
    json!({
        "data": {
            "type": "betaBuildLocalizations",
            "id": localization_id,
            "attributes": {
                "whatsNew": note,
            }
        }
    })
}

pub(crate) fn beta_group_builds_body(build_id: &str) -> Value {
    json!({
        "data": [{
            "type": "builds",
            "id": build_id,
        }]
    })
}

pub(crate) fn beta_review_submission_body(build_id: &str) -> Value {
    json!({
        "data": {
            "type": "betaAppReviewSubmissions",
            "relationships": {
                "build": {
                    "data": {
                        "type": "builds",
                        "id": build_id,
                    }
                }
            }
        }
    })
}

/// Selects `(group_id, group_name)` pairs for internal groups that do not
/// receive builds automatically (`hasAccessToAllBuilds == false`).
pub(crate) fn select_manual_internal_groups(reply: &Value) -> Vec<(String, String)> {
    reply["data"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(|group| {
            let internal = group["attributes"]["isInternalGroup"]
                .as_bool()
                .unwrap_or(false);
            let auto_all = group["attributes"]["hasAccessToAllBuilds"]
                .as_bool()
                .unwrap_or(true);
            if !internal || auto_all {
                return None;
            }
            let id = group["id"].as_str()?.to_string();
            let name = group["attributes"]["name"].as_str()?.to_string();
            if id.is_empty() || name.is_empty() {
                None
            } else {
                Some((id, name))
            }
        })
        .collect()
}

/// Selects external `(group_id, group_name)` pairs from a `/v1/apps/{id}/betaGroups`
/// reply according to `selection`.
pub(crate) fn select_external_groups(
    reply: &Value,
    selection: &GroupSelection,
) -> Result<Vec<(String, String)>, String> {
    if matches!(selection, GroupSelection::InternalOnly) {
        return Ok(Vec::new());
    }
    let external: Vec<(String, String)> = reply["data"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(|group| {
            let internal = group["attributes"]["isInternalGroup"]
                .as_bool()
                .unwrap_or(false);
            if internal {
                return None;
            }
            let id = group["id"].as_str()?.to_string();
            let name = group["attributes"]["name"].as_str()?.to_string();
            if id.is_empty() || name.is_empty() {
                None
            } else {
                Some((id, name))
            }
        })
        .collect();

    match selection {
        GroupSelection::All => Ok(external),
        GroupSelection::InternalOnly => Ok(Vec::new()),
        GroupSelection::Named(wanted) => {
            let mut chosen = Vec::with_capacity(wanted.len());
            for name in wanted {
                let found = external
                    .iter()
                    .find(|(_, gname)| gname.eq_ignore_ascii_case(name))
                    .cloned();
                match found {
                    Some(pair) => {
                        if !chosen.iter().any(|(id, _)| id == &pair.0) {
                            chosen.push(pair);
                        }
                    }
                    None => {
                        return Err(format!(
                            "There is no external TestFlight group named {name:?} for this app \
                             (App Store Connect, the app, TestFlight, External Testing)."
                        ));
                    }
                }
            }
            Ok(chosen)
        }
    }
}

// ---------------------------------------------------------------------------
// High-level orchestration
// ---------------------------------------------------------------------------

/// Parameters for distributing an already-uploaded build in App Store Connect.
pub struct DistributionRequest<'a> {
    pub bundle_id: &'a str,
    pub short_version: Option<&'a str>,
    pub build_number: &'a str,
    pub whats_new: Option<&'a str>,
    pub locale: &'a str,
    pub selection: &'a GroupSelection,
    pub wait_timeout: Duration,
}

/// Waits for `build_number` to finish processing in App Store Connect, updates
/// its "What to Test" localization (when `whats_new` is `Some`), attaches any
/// manual internal groups plus the requested external beta groups, and submits
/// for Beta App Review if needed.
pub fn distribute_build(
    api: &Api,
    req: &DistributionRequest<'_>,
) -> Result<DistributionSummary, String> {
    let app_id = api.app_id(req.bundle_id)?;
    let build_id = api.wait_for_build(
        &app_id,
        req.short_version,
        req.build_number,
        req.wait_timeout,
    )?;

    let note_updated = if let Some(note) = req.whats_new {
        api.set_what_to_test(&build_id, note, req.locale)?;
        true
    } else {
        false
    };

    let groups_reply = api.list_beta_groups(&app_id)?;
    let manual_internal = select_manual_internal_groups(&groups_reply);
    let chosen_external = select_external_groups(&groups_reply, req.selection)?;

    let mut internal_groups = Vec::with_capacity(manual_internal.len());
    for (group_id, group_name) in &manual_internal {
        api.add_build_to_beta_group(group_id, &build_id)?;
        internal_groups.push(group_name.clone());
    }

    let mut external_groups = Vec::with_capacity(chosen_external.len());
    for (group_id, group_name) in &chosen_external {
        api.add_build_to_beta_group(group_id, &build_id)?;
        external_groups.push(group_name.clone());
    }

    let (review_submitted, review_already_submitted) = if external_groups.is_empty() {
        (false, false)
    } else if api.beta_review_submitted(&build_id)? {
        (false, true)
    } else {
        api.submit_beta_review(&build_id)?;
        (true, false)
    };

    Ok(DistributionSummary {
        build_id,
        note_updated,
        internal_groups,
        external_groups,
        review_submitted,
        review_already_submitted,
    })
}

/// Entry point for `hearken ios-distribute`.
pub fn run_distribute(options: &DistributeOptions) -> Result<(), String> {
    let selection = match &options.groups {
        Some(sel) => sel.clone(),
        None => match std::env::var(GROUPS_ENV) {
            Ok(v) if !v.trim().is_empty() => GroupSelection::parse(&v)?,
            _ => GroupSelection::All,
        },
    };
    let raw_note = resolve_whats_new(
        options.whats_new.as_deref(),
        options.whats_new_file.as_deref(),
    )?;
    let require_note =
        options.check_notes || selection.includes_external() || !options.allow_empty_internal;
    let note = checked_whats_new(raw_note.as_deref(), require_note)?;

    if options.check_notes {
        println!("What to Test note is ready.");
        return Ok(());
    }

    let bundle_id = match &options.bundle_id {
        Some(id) => id.clone(),
        None => {
            let project = crate::project::Project::load(std::path::Path::new("."), None)?;
            project
                .ios
                .bundle_id
                .clone()
                .unwrap_or_else(|| project.bundle_id.clone())
        }
    };

    let build_number = options
        .build
        .clone()
        .or_else(|| {
            std::env::var(crate::ios::BUILD_ENV)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
        .ok_or("ios-distribute needs a build number: pass --build=N or set IOS_BUILD_NUMBER.")?;

    let locale = options
        .locale
        .clone()
        .or_else(|| {
            std::env::var(LOCALE_ENV)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_LOCALE.to_string());

    let api = Api::from_env()?.ok_or(
        "ios-distribute needs an App Store Connect API key: set ASC_KEY_ID, ASC_ISSUER_ID and \
         ASC_KEY_P8 (or ASC_KEY_P8_BASE64 / ASC_KEY_PATH).",
    )?;

    if let Some(ipa) = &options.ipa {
        ios_signing::upload(ipa, Some(&api))?;
    }

    let summary = distribute_build(
        &api,
        &DistributionRequest {
            bundle_id: &bundle_id,
            short_version: options.version.as_deref(),
            build_number: &build_number,
            whats_new: note.as_deref(),
            locale: &locale,
            selection: &selection,
            wait_timeout: Duration::from_secs(30 * 60),
        },
    )?;
    println!("{}", summary.format_line(&build_number));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "Start a new career and, at the terminal, open First-day briefing. \u{2022} It should tell you: \"Choose Back or use a two-finger scrub to leave.\"";

    #[test]
    fn plain_tester_notes_pass() {
        assert_eq!(validate_what_to_test(GOOD), Vec::<String>::new());
        assert_eq!(
            validate_what_to_test("Drive to Seattle and merge onto I-5. Tap Home to end the day."),
            Vec::<String>::new()
        );
        assert_eq!(
            validate_what_to_test("Escape the dungeon through the hidden door."),
            Vec::<String>::new()
        );
    }

    #[test]
    fn empty_note_fails_with_guidance() {
        for note in ["", "   \n "] {
            let problems = validate_what_to_test(note);
            assert_eq!(problems.len(), 1);
            assert!(problems[0].contains("--whats-new"));
        }
    }

    #[test]
    fn commit_hashes_pr_numbers_and_boilerplate_fail() {
        for note in [
            "Fixed in 2c511597.",
            "See #556 for the docks.",
            "From PR 556: new docks.",
            "From PR#556: new docks.",
            "Merged pull request for the docks.",
            "Details on GitHub.",
            "Built from dev at 0123456789ab: Fix the dock",
            "New docks [skip ios]",
            "fix(ios): new docks",
            "feat!: new docks",
            "Every commit since 134.",
            "See the changelog.",
            "Check refs/heads/dev.",
            "Pulled from origin/main.",
        ] {
            assert!(
                !validate_what_to_test(note).is_empty(),
                "expected failure for: {note}"
            );
        }
    }

    #[test]
    fn keyboard_terms_fail() {
        for note in [
            "Press Enter at the terminal.",
            "Hit Escape to leave.",
            "Use the arrow keys.",
            "Press F1 for help.",
            "Ctrl+S saves.",
            "Press T for the time.",
            "Tap the space bar.",
            "Use the keyboard to steer.",
            "Press the Tab key.",
            "Pressing 4 opens the map.",
        ] {
            assert!(
                !validate_what_to_test(note).is_empty(),
                "expected keyboard failure for: {note}"
            );
        }
    }

    #[test]
    fn british_spellings_fail_with_american_suggestion() {
        for (note, expected) in [
            ("Pick a colour for the cab.", "color"),
            ("Your favourite dock.", "favorite"),
            ("Drive to the town centre.", "center"),
            ("Fuel is now per litre.", "liter"),
            ("Distance travelled shows.", "traveled"),
            ("Check your tyres.", "tire"),
            ("Customise the cab.", "-ize"),
            ("The truck's behaviour changed.", "behavior"),
            ("Check your licence.", "license"),
            ("Watch the kerb.", "curb"),
            ("A heavy lorry passed.", "truck"),
        ] {
            let problems = validate_what_to_test(note);
            assert_eq!(problems.len(), 1, "note: {note}, got: {problems:?}");
            assert!(
                problems[0].contains(expected),
                "expected {expected:?} in {:?}",
                problems[0]
            );
        }
    }

    #[test]
    fn overlong_note_fails() {
        let long = "Drive. ".repeat(MAX_WHAT_TO_TEST_LEN);
        let problems = validate_what_to_test(&long);
        assert!(problems.iter().any(|p| p.contains("at most 4000")));
    }

    #[test]
    fn checked_whats_new_enforces_rules_and_allows_empty_when_optional() {
        assert_eq!(checked_whats_new(None, false), Ok(None));
        assert!(checked_whats_new(None, true).is_err());
        assert!(checked_whats_new(Some("Press Enter."), false).is_err());
        assert_eq!(
            checked_whats_new(Some(&format!("  {GOOD}\n")), true),
            Ok(Some(GOOD.to_string()))
        );
    }

    #[test]
    fn group_selection_parses_all_internal_and_named() {
        assert_eq!(GroupSelection::parse("all"), Ok(GroupSelection::All));
        assert_eq!(GroupSelection::parse("ALL"), Ok(GroupSelection::All));
        assert_eq!(GroupSelection::parse(""), Ok(GroupSelection::All));
        assert_eq!(
            GroupSelection::parse("internal"),
            Ok(GroupSelection::InternalOnly)
        );
        assert_eq!(
            GroupSelection::parse("Friends, Beta Testers"),
            Ok(GroupSelection::Named(vec![
                "Friends".into(),
                "Beta Testers".into()
            ]))
        );
        assert!(GroupSelection::All.includes_external());
        assert!(!GroupSelection::InternalOnly.includes_external());
    }

    #[test]
    fn select_external_groups_filters_internal_and_matches_names() {
        let reply = json!({
            "data": [
                {"id": "g-int", "attributes": {"name": "App Store Connect Users", "isInternalGroup": true}},
                {"id": "g-1", "attributes": {"name": "Friends", "isInternalGroup": false}},
                {"id": "g-2", "attributes": {"name": "Public Beta", "isInternalGroup": false}},
            ]
        });
        assert_eq!(
            select_external_groups(&reply, &GroupSelection::All).unwrap(),
            vec![
                ("g-1".into(), "Friends".into()),
                ("g-2".into(), "Public Beta".into())
            ]
        );
        assert_eq!(
            select_external_groups(&reply, &GroupSelection::InternalOnly).unwrap(),
            Vec::<(String, String)>::new()
        );
        assert_eq!(
            select_external_groups(&reply, &GroupSelection::Named(vec!["friends".into()])).unwrap(),
            vec![("g-1".into(), "Friends".into())]
        );
        assert!(select_external_groups(
            &reply,
            &GroupSelection::Named(vec!["App Store Connect Users".into()])
        )
        .is_err());
        assert!(
            select_external_groups(&reply, &GroupSelection::Named(vec!["Missing".into()])).is_err()
        );
    }

    #[test]
    fn select_manual_internal_groups_picks_only_non_automatic_internal_groups() {
        let reply = json!({
            "data": [
                {"id": "g-auto", "attributes": {"name": "App Store Connect Users", "isInternalGroup": true, "hasAccessToAllBuilds": true}},
                {"id": "g-manual", "attributes": {"name": "QA Team", "isInternalGroup": true, "hasAccessToAllBuilds": false}},
                {"id": "g-ext", "attributes": {"name": "Friends", "isInternalGroup": false, "hasAccessToAllBuilds": false}},
            ]
        });
        assert_eq!(
            select_manual_internal_groups(&reply),
            vec![("g-manual".into(), "QA Team".into())]
        );
    }

    #[test]
    fn asc_payload_builders_match_api_schema() {
        let create = build_localization_create_body("b-42", "en-US", "Try the new harbor route.");
        assert_eq!(create["data"]["type"], "betaBuildLocalizations");
        assert_eq!(create["data"]["attributes"]["locale"], "en-US");
        assert_eq!(
            create["data"]["attributes"]["whatsNew"],
            "Try the new harbor route."
        );
        assert_eq!(
            create["data"]["relationships"]["build"]["data"]["id"],
            "b-42"
        );

        let patch = build_localization_patch_body("loc-9", "Updated notes.");
        assert_eq!(patch["data"]["type"], "betaBuildLocalizations");
        assert_eq!(patch["data"]["id"], "loc-9");
        assert_eq!(patch["data"]["attributes"]["whatsNew"], "Updated notes.");

        let locs = json!({
            "data": [
                {"id": "loc-fr", "attributes": {"locale": "fr-FR"}},
                {"id": "loc-en", "attributes": {"locale": "en-US"}},
            ]
        });
        assert_eq!(
            find_localization_id(&locs, "en-us"),
            Some("loc-en".to_string())
        );
        assert_eq!(find_localization_id(&locs, "de-DE"), None);

        let attach = beta_group_builds_body("b-42");
        assert_eq!(attach["data"][0]["type"], "builds");
        assert_eq!(attach["data"][0]["id"], "b-42");

        let review = beta_review_submission_body("b-42");
        assert_eq!(review["data"]["type"], "betaAppReviewSubmissions");
        assert_eq!(
            review["data"]["relationships"]["build"]["data"]["id"],
            "b-42"
        );
    }
}
