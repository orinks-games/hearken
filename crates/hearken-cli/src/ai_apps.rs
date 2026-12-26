//! `hearken mcp --add [folder]`: adds `hearken mcp` to the AI apps on this
//! computer, through each app's own command where it has one. Claude Desktop
//! has the extension in `extension/` instead.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const NAME: &str = "hearken";

pub fn add(folder: Option<&str>) -> Result<(), String> {
    let home = dirs::home_dir().ok_or("There is no home folder.")?;
    let config = dirs::config_dir().ok_or("There is no config folder.")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut server = vec![shown(&exe), "mcp".to_string()];
    if let Some(folder) = folder {
        // The app starts it from a folder of its own.
        let path = std::path::absolute(folder).map_err(|e| e.to_string())?;
        server.push(shown(&path));
    }
    let mut found = false;
    let mut failed = false;
    for (app, result) in add_all(&home, &config, &server) {
        found = true;
        match result {
            Ok(()) => println!("{app}: added."),
            Err(e) => {
                failed = true;
                println!("{app}: not added. {e}");
            }
        }
    }
    if !found {
        return Err("No AI app that can use Hearken was found.".into());
    }
    println!("Restart an app that is open to use it.");
    if failed {
        return Err("Some apps were not changed.".into());
    }
    Ok(())
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

type Added = (&'static str, Result<(), String>);

fn add_all(home: &Path, config: &Path, server: &[String]) -> Vec<Added> {
    let mut added: Vec<Added> = Vec::new();
    if let Some(claude) = program("claude") {
        // It refuses a name it already has.
        let _ = run(&claude, &["mcp", "remove", "--scope", "user", NAME], &[]);
        let result = run(
            &claude,
            &["mcp", "add", "--scope", "user", NAME, "--"],
            server,
        );
        added.push(("Claude Code", result));
    }
    // One settings file for the Codex apps and ChatGPT's desktop app.
    let codex = home.join(".codex");
    if let Some(program) = program("codex") {
        let result = run(&program, &["mcp", "add", NAME, "--"], server);
        added.push(("ChatGPT desktop app and Codex", result));
    } else if codex.is_dir() {
        let result = add_toml(&codex.join("config.toml"), server);
        added.push(("ChatGPT desktop app and Codex", result));
    }
    if let Some(gemini) = program("gemini") {
        let result = run(&gemini, &["mcp", "add", "--scope", "user", NAME], server);
        added.push(("Gemini CLI", result));
    }
    if let Some(copilot) = program("copilot") {
        let result = run(&copilot, &["mcp", "add", NAME, "--"], server);
        added.push(("GitHub Copilot CLI", result));
    }
    // Not `code --add-mcp`: its `.cmd` file on Windows takes the quotes out
    // of the JSON.
    let code = config.join("Code").join("User");
    if code.is_dir() {
        let result = add_json(&code.join("mcp.json"), "servers", server);
        added.push(("Visual Studio Code", result));
    }
    let cursor = home.join(".cursor");
    if cursor.is_dir() {
        let result = add_json(&cursor.join("mcp.json"), "mcpServers", server);
        added.push(("Cursor", result));
    }
    added
}

/// The program on the PATH. On Windows many are `.cmd` files, which
/// `Command` finds only by their full name.
fn program(name: &str) -> Option<PathBuf> {
    let ends: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| ends.iter().map(move |end| dir.join(format!("{name}{end}"))))
        .find(|path| path.is_file())
}

fn run(program: &Path, words: &[&str], more: &[String]) -> Result<(), String> {
    let out = Command::new(program)
        .args(words)
        .args(more)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said.lines().next().unwrap_or("It gave no reason.").into())
}

/// Adds the server to a file that lists them under `key`, keeping the rest.
fn add_json(file: &Path, key: &str, server: &[String]) -> Result<(), String> {
    let mut all: Value = match std::fs::read_to_string(file) {
        Ok(text) if text.trim().is_empty() => json!({}),
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("{} could not be read: {e}", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.to_string()),
    };
    let servers = all
        .as_object_mut()
        .map(|all| all.entry(key).or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{} is not laid out as expected.", file.display()))?;
    servers.insert(
        NAME.into(),
        json!({ "command": server[0], "args": server[1..] }),
    );
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())? + "\n";
    // Whole or not at all: the file holds the person's other servers.
    let new = file.with_extension("json.hearken-new");
    std::fs::write(&new, text)
        .and_then(|()| std::fs::rename(&new, file))
        .map_err(|e| e.to_string())
}

/// Adds the server to the end of Codex's settings, unless it is there.
fn add_toml(file: &Path, server: &[String]) -> Result<(), String> {
    let table = format!("[mcp_servers.{NAME}]");
    let old = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    if old.lines().any(|line| line.trim() == table) {
        return Err(format!(
            "{} already has it. Remove {table} there to add it again.",
            file.display()
        ));
    }
    // A JSON string is a TOML one too.
    let text = format!(
        "\n{table}\ncommand = {}\nargs = {}\n",
        json!(server[0]),
        json!(server[1..])
    );
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Vec<String> {
        vec![r"C:\a b\hearken.exe".into(), "mcp".into()]
    }

    #[test]
    fn cursor_keeps_its_other_servers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp.json");
        std::fs::write(&file, r#"{"mcpServers":{"x":{"command":"y"}},"z":1}"#).unwrap();
        add_json(&file, "mcpServers", &server()).unwrap();
        add_json(&file, "mcpServers", &server()).unwrap();
        let all: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(all["z"], 1);
        assert_eq!(all["mcpServers"]["x"]["command"], "y");
        assert_eq!(
            all["mcpServers"]["hearken"],
            json!({ "command": r"C:\a b\hearken.exe", "args": ["mcp"] })
        );
    }

    /// Drives the apps installed here. To leave their real settings alone,
    /// first point `USERPROFILE`, `HOME`, `APPDATA`, `CLAUDE_CONFIG_DIR` and
    /// `CODEX_HOME` at the folder named in `HEARKEN_TEST_HOME`.
    #[test]
    #[ignore = "runs the AI apps on this computer"]
    fn the_apps_here_take_it() {
        let home = PathBuf::from(std::env::var("HEARKEN_TEST_HOME").unwrap());
        for var in ["USERPROFILE", "APPDATA", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            let set = std::env::var(var).unwrap();
            assert!(Path::new(&set).starts_with(&home), "{var} is the real one");
        }
        for _ in 0..2 {
            for (app, result) in add_all(&home, &home.join("config"), &server()) {
                println!("{app}: {result:?}");
                assert!(result.is_ok(), "{app}");
            }
        }
    }

    #[test]
    fn a_file_that_does_not_read_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp.json");
        for bad in ["{ // a comment\n}", "[]", r#"{"mcpServers":[]}"#] {
            std::fs::write(&file, bad).unwrap();
            assert!(add_json(&file, "mcpServers", &server()).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), bad);
        }
    }

    #[test]
    fn codex_settings_gain_one_table() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "model = \"m\"").unwrap();
        add_toml(&file, &server()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            "model = \"m\"\n[mcp_servers.hearken]\ncommand = \"C:\\\\a b\\\\hearken.exe\"\nargs = [\"mcp\"]\n"
        );
        assert!(add_toml(&file, &server()).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}
