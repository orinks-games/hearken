//! A game's own step before every build: `prepare` in
//! `[package.metadata.hearken]`.
//!
//! ```toml
//! [package.metadata.hearken]
//! prepare = "tools/prepare.py"            # or ["tools/prepare.py", "--quiet"]
//! ```
//!
//! `hearken play` and `hearken release` run it from the workspace root
//! before they build, with the command as its last argument (`play` or
//! `release`) and the platform being built in `HEARKEN_TARGET` (`windows`,
//! `macos`, `linux` or `ios`). A `.py` script runs with the Python found on
//! this computer (`python3`, `python` or `py -3`); anything else runs as it
//! is. What it prints is shown, except lines that start with
//! `hearken:env=`: `hearken:env=NAME=VALUE` sets NAME for the build. If it
//! fails, nothing is built, and its own last words say why.
//!
//! Hearken knows nothing about what the step does: a game uses it for what
//! its own build needs first, such as fetching private files.

use std::path::Path;
use std::process::{Command, Stdio};

/// The `hearken:env=` prefix of a line that sets a build variable.
const ENV_PREFIX: &str = "hearken:env=";

/// Runs the game's prepare step, if it has one, and sets the variables it
/// asks for in this process, so every build after it sees them.
pub fn run(dir: &Path, prepare: &[String], command: &str, target: &str) -> Result<(), String> {
    let Some((script, args)) = prepare.split_first() else {
        return Ok(());
    };
    let mut cmd = launcher(dir, script)?;
    cmd.args(args)
        .arg(command)
        .env("HEARKEN_TARGET", target)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    let out = cmd
        .output()
        .map_err(|e| format!("Could not run {script}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (env, shown) = read_output(&text);
    for line in shown {
        println!("{line}");
    }
    if !out.status.success() {
        return Err(format!("{script} stopped the build."));
    }
    for (name, value) in env {
        // Single-threaded here: nothing else reads the environment yet.
        std::env::set_var(name, value);
    }
    Ok(())
}

/// The variables a prepare step set and the lines it printed for people.
fn read_output(text: &str) -> (Vec<(String, String)>, Vec<&str>) {
    let mut env = Vec::new();
    let mut shown = Vec::new();
    for line in text.lines() {
        match line.strip_prefix(ENV_PREFIX) {
            Some(pair) => {
                if let Some((name, value)) = pair.split_once('=') {
                    if !name.is_empty() {
                        env.push((name.to_string(), value.to_string()));
                    }
                }
            }
            None => shown.push(line),
        }
    }
    (env, shown)
}

/// The command that runs `script`: Python for a `.py` file, else the file.
fn launcher(dir: &Path, script: &str) -> Result<Command, String> {
    let path = dir.join(script);
    if !path.is_file() {
        return Err(format!(
            "prepare names {script}, which is not in {}.",
            dir.display()
        ));
    }
    if path.extension().is_some_and(|e| e == "py") {
        let (program, first) = python().ok_or_else(|| {
            format!(
                "{script} needs Python 3. Install it from python.org (on Windows: \
                 winget install Python.Python.3.12), then open a new terminal."
            )
        })?;
        let mut cmd = Command::new(program);
        cmd.args(first).arg(&path);
        return Ok(cmd);
    }
    Ok(Command::new(path))
}

/// The Python 3 on this computer, with any argument it needs first.
pub fn python() -> Option<(&'static str, &'static [&'static str])> {
    const CANDIDATES: &[(&str, &[&str])] = &[("python3", &[]), ("python", &[]), ("py", &["-3"])];
    CANDIDATES.iter().copied().find(|(program, first)| {
        Command::new(program)
            .args(*first)
            .arg("--version")
            .output()
            .is_ok_and(|o| {
                o.status.success()
                    && String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .starts_with("Python 3")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_lines_are_taken_and_the_rest_shown() {
        let (env, shown) = read_output(
            "Fetched the extra files.\nhearken:env=GAME_MODE=full\nhearken:env=EMPTY=\n\
             hearken:env==bad\nhearken:env=nothing\nDone.\n",
        );
        assert_eq!(
            env,
            vec![
                ("GAME_MODE".to_string(), "full".to_string()),
                ("EMPTY".to_string(), String::new()),
            ]
        );
        assert_eq!(shown, vec!["Fetched the extra files.", "Done."]);
    }

    #[test]
    fn no_step_does_nothing() {
        assert_eq!(run(Path::new("."), &[], "play", "linux"), Ok(()));
    }

    #[test]
    fn a_missing_script_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let err = run(dir.path(), &["nope.py".into()], "play", "linux").unwrap_err();
        assert!(err.contains("nope.py"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_script_sets_variables_and_can_stop_the_build() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("prep.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\necho \"hearken:env=HEARKEN_PREPARE_TEST=$1-$HEARKEN_TARGET\"\n\
             [ \"$1\" = play ]\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        run(dir.path(), &["prep.sh".into()], "play", "linux").unwrap();
        assert_eq!(
            std::env::var("HEARKEN_PREPARE_TEST").as_deref(),
            Ok("play-linux")
        );
        let err = run(dir.path(), &["prep.sh".into()], "release", "linux").unwrap_err();
        assert!(err.contains("stopped"), "{err}");
    }
}
