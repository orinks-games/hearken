//! Developer ID signing and notarization of a macOS release's app, when the
//! signing variables are set. Without them the app is signed ad hoc, and
//! Gatekeeper asks players to allow it by hand.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The codesigning identity, e.g. `Developer ID Application: Name (TEAMID)`.
const SIGN_IDENTITY_ENV: &str = "MACOS_SIGN_IDENTITY";
/// The keychain that holds the identity; the default search list if unset.
const SIGN_KEYCHAIN_ENV: &str = "MACOS_SIGN_KEYCHAIN";
/// An App Store Connect API key: its `.p8` file, key ID and issuer ID.
const NOTARY_ENV: [&str; 3] = [
    "MACOS_NOTARY_KEY_PATH",
    "MACOS_NOTARY_KEY_ID",
    "MACOS_NOTARY_ISSUER_ID",
];

const NOTARY_SUBMIT_ATTEMPTS: u32 = 3;
const NOTARY_RETRY_PAUSE: Duration = Duration::from_secs(30);

/// Options for `hearken sign-macos <app|zip>`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SignMacosOptions {
    pub target: PathBuf,
    pub output: Option<PathBuf>,
    pub no_notarize: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetKind {
    App,
    Zip,
}

struct TempDir(PathBuf);

impl TempDir {
    fn create(prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}"));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Could not create temp folder {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn env_trimmed(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_string()
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|e| format!("Could not run {:?}: {e}", cmd.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?} failed ({status})."))
    }
}

/// The notary variables, all set or all unset; half set is an error.
fn notary_values(get: impl Fn(&str) -> String) -> Result<Option<[String; 3]>, String> {
    let values = NOTARY_ENV.map(&get);
    if values.iter().all(String::is_empty) {
        return Ok(None);
    }
    let missing: Vec<&str> = NOTARY_ENV
        .iter()
        .zip(&values)
        .filter(|(_, v)| v.is_empty())
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "Notarization is half set up; missing {}.",
            missing.join(", ")
        ));
    }
    Ok(Some(values))
}

/// Checks the variables before the build, so a half set up release fails
/// before minutes of compiling rather than after.
pub fn check() -> Result<(), String> {
    if notary_values(env_trimmed)?.is_some() && env_trimmed(SIGN_IDENTITY_ENV).is_empty() {
        return Err(format!(
            "Notarization needs a Developer ID signature; set {SIGN_IDENTITY_ENV}."
        ));
    }
    Ok(())
}

fn classify_target(path: &Path) -> Result<TargetKind, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("app") => Ok(TargetKind::App),
        Some("zip") => Ok(TargetKind::Zip),
        _ => Err(format!(
            "sign-macos expects a .app bundle or .zip archive, got {}.",
            path.display()
        )),
    }
}

/// Every library in the staged folder, signed before the executable.
/// Does not follow symlinks so an archive cannot escape its unpack folder.
fn libraries(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            libraries(&path, found);
        } else if ft.is_file() && path.extension().is_some_and(|e| e == "dylib") {
            found.push(path);
        }
    }
}

/// Every `.app` bundle under `dir` (not following symlinks), ordered deepest-first
/// so nested helper bundles are signed before their enclosing `.app`.
fn find_app_bundles(dir: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<(PathBuf, std::fs::FileType)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_type().ok().map(|ft| (e.path(), ft)))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, ft) in entries {
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        find_app_bundles(&path, found);
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        {
            found.push(path);
        }
    }
}

/// Top-level `.app` bundles (those not nested inside another `.app`), for stapling.
fn top_level_app_bundles(bundles: &[PathBuf]) -> Vec<PathBuf> {
    bundles
        .iter()
        .filter(|candidate| {
            !bundles
                .iter()
                .any(|other| other != *candidate && candidate.starts_with(other))
        })
        .cloned()
        .collect()
}

fn codesign(identity: &str, keychain: &str, target: &Path) -> Command {
    let mut cmd = Command::new("codesign");
    // Hardened runtime and a secure timestamp: notarization requires both.
    cmd.args(["--force", "--options", "runtime", "--timestamp"]);
    if !keychain.is_empty() {
        cmd.args(["--keychain", keychain]);
    }
    cmd.args(["--sign", identity]).arg(target);
    cmd
}

