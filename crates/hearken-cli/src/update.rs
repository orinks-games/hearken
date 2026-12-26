//! `hearken update`: move a game to the latest Hearken.
//!
//! A game gets Hearken from its git repository, pinned in `Cargo.lock`, and
//! often by `rev = "…"` in a `Cargo.toml` as well. This moves every such pin
//! to the newest commit of Hearken's main branch and updates `Cargo.lock`,
//! so the game builds against it. `hearken play` only notes when a game is
//! behind; it never moves the pin itself, because a newer engine can need
//! changes in the game.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Hearken's repository, as games name it in their `git = "…"`.
pub const REPO: &str = env!("CARGO_PKG_REPOSITORY");

/// The newest commit of Hearken's main branch, or `None` when it cannot be
/// reached within `wait`.
pub fn latest(wait: Duration) -> Option<String> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let out = Command::new("git")
            .args(["ls-remote", REPO, "refs/heads/main"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let sha = out.ok().filter(|o| o.status.success()).and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .next()
                .filter(|s| is_sha(s))
                .map(String::from)
        });
        let _ = send.send(sha);
    });
    receive.recv_timeout(wait).ok().flatten()
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Whether `url` names Hearken's repository, in any spelling.
fn is_hearken(url: &str) -> bool {
    let norm = |u: &str| {
        u.trim()
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .to_lowercase()
    };
    norm(url) == norm(REPO)
}

/// The Hearken commit `Cargo.lock` pins: the `#sha` of a
/// `git+<Hearken>…` source.
pub fn locked(lock: &str) -> Option<String> {
    lock.lines().find_map(|line| {
        let source = line
            .trim()
            .strip_prefix("source = \"git+")?
            .strip_suffix('"')?;
        let (url, sha) = source.rsplit_once('#')?;
        let url = url.split('?').next().unwrap_or(url);
        (is_hearken(url) && is_sha(sha)).then(|| sha.to_string())
    })
}

/// `text` with every `rev = "…"` on a line that takes Hearken by git set
/// to `rev`, and how many it changed.
fn repin(text: &str, rev: &str) -> (String, usize) {
    let mut changed = 0;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let takes_hearken = line
            .split("git = \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .is_some_and(is_hearken);
        match (takes_hearken, line.find("rev = \"")) {
            (true, Some(at)) => {
                let start = at + "rev = \"".len();
                let end = start + line[start..].find('"').unwrap_or(0);
                if &line[start..end] != rev {
                    changed += 1;
                }
                out.push_str(&line[..start]);
                out.push_str(rev);
                out.push_str(&line[end..]);
            }
            _ => out.push_str(line),
        }
    }
    (out, changed)
}

/// The workspace's manifests: its root and each member's.
fn manifests(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("Could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("{} is not a Cargo workspace.", dir.display()));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Could not read cargo metadata: {e}"))?;
    let root = PathBuf::from(meta["workspace_root"].as_str().unwrap_or("."));
    let mut files = vec![root.join("Cargo.toml")];
    for pkg in meta["packages"].as_array().into_iter().flatten() {
        if let Some(path) = pkg["manifest_path"].as_str() {
            let path = PathBuf::from(path);
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    Ok(files)
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// `hearken update`, for the game whose workspace is `dir`.
pub fn run(dir: &Path) -> Result<(), String> {
    let lock_path = dir.join("Cargo.lock");
    let before = std::fs::read_to_string(&lock_path)
        .ok()
        .and_then(|lock| locked(&lock));
    let latest = latest(Duration::from_secs(30))
        .ok_or_else(|| format!("Could not reach {REPO} to find the latest Hearken."))?;
    let mut repinned = 0;
    for file in manifests(dir)? {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let (new, changed) = repin(&text, &latest);
        if changed > 0 {
            std::fs::write(&file, new).map_err(|e| format!("{}: {e}", file.display()))?;
            repinned += changed;
        }
    }
    if before.is_none() && repinned == 0 {
        return Err("This game does not take Hearken from its git repository.".into());
    }
    if before.as_deref() == Some(latest.as_str()) && repinned == 0 {
        println!("Hearken is already the latest ({}).", short(&latest));
        return Ok(());
    }
    // Re-resolves Hearken's git source, at its new rev or its branch's
    // newest commit, and nothing else.
    let updated = Command::new("cargo")
        .args(["update", "-p", "hearken"])
        .current_dir(dir)
        .status()
        .is_ok_and(|s| s.success());
    if !updated {
        return Err("cargo could not update Cargo.lock to the new Hearken.".into());
    }
    let now = std::fs::read_to_string(&lock_path)
        .ok()
        .and_then(|lock| locked(&lock))
        .unwrap_or_else(|| latest.clone());
    match before {
        Some(old) => println!(
            "Hearken moved from {} to {}. Build and play, then commit Cargo.toml and Cargo.lock.",
            short(&old),
            short(&now)
        ),
        None => println!(
            "Hearken is now {}. Build and play, then commit Cargo.toml and Cargo.lock.",
            short(&now)
        ),
    }
    Ok(())
}

/// One line when the game at `dir` uses an older Hearken than the latest;
/// nothing when it is current, takes Hearken some other way, or Hearken's
/// repository cannot be reached quickly.
pub fn note(dir: &Path) {
    let Some(pinned) = std::fs::read_to_string(dir.join("Cargo.lock"))
        .ok()
        .and_then(|lock| locked(&lock))
    else {
        return;
    };
    if let Some(latest) = latest(Duration::from_secs(4)) {
        if latest != pinned {
            println!(
                "This game uses an older Hearken ({}). hearken update moves it to the latest.",
                short(&pinned)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "a686033092c2884c42c7dda4986938440209c259";
    const NEW: &str = "81cef060b2068065d659799fac6a484d87e3a571";

    #[test]
    fn finds_the_locked_commit() {
        let lock = format!(
            "[[package]]\nname = \"serde\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
             [[package]]\nname = \"hearken\"\nsource = \"git+{REPO}?rev={OLD}#{OLD}\"\n"
        );
        assert_eq!(locked(&lock).as_deref(), Some(OLD));
        let branch = format!("source = \"git+{REPO}.git?branch=main#{NEW}\"\n");
        assert_eq!(locked(&branch).as_deref(), Some(NEW));
        assert_eq!(
            locked("source = \"git+https://github.com/someone/else#0000000000000000000000000000000000000000\""),
            None
        );
    }

    #[test]
    fn repins_only_hearken_revs() {
        let text = format!(
            "[workspace.dependencies]\n\
             hearken = {{ git = \"{REPO}\", rev = \"{OLD}\", features = [\"online\"] }}\n\
             hearken-replay = {{ git = \"{REPO}.git\", rev = \"{OLD}\" }}\n\
             other = {{ git = \"https://github.com/someone/other\", rev = \"{OLD}\" }}\n\
             serde = \"1\"\n"
        );
        let (new, changed) = repin(&text, NEW);
        assert_eq!(changed, 2);
        assert_eq!(new.matches(NEW).count(), 2);
        assert!(new.contains(&format!("other\", rev = \"{OLD}\"")));
        assert!(new.contains("features = [\"online\"]"));
        let (same, none) = repin(&new, NEW);
        assert_eq!((same, none), (new, 0));
    }

    #[test]
    fn a_branch_dependency_has_nothing_to_repin() {
        let text = format!("hearken = {{ git = \"{REPO}\", branch = \"main\" }}\n");
        assert_eq!(repin(&text, NEW), (text.clone(), 0));
    }
}