/// Signs the staged app, and any library in the stage first, with the
/// Developer ID identity in `MACOS_SIGN_IDENTITY`. Returns whether it did.
/// Without one, the app is signed ad hoc, which any Mac requires of an
/// Apple Silicon program and which seals the app's files.
pub fn sign(stage: &Path, app: &Path) -> Result<bool, String> {
    let identity = env_trimmed(SIGN_IDENTITY_ENV);
    if identity.is_empty() {
        println!("Not signing with Developer ID: {SIGN_IDENTITY_ENV} is not set.");
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(app))?;
        verify(app)?;
        return Ok(false);
    }
    let keychain = env_trimmed(SIGN_KEYCHAIN_ENV);
    sign_with_identity(&identity, &keychain, stage, app)?;
    println!("Signed as {identity}.");
    Ok(true)
}

fn sign_with_identity(
    identity: &str,
    keychain: &str,
    lib_root: &Path,
    app: &Path,
) -> Result<(), String> {
    let mut libs = Vec::new();
    libraries(lib_root, &mut libs);
    libs.sort();
    for lib in &libs {
        run(&mut codesign(identity, keychain, lib))?;
    }
    let mut nested = Vec::new();
    find_app_bundles(app, &mut nested);
    for helper in &nested {
        run(&mut codesign(identity, keychain, helper))?;
    }
    // Signing the app signs its program and seals everything else in it.
    run(&mut codesign(identity, keychain, app))?;
    verify(app)
}

fn verify(app: &Path) -> Result<(), String> {
    run(Command::new("codesign")
        .args(["--verify", "--deep", "--strict", "--verbose=2"])
        .arg(app))
}

/// Staples Apple's notarization ticket into the app, and checks that
/// Gatekeeper now accepts it.
pub fn staple(app: &Path) -> Result<(), String> {
    run(Command::new("xcrun").args(["stapler", "staple"]).arg(app))?;
    run(Command::new("xcrun").args(["stapler", "validate"]).arg(app))?;
    run(Command::new("spctl")
        .args(["--assess", "--type", "execute", "--verbose=4"])
        .arg(app))
}

#[derive(Debug, PartialEq, Eq)]
struct NotaryAttempt {
    exit_code: Option<i32>,
    status: String,
    id: String,
    stderr: String,
}

fn parse_notary_attempt(exit_code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> NotaryAttempt {
    let submission: serde_json::Value =
        serde_json::from_slice(stdout).unwrap_or(serde_json::Value::Null);
    let field = |k: &str| submission[k].as_str().unwrap_or_default().to_string();
    NotaryAttempt {
        exit_code,
        status: field("status"),
        id: field("id"),
        stderr: String::from_utf8_lossy(stderr).trim().to_string(),
    }
}

/// Retries a submission when Apple returned no verdict (upload or connection
/// failure); any explicit verdict, `Invalid` included, is final.
fn submit_with_retry<F, S>(
    attempts: u32,
    pause: Duration,
    mut submit: F,
    mut sleep_fn: S,
) -> Result<NotaryAttempt, String>
where
    F: FnMut(u32) -> Result<NotaryAttempt, String>,
    S: FnMut(Duration),
{
    let max_attempts = attempts.max(1);
    let mut attempt = 1;
    loop {
        let result = submit(attempt)?;
        if !result.status.is_empty() || attempt >= max_attempts {
            return Ok(result);
        }
        eprintln!(
            "notarytool submit gave no verdict (exit {}): {}. Trying again in {} seconds \
             (attempt {attempt} of {max_attempts}).",
            result.exit_code.unwrap_or(-1),
            result.stderr,
            pause.as_secs()
        );
        sleep_fn(pause);
        attempt += 1;
    }
}

/// Sends the archive to Apple's notary service and waits for its verdict.
/// Retries transient submissions that return no verdict.
/// Returns whether it was sent: not when no App Store Connect key is set.
pub fn notarize(archive: &Path) -> Result<bool, String> {
    let Some([key_path, key_id, issuer]) = notary_values(env_trimmed)? else {
        println!("Not notarizing: no App Store Connect key is set.");
        return Ok(false);
    };
    let auth = [
        "--key",
        key_path.as_str(),
        "--key-id",
        key_id.as_str(),
        "--issuer",
        issuer.as_str(),
    ];
    println!("Notarizing {}...", archive.display());
    let final_attempt = submit_with_retry(
        NOTARY_SUBMIT_ATTEMPTS,
        NOTARY_RETRY_PAUSE,
        |_| {
            let output = Command::new("xcrun")
                .args(["notarytool", "submit"])
                .arg(archive)
                .args(auth)
                .args(["--wait", "--timeout", "45m", "--output-format", "json"])
                .output()
                .map_err(|e| format!("Could not run xcrun notarytool: {e}"))?;
            Ok(parse_notary_attempt(
                output.status.code(),
                &output.stdout,
                &output.stderr,
            ))
        },
        std::thread::sleep,
    )?;
    if final_attempt.status != "Accepted" {
        if !final_attempt.id.is_empty() {
            // Apple's log says which file it rejected, and why.
            let _ = Command::new("xcrun")
                .args(["notarytool", "log", &final_attempt.id])
                .args(auth)
                .status();
        }
        return Err(format!(
            "Apple's notary service returned {} (exit {}): {}",
            if final_attempt.status.is_empty() {
                "no verdict"
            } else {
                &final_attempt.status
            },
            final_attempt.exit_code.unwrap_or(-1),
            final_attempt.stderr
        ));
    }
    println!("Notarization accepted: {}", final_attempt.id);
    Ok(true)
}

/// Post-hoc Developer ID signing, notarization, and stapling for an existing
/// `.app` bundle or `.zip` archive (`hearken sign-macos <app|zip>`).
pub fn run_sign_macos(options: &SignMacosOptions) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("hearken sign-macos runs on a Mac.".into());
    }
    let kind = classify_target(&options.target)?;
    if !options.target.exists() {
        return Err(format!("{} does not exist.", options.target.display()));
    }
    if kind == TargetKind::App && !options.target.is_dir() {
        return Err(format!(
            "{} is not a .app folder.",
            options.target.display()
        ));
    }
    if kind == TargetKind::Zip && !options.target.is_file() {
        return Err(format!("{} is not a .zip file.", options.target.display()));
    }
    let identity = env_trimmed(SIGN_IDENTITY_ENV);
    if identity.is_empty() {
        return Err(format!(
            "hearken sign-macos needs a Developer ID identity; set {SIGN_IDENTITY_ENV}."
        ));
    }
    if !options.no_notarize {
        check()?;
    }
    let keychain = env_trimmed(SIGN_KEYCHAIN_ENV);
    let should_notarize = !options.no_notarize && notary_values(env_trimmed)?.is_some();

    match kind {
        TargetKind::App => {
            sign_with_identity(&identity, &keychain, &options.target, &options.target)?;
            println!("Signed {} as {identity}.", options.target.display());
            if should_notarize {
                let scratch = TempDir::create("hearken-notarize")?;
                let stem = options
                    .target
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                let upload = scratch.path().join(format!("{stem}-notarize.zip"));
                run(Command::new("ditto")
                    .args(["-c", "-k", "--keepParent"])
                    .arg(&options.target)
                    .arg(&upload))?;
                if notarize(&upload)? {
                    staple(&options.target)?;
                }
            }
            if let Some(out) = &options.output {
                if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        format!("Could not create folder {}: {e}", parent.display())
                    })?;
                }
                run(Command::new("ditto")
                    .args(["-c", "-k", "--keepParent"])
                    .arg(&options.target)
                    .arg(out))?;
                println!("Wrote {}.", out.display());
            }
            Ok(())
        }
        TargetKind::Zip => {
            let scratch = TempDir::create("hearken-sign-zip")?;
            let unpacked = scratch.path().join("unpacked");
            std::fs::create_dir_all(&unpacked)
                .map_err(|e| format!("Could not create unpack folder: {e}"))?;
            run(Command::new("ditto")
                .args(["-x", "-k"])
                .arg(&options.target)
                .arg(&unpacked))?;
            let mut apps = Vec::new();
            find_app_bundles(&unpacked, &mut apps);
            if apps.is_empty() {
                return Err(format!(
                    "No .app bundle found inside {}.",
                    options.target.display()
                ));
            }
            let mut libs = Vec::new();
            libraries(&unpacked, &mut libs);
            libs.sort();
            for lib in &libs {
                run(&mut codesign(&identity, &keychain, lib))?;
            }
            for app in &apps {
                run(&mut codesign(&identity, &keychain, app))?;
                verify(app)?;
                println!("Signed {} as {identity}.", app.display());
            }
            if should_notarize {
                let notary_zip = scratch.path().join("notarize.zip");
                run(Command::new("ditto")
                    .args(["-c", "-k"])
                    .arg(&unpacked)
                    .arg(&notary_zip))?;
                if notarize(&notary_zip)? {
                    for app in top_level_app_bundles(&apps) {
                        staple(&app)?;
                    }
                }
            }
            let dest = options.output.as_deref().unwrap_or(&options.target);
            let dest_parent = dest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            std::fs::create_dir_all(dest_parent)
                .map_err(|e| format!("Could not create folder {}: {e}", dest_parent.display()))?;
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let file_name = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("signed.zip");
            let staged_zip =
                dest_parent.join(format!(".{file_name}.{}-{nanos}.tmp", std::process::id()));
            if let Err(err) = run(Command::new("ditto")
                .args(["-c", "-k"])
                .arg(&unpacked)
                .arg(&staged_zip))
            {
                let _ = std::fs::remove_file(&staged_zip);
                return Err(err);
            }
            if let Err(e) = std::fs::rename(&staged_zip, dest) {
                let _ = std::fs::remove_file(&staged_zip);
                return Err(format!("Could not write {}: {e}", dest.display()));
            }
            println!("Wrote {}.", dest.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notary_variables_are_all_or_none() {
        assert_eq!(notary_values(|_| String::new()), Ok(None));
        let all = notary_values(|n| format!("{n}-value")).unwrap().unwrap();
        assert_eq!(all[1], "MACOS_NOTARY_KEY_ID-value");
        let half = notary_values(|n| {
            if n == "MACOS_NOTARY_KEY_ID" {
                String::new()
            } else {
                "x".into()
            }
        });
        assert_eq!(
            half,
            Err("Notarization is half set up; missing MACOS_NOTARY_KEY_ID.".into())
        );
    }

    #[test]
    fn classify_target_accepts_app_and_zip_only() {
        assert_eq!(classify_target(Path::new("Game.app")), Ok(TargetKind::App));
        assert_eq!(
            classify_target(Path::new("dist/game-macos.ZIP")),
            Ok(TargetKind::Zip)
        );
        assert!(classify_target(Path::new("dist/game.tar.gz")).is_err());
        assert!(classify_target(Path::new("dist/game")).is_err());
    }

    #[test]
    fn find_app_bundles_orders_nested_helpers_before_enclosing_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("pkg").join("Game.app");
        let inner_helper = outer.join("Contents/Helpers/Helper.app");
        std::fs::create_dir_all(&inner_helper).unwrap();
        let sibling = dir.path().join("Extra.app");
        std::fs::create_dir_all(&sibling).unwrap();

        let mut found = Vec::new();
        find_app_bundles(dir.path(), &mut found);
        assert_eq!(found, vec![sibling.clone(), inner_helper, outer.clone()]);
        assert_eq!(top_level_app_bundles(&found), vec![sibling, outer]);
    }

    #[test]
    fn notary_retry_stops_immediately_on_explicit_verdict() {
        let mut calls = 0;
        let mut sleeps = 0;
        let result = submit_with_retry(
            3,
            Duration::from_secs(30),
            |attempt| {
                calls = attempt;
                Ok(parse_notary_attempt(
                    Some(0),
                    br#"{"status":"Invalid","id":"sub-123"}"#,
                    b"",
                ))
            },
            |_| sleeps += 1,
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(sleeps, 0);
        assert_eq!(result.status, "Invalid");
        assert_eq!(result.id, "sub-123");
    }

    #[test]
    fn notary_retry_recovers_from_transient_missing_verdict() {
        let mut calls = 0;
        let mut sleeps = Vec::new();
        let result = submit_with_retry(
            3,
            Duration::from_secs(30),
            |attempt| {
                calls = attempt;
                if attempt < 3 {
                    Ok(parse_notary_attempt(Some(1), b"", b"connection reset"))
                } else {
                    Ok(parse_notary_attempt(
                        Some(0),
                        br#"{"status":"Accepted","id":"sub-ok"}"#,
                        b"",
                    ))
                }
            },
            |d| sleeps.push(d),
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            sleeps,
            vec![Duration::from_secs(30), Duration::from_secs(30)]
        );
        assert_eq!(result.status, "Accepted");
        assert_eq!(result.id, "sub-ok");
    }

    #[test]
    fn notary_retry_returns_last_failure_when_exhausted() {
        let mut calls = 0;
        let result = submit_with_retry(
            3,
            Duration::from_secs(1),
            |attempt| {
                calls = attempt;
                Ok(parse_notary_attempt(Some(69), b"", b"network down"))
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert!(result.status.is_empty());
        assert_eq!(result.exit_code, Some(69));
        assert_eq!(result.stderr, "network down");
    }
}
