//! `hearken mcp [folder]`: an MCP server for making games. An AI app starts
//! it, and through it makes a game, edits its files, tests it, plays it,
//! and packs a release.
//!
//! Games are the folders inside one games folder (`Hearken Games` in the
//! home folder unless named), and the file tools reach nothing outside it.
//! That is a guard against mistakes, not a sandbox: building a game runs
//! its code, so whoever drives this server can run programs as this user.
//!
//! Transport: newline-delimited JSON-RPC 2.0 over stdio. Every call runs on
//! a thread of its own. Builds run as separate `hearken` and `cargo`
//! processes, whose output cannot get into the protocol, as jobs: one still
//! running after [`REPLY_WAIT`] replies with a number to ask about, since
//! AI apps give up on a call after about a minute.
//!
//! The `playtest_` tools are the game's own agent server (`hearken-app`'s
//! `agent_server`), passed through under that prefix.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How long a call waits for its job before replying that it still runs.
const REPLY_WAIT: Duration = Duration::from_secs(45);
/// A playtest call may run the game for 300 seconds; past this it hangs.
const GAME_WAIT: Duration = Duration::from_secs(330);
/// Lines of a game's log a reply carries at most: new warnings, or the end
/// of the log when the game fails.
const MAX_LOG_LINES: usize = 30;
/// The end of a job's output a reply carries.
const MAX_OUTPUT: usize = 12_000;
/// What a job that wrote nothing is said to have written.
const NO_OUTPUT: &str = "(no output)";
/// Files `list_files` names at most.
const MAX_FILES: usize = 500;
const PREFIX: &str = "playtest_";
/// What a `hearken play --playtest` build says before the program's path.
pub const PLAYTEST_BUILT: &str = "Playtest build: ";

const DOCS: [(&str, &str); 11] = [
    ("readme", include_str!("../../../README.md")),
    ("ios", include_str!("../../../docs/ios.md")),
    ("l10n", include_str!("../../../docs/l10n.md")),
    ("live", include_str!("../../../docs/live.md")),
    ("online", include_str!("../../../docs/online.md")),
    ("reports", include_str!("../../../docs/reports.md")),
    (
        "state-machines",
        include_str!("../../../docs/state-machines.md"),
    ),
    ("touch", include_str!("../../../docs/touch.md")),
    ("updates", include_str!("../../../docs/updates.md")),
    (
        "waiting-for-speech",
        include_str!("../../../docs/waiting-for-speech.md"),
    ),
    ("zones", include_str!("../../../docs/zones.md")),
];

const INSTRUCTIONS: &str = "Makes games with the Hearken engine (Rust) on this computer. Read docs page readme before writing game code. Usual order: new_game, read and edit files, test_game, playtest_start and the playtest tools to play it, then release_game. Everything a player needs must be spoken or heard.";

pub fn run(folder: Option<&str>) -> Result<(), String> {
    crate::doctor::find_rustup();
    let server = Arc::new(Server::open(folder)?);
    let out = Arc::new(Mutex::new(std::io::stdout()));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        // Only a tool can take long. The rest is answered here, so it is all
        // written before a client that closes stdin early sees this end.
        let slow = line.contains("tools/call");
        let (server, out) = (server.clone(), out.clone());
        let reply = move || {
            if let Some(answer) = server.answer(&line) {
                let mut out = lock(&out);
                let _ = writeln!(out, "{answer}").and_then(|()| out.flush());
            }
        };
        if slow {
            std::thread::spawn(reply);
        } else {
            reply();
        }
    }
    server.close();
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

type Reply = Result<String, String>;

pub struct Server {
    root: PathBuf,
    jobs: Mutex<HashMap<u64, Arc<Job>>>,
    playtest: Mutex<Playtest>,
}

#[derive(Default)]
struct Playtest {
    /// The build under way, and the game it is for.
    build: Option<(String, Arc<Job>)>,
    game: Option<Game>,
}

impl Server {
    fn new(root: &Path) -> Result<Server, String> {
        fs::create_dir_all(root)
            .and_then(|()| root.canonicalize())
            .map(|root| Server {
                root,
                jobs: Mutex::default(),
                playtest: Mutex::default(),
            })
            .map_err(|e| format!("Could not use {}: {e}", root.display()))
    }

    /// For the games in `folder`, or the usual games folder.
    pub fn open(folder: Option<&str>) -> Result<Server, String> {
        let root = match folder {
            Some(f) => PathBuf::from(f),
            None => dirs::home_dir()
                .ok_or("There is no home folder. Name the games folder.")?
                .join("Hearken Games"),
        };
        Server::new(&root)
    }

    /// Nobody is left to answer: ends the builds. A playtest ends when its
    /// pipe closes with this process.
    pub fn close(&self) {
        for job in lock(&self.jobs).values() {
            let _ = job.stop();
        }
    }

    /// The answer to one JSON-RPC message; `None` for a notification.
    pub fn answer(&self, line: &str) -> Option<Value> {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return Some(json!({ "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": "parse error" } }));
        };
        let id = msg.get("id")?.clone();
        let params = &msg["params"];
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "hearken", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let (text, is_error) = match self.call(name, &params["arguments"]) {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
            }
            method => {
                return Some(json!({ "jsonrpc": "2.0", "id": id,
                    "error": { "code": -32601, "message": format!("no method {method}") } }))
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(&self, name: &str, args: &Value) -> Reply {
        match name {
            "list_games" => self.list_games(),
            "docs" => docs(args),
            "new_game" => self.new_game(args),
            "list_files" => self.list_files(args),
            "read_file" => {
                let path = self.file(args)?;
                let text = read_text(&path, text(args, "path")?)?;
                Ok(page(&text, args))
            }
            "write_file" => self.write_file(args),
            "edit_file" => self.edit_file(args),
            "test_game" => {
                let mut cmd = Command::new("cargo");
                cmd.arg("test");
                let note = crate::doctor::prepare_build(&mut cmd);
                if let Some(filter) = args["filter"].as_str() {
                    // After `--`, so a filter can never be read as a Cargo option.
                    cmd.args(["--", filter]);
                }
                let reply = self.run_job("the tests", cmd, &self.game(args)?);
                match note {
                    Some(note) => reply
                        .map(|text| format!("{note}\n{text}"))
                        .map_err(|text| format!("{note}\n{text}")),
                    None => reply,
                }
            }
            "play_game" => self.hearken("the build", &["play"], &self.game(args)?),
            "release_game" => self.release(args),
            "update_hearken" => self.hearken("the update", &["update"], &self.game(args)?),
            "release_keys" => {
                let command = match text(args, "key")? {
                    "seal" => "seal-key",
                    "update" => "update-key",
                    _ => return Err("key is seal or update.".into()),
                };
                self.hearken("the key check", &[command], &self.game(args)?)
            }
            "check_computer" => self.hearken("the check", &["doctor"], &self.root),
            "job_status" => {
                let job = self.job(args)?;
                self.finish(&job)
            }
            "job_stop" => {
                self.job(args)?.stop()?;
                Ok("Stopped.".into())
            }
            "playtest_start" => self.playtest_start(args),
            _ => match name.strip_prefix(PREFIX) {
                Some(tool) if game_tools().iter().any(|t| t["name"] == tool) => {
                    self.playtest_call(tool, args)
                }
                _ => Err(format!("unknown tool: {name}")),
            },
        }
    }

    // Games and files.

    /// The folder of the game the call names: one directly inside the games
    /// folder.
    fn game(&self, args: &Value) -> Result<PathBuf, String> {
        let name = text(args, "game")?;
        let mut parts = Path::new(name).components();
        let one = matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        );
        let dir = self.root.join(name);
        if one && dir.join("Cargo.toml").is_file() {
            // A link inside the games folder may lead to a game kept elsewhere.
            return dir.canonicalize().map(plain).map_err(|e| e.to_string());
        }
        Err(format!("There is no game called {name}. See list_games."))
    }

    /// The file the call names, inside its game's folder even through links.
    fn file(&self, args: &Value) -> Result<PathBuf, String> {
        inside(&self.game(args)?, text(args, "path")?)
    }

    fn list_games(&self) -> Reply {
        let mut names: Vec<String> = fs::read_dir(&self.root)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter(|e| e.path().join("Cargo.toml").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let root = plain(self.root.clone());
        Ok(if names.is_empty() {
            format!("No games yet in {}.", root.display())
        } else {
            format!("In {}:\n{}", root.display(), names.join("\n"))
        })
    }

    fn new_game(&self, args: &Value) -> Reply {
        let name = text(args, "name")?;
        crate::new::Names::new(name, None)?;
        let mut words = vec!["new".to_string(), name.to_string()];
        if let Some(t) = args["template"].as_str() {
            words.push(format!("--template={t}"));
        }
        if let Some(t) = args["title"].as_str() {
            if t.contains(['"', '\\']) || t.chars().any(char::is_control) {
                return Err("A title can't have quotes, backslashes or line breaks.".into());
            }
            words.push(format!("--title={t}"));
        }
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        self.hearken("making the game", &words, &self.root)
    }

    fn list_files(&self, args: &Value) -> Reply {
        let game = self.game(args)?;
        let from = match args["path"].as_str().filter(|p| !p.is_empty()) {
            Some(path) => inside(&game, path)?,
            None => game.clone(),
        };
        if !from.is_dir() {
            let path = args["path"].as_str().unwrap_or_default();
            return Err(format!(
                "There is no folder {path} in the game. Call list_files without a path."
            ));
        }
        let mut found = Vec::new();
        let mut folders = vec![from];
        while let Some(dir) = folders.pop() {
            for entry in fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let name = entry.file_name();
                if kind.is_dir() {
                    if name != ".git" && name != "target" && name != "node_modules" {
                        folders.push(entry.path());
                    }
                } else if kind.is_file() {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    let path = entry.path();
                    let rel = path.strip_prefix(&game).unwrap_or(&path);
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    found.push(format!("{rel} ({size} bytes)"));
                }
            }
        }
        found.sort();
        let more = found.len().saturating_sub(MAX_FILES);
        found.truncate(MAX_FILES);
        if more > 0 {
            found.push(format!("and {more} more. Name a folder to see them."));
        }
        Ok(if found.is_empty() {
            "No files.".into()
        } else {
            found.join("\n")
        })
    }

    fn write_file(&self, args: &Value) -> Reply {
        let path = self.file(args)?;
        let content = text(args, "content")?;
        let failed = |e| {
            format!(
                "Could not write {}: {e}",
                args["path"].as_str().unwrap_or_default()
            )
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(failed)?;
        }
        fs::write(&path, content).map_err(failed)?;
        Ok(format!("Wrote {} lines.", content.lines().count()))
    }

    fn edit_file(&self, args: &Value) -> Reply {
        let path = self.file(args)?;
        let raw = read_text(&path, text(args, "path")?)?;
        let (old, new) = (text(args, "old_text")?, text(args, "new_text")?);
        // Match and write in the file's own line endings.
        let crlf = raw.contains("\r\n");
        let fit = |s: &str| {
            let s = s.replace("\r\n", "\n");
            if crlf {
                s.replace('\n', "\r\n")
            } else {
                s
            }
        };
        let old = fit(old);
        match raw.matches(old.as_str()).count() {
            _ if old.is_empty() => Err("old_text is empty.".into()),
            1 => {
                fs::write(&path, raw.replacen(&old, &fit(new), 1)).map_err(|e| {
                    format!(
                        "Could not write {}: {e}",
                        args["path"].as_str().unwrap_or_default()
                    )
                })?;
                Ok("Changed.".into())
            }
            0 => Err("old_text is not in the file. Read the file again.".into()),
            n => Err(format!(
                "old_text is in the file {n} times. Include more of the text around it."
            )),
        }
    }

    // Commands.

    fn release(&self, args: &Value) -> Reply {
        let game = self.game(args)?;
        let mut words = vec!["release".to_string()];
        for name in ["channel", "label"] {
            if let Some(value) = args[name].as_str() {
                words.push(format!("--{name}={value}"));
            }
        }
        if let Some(notes) = args["notes"].as_str() {
            let path = scratch("notes", "md");
            fs::write(&path, notes).map_err(|e| e.to_string())?;
            words.push(format!("--notes={}", path.display()));
        }
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        self.hearken("the release", &words, &game)
    }

    /// This same command with other words, as a job.
    fn hearken(&self, what: &'static str, words: &[&str], dir: &Path) -> Reply {
        self.run_job(what, hearken(words)?, dir)
    }

    fn run_job(&self, what: &'static str, cmd: Command, dir: &Path) -> Reply {
        let job = self.start_job(what, cmd, dir)?;
        self.finish(&job)
    }

    fn start_job(&self, what: &'static str, cmd: Command, dir: &Path) -> Result<Arc<Job>, String> {
        let mut jobs = lock(&self.jobs);
        let id = jobs.len() as u64 + 1;
        let job = Arc::new(Job::start(id, what, cmd, dir)?);
        jobs.insert(id, job.clone());
        Ok(job)
    }

    fn job(&self, args: &Value) -> Result<Arc<Job>, String> {
        args["job"]
            .as_u64()
            .and_then(|id| lock(&self.jobs).get(&id).cloned())
            .ok_or_else(|| "There is no such job.".into())
    }

    fn finish(&self, job: &Job) -> Reply {
        match job.wait(REPLY_WAIT) {
            Some(true) => Ok(job.output()),
            Some(false) => Err(job.output()),
            None => Ok(format!(
                "Still running {} (job {}). Call job_status with it. Last line: {}",
                job.what,
                job.id,
                job.last_line()
            )),
        }
    }

    // Playtests.

    fn playtest_start(&self, args: &Value) -> Reply {
        let dir = self.game(args)?;
        let name = text(args, "game")?.to_string();
        let mut playtest = lock(&self.playtest);
        // One at a time: dropping it closes its pipe, which ends the game.
        playtest.game = None;
        let building = playtest.build.take().filter(|(game, _)| *game == name);
        let job = match building {
            Some((_, job)) => job,
            None => {
                let cmd = hearken(&["play", ".", "--playtest"])?;
                self.start_job("the playtest build", cmd, &dir)?
            }
        };
        match job.wait(REPLY_WAIT) {
            None => {
                let reply = format!(
                    "Still building (job {}). Call playtest_start again. Last line: {}",
                    job.id,
                    job.last_line()
                );
                playtest.build = Some((name, job));
                return Ok(reply);
            }
            Some(false) => return Err(job.output()),
            Some(true) => {}
        }
        let output = job.output();
        let exe = output
            .lines()
            .find_map(|l| l.strip_prefix(PLAYTEST_BUILT))
            .ok_or("The build did not say where the game is.")?;
        let mut game = Game::open(Path::new(exe), &dir)?;
        // The first call opens the window.
        let heard = game.call("listen", &json!({}))?;
        playtest.game = Some(game);
        Ok(heard)
    }

    fn playtest_call(&self, tool: &str, args: &Value) -> Reply {
        let mut playtest = lock(&self.playtest);
        let game = playtest
            .game
            .as_mut()
            .ok_or("No game is open. Call playtest_start.")?;
        let reply = game.call(tool, args);
        if tool == "quit_game" || game.gone() {
            playtest.game = None;
        }
        reply
    }
}

/// Every tool: this server's, and the game's own under `playtest_`.
fn tools() -> Vec<Value> {
    let mut tools: Vec<Value> =
        serde_json::from_str(include_str!("mcp/tools.json")).expect("tools.json is JSON");
    tools.extend(game_tools().into_iter().map(|mut tool| {
        let name = tool["name"].as_str().unwrap_or_default().to_string();
        tool["name"] = format!("{PREFIX}{name}").into();
        let look = ["listen", "screen", "wait", "wait_for"].contains(&name.as_str());
        tool["annotations"] = if look {
            json!({ "readOnlyHint": true })
        } else {
            json!({ "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false })
        };
        tool
    }));
    tools
}

/// The agent server's tools, as the game lists them.
fn game_tools() -> Vec<Value> {
    serde_json::from_str(include_str!(
        "../../hearken-app/src/agent_server/tools.json"
    ))
    .expect("tools.json is JSON")
}

fn text<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args[name]
        .as_str()
        .ok_or_else(|| format!("{name} is required"))
}

/// `path` inside `game`: relative, never up, and not through a link that
/// leads out.
fn inside(game: &Path, path: &str) -> Result<PathBuf, String> {
    let outside = || format!("{path} is not a path inside the game's folder.");
    let rel = Path::new(path);
    let plain_parts = rel
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    // A colon names a drive or an alternate data stream on Windows.
    if path.is_empty() || !plain_parts || (cfg!(windows) && path.contains(':')) {
        return Err(outside());
    }
    if rel
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err("The .git folder is off limits.".into());
    }
    let full = game.join(rel);
    let real_game = game.canonicalize().map_err(|e| e.to_string())?;
    // `symlink_metadata`, so a link to nothing yet still counts as there.
    let there = full
        .ancestors()
        .find(|p| p.symlink_metadata().is_ok())
        .and_then(|p| p.canonicalize().ok());
    match there {
        Some(real) if real.starts_with(&real_game) => Ok(full),
        _ => Err(outside()),
    }
}

/// `canonicalize` answers `\\?\C:\...` on Windows, which Cargo and people
/// read poorly.
fn plain(path: PathBuf) -> PathBuf {
    match path.to_string_lossy().strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

/// The text of the file at `path`, which the call named `name`.
fn read_text(path: &Path, name: &str) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("There is no file {name} in the game. See list_files.")
        }
        _ => format!("Could not read {name}: {e}"),
    })?;
    String::from_utf8(bytes).map_err(|e| {
        format!(
            "{name} is not a text file ({} bytes).",
            e.into_bytes().len()
        )
    })
}

fn docs(args: &Value) -> Reply {
    let names = DOCS.map(|(name, _)| name).join(", ");
    let Some(want) = args["page"].as_str() else {
        return Ok(format!("Pages: {names}"));
    };
    DOCS.iter()
        .find(|(name, _)| *name == want)
        .map(|(_, body)| page(body, args))
        .ok_or_else(|| format!("No page {want}. Pages: {names}"))
}

/// The lines the call asks for, and where they are when that is not all.
fn page(body: &str, args: &Value) -> String {
    let total = body.lines().count();
    let from = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = args["limit"].as_u64().unwrap_or(400).clamp(1, 1000) as usize;
    let lines: Vec<&str> = body.lines().skip(from - 1).take(limit).collect();
    if lines.len() == total {
        return lines.join("\n");
    }
    if lines.is_empty() {
        return format!("(No line {from}. There are {total}.)");
    }
    let to = from - 1 + lines.len();
    format!("{}\n\n(Lines {from} to {to} of {total}.)", lines.join("\n"))
}

fn hearken(words: &[&str]) -> Result<Command, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(words);
    Ok(cmd)
}

/// A new file name in the temporary folder.
fn scratch(what: &str, ext: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "hearken-mcp-{what}-{}-{nanos}.{ext}",
        std::process::id()
    ))
}

/// No console window for a child of a server that has none itself.
fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// A command running on its own. Its output goes to a file, not a pipe: a
/// game that `hearken play` starts could inherit a pipe and hold it open.
struct Job {
    id: u64,
    what: &'static str,
    child: Mutex<Child>,
    log: PathBuf,
}

impl Job {
    fn start(id: u64, what: &'static str, mut cmd: Command, dir: &Path) -> Result<Job, String> {
        let log = scratch(&format!("job-{id}"), "log");
        let out = File::options()
            .write(true)
            .create_new(true)
            .open(&log)
            .map_err(|e| e.to_string())?;
        cmd.current_dir(plain(dir.to_path_buf()))
            .stdin(Stdio::null())
            .stdout(out.try_clone().map_err(|e| e.to_string())?)
            .stderr(out);
        #[cfg(unix)]
        {
            // A group of its own, so `stop` reaches the compiler too.
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = quiet(&mut cmd)
            .spawn()
            .map_err(|e| format!("Could not start {what}: {e}. Is Rust installed?"))?;
        Ok(Job {
            id,
            what,
            child: Mutex::new(child),
            log,
        })
    }

    /// Whether it succeeded, or `None` while it still runs after `limit`.
    fn wait(&self, limit: Duration) -> Option<bool> {
        let until = Instant::now() + limit;
        loop {
            // The lock is let go between looks, so `stop` can get in.
            match lock(&self.child).try_wait() {
                Ok(Some(status)) => return Some(status.success()),
                Ok(None) if Instant::now() < until => {}
                Ok(None) => return None,
                Err(_) => return Some(false),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The end of what it has written.
    fn output(&self) -> String {
        let bytes = fs::read(&self.log).unwrap_or_default();
        let all = String::from_utf8_lossy(&bytes);
        let all = all.trim();
        if all.is_empty() {
            return NO_OUTPUT.into();
        }
        let mut from = all.len().saturating_sub(MAX_OUTPUT);
        while !all.is_char_boundary(from) {
            from += 1;
        }
        let cut = if from > 0 { "(start left out)\n" } else { "" };
        format!("{cut}{}", &all[from..])
    }

    /// The last line it has written, or "none yet" when it has written none.
    fn last_line(&self) -> String {
        let output = self.output();
        if output == NO_OUTPUT {
            return "none yet".into();
        }
        output.lines().next_back().unwrap_or("none yet").into()
    }

    /// Ends it and everything it started.
    fn stop(&self) -> Result<(), String> {
        let mut child = lock(&self.child);
        if !matches!(child.try_wait(), Ok(None)) {
            return Ok(());
        }
        let pid = child.id().to_string();
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("taskkill");
            c.args(["/T", "/F", "/PID", &pid]);
            c
        } else {
            let mut c = Command::new("kill");
            c.args(["-TERM", "--", &format!("-{pid}")]);
            c
        };
        let _ = quiet(&mut cmd).output();
        // Whatever that missed, at least the command itself.
        let _ = child.kill();
        child.wait().map(|_| ()).map_err(|e| e.to_string())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.log);
    }
}

/// The warnings, errors and panics among a game's log lines, the latest
/// [`MAX_LOG_LINES`] of them.
#[cfg(test)]
fn troubles(log: &str) -> Vec<&str> {
    let mut found: Vec<&str> = log.lines().filter(|l| is_trouble(l)).collect();
    found.drain(..found.len().saturating_sub(MAX_LOG_LINES));
    found
}

/// The latest [`MAX_LOG_LINES`] warnings, errors and panics among the whole
/// lines of the log at `path` from byte `seen` on, and where those lines end.
fn new_troubles(path: &Path, seen: u64) -> (Vec<String>, u64) {
    let Ok(mut file) = File::open(path) else {
        return (Vec::new(), seen);
    };
    if file.seek(SeekFrom::Start(seen)).is_err() {
        return (Vec::new(), seen);
    }
    let mut reader = BufReader::new(file);
    let (mut found, mut end, mut line) = (std::collections::VecDeque::new(), seen, Vec::new());
    let mut chunk = [0; 8192];
    while let Ok(n @ 1..) = reader.read(&mut chunk) {
        for &byte in &chunk[..n] {
            line.push(byte);
            if byte == b'\n' {
                end += line.len() as u64;
                let text = String::from_utf8_lossy(&line[..line.len() - 1]);
                let text = text.strip_suffix('\r').unwrap_or(&text).to_owned();
                if is_trouble(&text) {
                    found.push_back(text);
                    if found.len() > MAX_LOG_LINES {
                        found.pop_front();
                    }
                }
                line.clear();
            }
        }
    }
    (found.into(), end)
}

/// The last [`MAX_LOG_LINES`] lines of the log at `path`, read from its end.
fn tail_of_file(path: &Path) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(mut pos) = file.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    while pos > 0 {
        // One more line than kept, so the first one kept is whole.
        let lines = buf.iter().filter(|b| **b == b'\n').count();
        if lines > MAX_LOG_LINES + 1 {
            break;
        }
        let take = pos.min(8192);
        pos -= take;
        if file.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chunk = vec![0; take as usize];
        if file.read_exact(&mut chunk).is_err() {
            break;
        }
        chunk.append(&mut buf);
        buf = chunk;
    }
    let text = String::from_utf8_lossy(&buf);
    tail(&text).into_iter().map(str::to_owned).collect()
}

fn is_trouble(line: &str) -> bool {
    line.contains(" WARN ") || line.contains(" ERROR ") || line.contains("panicked at")
}

/// The last [`MAX_LOG_LINES`] lines of `log`.
fn tail(log: &str) -> Vec<&str> {
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(MAX_LOG_LINES)..].to_vec()
}

/// A game open for a playtest: its agent server, over its own stdio.
struct Game {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    next: u64,
    /// The game's standard error, in a file so a full pipe can't stall it.
    log: PathBuf,
    /// How much of the log replies have covered.
    seen: u64,
}

impl Game {
    fn open(exe: &Path, dir: &Path) -> Result<Game, String> {
        let log = scratch("game", "log");
        let errors = File::options()
            .write(true)
            .create_new(true)
            .open(&log)
            .map_err(|e| format!("Could not make the game's log: {e}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg("--agent-server")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors);
        let mut child = cmd.spawn().map_err(|e| {
            let _ = fs::remove_file(&log);
            format!("Could not start the game: {e}")
        })?;
        let input = child.stdin.take().ok_or("The game has no input.")?;
        let output = child.stdout.take().ok_or("The game has no output.")?;
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Game {
            child,
            input,
            lines,
            next: 0,
            log,
            seen: 0,
        })
    }

    /// The game's answer, with what its log says about trouble: the new
    /// warnings and errors, or the end of it when the game is gone or silent.
    fn call(&mut self, tool: &str, args: &Value) -> Reply {
        let (mut reply, answered) = match self.ask(tool, args) {
            Ok(reply) => (reply, true),
            Err(why) => (Err(why), false),
        };
        // Only the lines a reply can carry are kept, however long the log is.
        let lines = if answered {
            // Whole new lines only.
            let (lines, seen) = new_troubles(&self.log, self.seen);
            self.seen = seen;
            lines
        } else {
            self.seen = fs::metadata(&self.log).map_or(self.seen, |m| m.len());
            tail_of_file(&self.log)
        };
        if !lines.is_empty() {
            let text = match &mut reply {
                Ok(text) | Err(text) => text,
            };
            text.push_str("\n\nFrom the game's log:\n");
            text.push_str(&lines.join("\n"));
        }
        reply
    }

    /// One call to the game. The outer error is the game not answering.
    fn ask(&mut self, tool: &str, args: &Value) -> Result<Reply, String> {
        const CLOSED: &str = "The game closed. Call playtest_start to open it again.";
        self.next += 1;
        let args = if args.is_object() {
            args.clone()
        } else {
            json!({})
        };
        let ask = json!({ "jsonrpc": "2.0", "id": self.next, "method": "tools/call",
            "params": { "name": tool, "arguments": args } });
        writeln!(self.input, "{ask}")
            .and_then(|()| self.input.flush())
            .map_err(|_| CLOSED)?;
        let until = Instant::now() + GAME_WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => "The game stopped answering.",
                mpsc::RecvTimeoutError::Disconnected => CLOSED,
            })?;
            // Anything else the game prints is not an answer.
            let Ok(answer) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if answer["id"] != self.next {
                continue;
            }
            let said = answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let failed = answer["result"]["isError"].as_bool().unwrap_or(true);
            return Ok(if failed { Err(said) } else { Ok(said) });
        }
    }

    fn gone(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        // Asked to quit, it closes its recording and settings; then made to.
        let quit = json!({ "jsonrpc": "2.0", "id": 0, "method": "tools/call",
            "params": { "name": "quit_game", "arguments": {} } });
        let _ = writeln!(self.input, "{quit}").and_then(|()| self.input.flush());
        let until = Instant::now() + Duration::from_secs(5);
        while !self.gone() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.log);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A games folder with one game in it, and a file beside it.
    fn server() -> (tempfile::TempDir, Server) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("games");
        fs::create_dir_all(root.join("cave/src")).unwrap();
        fs::write(root.join("cave/Cargo.toml"), "[package]\n").unwrap();
        fs::write(root.join("cave/src/lib.rs"), "one\r\ntwo\r\ntwo\r\n").unwrap();
        fs::write(root.join("secret.txt"), "secret").unwrap();
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        let server = Server::new(&root).unwrap();
        (dir, server)
    }

    #[test]
    fn files_stay_inside_the_game() {
        let (dir, s) = server();
        let read =
            |game: &str, path: &str| s.call("read_file", &json!({ "game": game, "path": path }));
        assert_eq!(read("cave", "src/lib.rs").unwrap(), "one\ntwo\ntwo");
        let absolute = dir.path().join("games/secret.txt");
        for path in [
            "../secret.txt",
            "src/../../secret.txt",
            "",
            ".git/config",
            "src/../.GIT/config",
            absolute.to_str().unwrap(),
        ] {
            assert!(read("cave", path).is_err(), "{path}");
            let write = json!({ "game": "cave", "path": path, "content": "x" });
            assert!(s.call("write_file", &write).is_err(), "{path}");
        }
        for game in ["..", ".", "", "cave/..", "secret.txt", "cave/src"] {
            assert!(read(game, "Cargo.toml").is_err(), "{game}");
        }
        assert_eq!(fs::read_to_string(absolute).unwrap(), "secret");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_game_is_refused() {
        let (dir, s) = server();
        let cave = dir.path().join("games/cave");
        std::os::unix::fs::symlink(dir.path(), cave.join("out")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("new"), cave.join("dangling")).unwrap();
        for path in ["out/games/secret.txt", "dangling"] {
            let write = json!({ "game": "cave", "path": path, "content": "x" });
            assert!(s.call("write_file", &write).is_err(), "{path}");
        }
    }

    #[test]
    fn an_edit_needs_one_match_and_keeps_line_endings() {
        let (dir, s) = server();
        let edit = |old: &str, new: &str| {
            s.call(
                "edit_file",
                &json!({ "game": "cave", "path": "src/lib.rs", "old_text": old, "new_text": new }),
            )
        };
        assert!(edit("two", "three").is_err());
        assert!(edit("four", "three").is_err());
        assert!(edit("", "three").is_err());
        edit("one\ntwo", "one\nand a half\ntwo").unwrap();
        let file = dir.path().join("games/cave/src/lib.rs");
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            "one\r\nand a half\r\ntwo\r\ntwo\r\n"
        );
    }

    #[test]
    fn every_listed_tool_is_answered_and_named_once() {
        let (_dir, s) = server();
        let tools = tools();
        let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        for tool in &tools {
            assert!(tool["annotations"]["readOnlyHint"].is_boolean(), "{tool}");
        }
        for name in &names {
            // These two need no arguments and would run for real.
            if *name != "check_computer" && *name != "list_games" {
                let said = s.call(name, &Value::Null).unwrap_or_else(|e| e);
                assert!(!said.starts_with("unknown tool"), "{name}");
            }
        }
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn answers_the_handshake_and_stays_quiet_for_notifications() {
        let (_dir, s) = server();
        let hello = s
            .answer(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
            .unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        assert!(s
            .answer(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
        assert_eq!(s.answer("{").unwrap()["error"]["code"], -32700);
        let games = s
            .answer(r#"{"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"list_games"}}"#)
            .unwrap();
        assert_eq!(
            (&games["id"], &games["result"]["isError"]),
            (&json!("a"), &json!(false))
        );
    }

    #[test]
    fn a_job_reports_its_result_and_can_be_stopped() {
        let (dir, s) = server();
        let mut cmd = Command::new("cargo");
        cmd.arg("--version");
        assert!(s
            .run_job("a check", cmd, dir.path())
            .unwrap()
            .starts_with("cargo "));
        let mut cmd = Command::new("cargo");
        cmd.arg("no-such-command-here");
        assert!(s.run_job("a check", cmd, dir.path()).is_err());

        let mut slow = if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", "60", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("60");
            c
        };
        slow.env("LC_ALL", "C");
        let job = s.start_job("a wait", slow, dir.path()).unwrap();
        assert_eq!(job.wait(Duration::from_millis(100)), None);
        s.call("job_stop", &json!({ "job": job.id })).unwrap();
        assert_eq!(job.wait(Duration::ZERO), Some(false));
    }

    #[test]
    fn pages_say_where_they_are() {
        assert_eq!(page("a\nb\nc", &json!({})), "a\nb\nc");
        assert_eq!(
            page("a\nb\nc", &json!({ "offset": 2, "limit": 1 })),
            "b\n\n(Lines 2 to 2 of 3.)"
        );
        assert!(docs(&json!({ "page": "readme" })).unwrap().contains("# "));
    }

    #[test]
    fn errors_name_the_file_or_folder() {
        let (_dir, s) = server();
        let ask = |tool: &str, path: &str| {
            s.call(tool, &json!({ "game": "cave", "path": path }))
                .unwrap_err()
        };
        assert!(ask("read_file", "src/none.rs").contains("no file src/none.rs"));
        assert!(ask("list_files", "sounds").contains("no folder sounds"));
        assert!(ask("list_files", "src/lib.rs").contains("no folder src/lib.rs"));
        assert_eq!(
            page("a\nb", &json!({ "offset": 9 })),
            "(No line 9. There are 2.)"
        );
    }

    #[test]
    fn a_log_gives_its_troubles() {
        let log = "[t INFO  a] fine\n[t WARN  hearken_audio::pool] sound x is missing\n\
                   thread 'main' panicked at src/lib.rs:1:1:\n[t ERROR a] bad\n";
        assert_eq!(troubles(log).len(), 3);
        assert_eq!(tail(&"line\n".repeat(99)).len(), MAX_LOG_LINES);
    }

    #[cfg(unix)]
    #[test]
    fn a_game_that_dies_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("game.sh");
        fs::write(
            &exe,
            "#!/bin/sh\nread line\necho 'no sounds folder' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let mut game = Game::open(&exe, dir.path()).unwrap();
        let err = game.call("listen", &json!({})).unwrap_err();
        assert!(err.contains("The game closed"), "{err}");
        assert!(err.contains("no sounds folder"), "{err}");
    }

    /// The `hearken` binary built beside this test binary.
    fn hearken_bin() -> PathBuf {
        let mut exe = std::env::current_exe().unwrap();
        exe.pop();
        if exe.ends_with("deps") {
            exe.pop();
        }
        exe.join(format!("hearken{}", std::env::consts::EXE_SUFFIX))
    }

    #[test]
    fn mcp_stdout_stays_json_with_a_stale_prism_dir() {
        use std::io::{Read as _, Write as _};
        let (dir, _s) = server();
        let root = dir.path().join("games");
        let mut child = Command::new(hearken_bin())
            .arg("mcp")
            .arg(&root)
            .env("PRISM_LIB_DIR", dir.path().join("gone"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for ask in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"test_game","arguments":{"game":"cave"}}}"#,
        ] {
            writeln!(input, "{ask}").unwrap();
        }
        // Tool calls are answered on threads, so read them before closing.
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut lines = Vec::new();
        for _ in 0..2 {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            lines.push(line);
        }
        drop(input);
        child.wait().unwrap();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        lines.extend(rest.lines().map(|l| format!("{l}\n")));
        let stdout = lines.concat();
        let replies: Vec<Value> = stdout
            .lines()
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|e| panic!("not JSON-RPC: {line:?}: {e}"))
            })
            .collect();
        assert_eq!(replies.len(), 2, "{stdout}");
        assert!(replies.iter().all(|r| r["jsonrpc"] == "2.0"), "{stdout}");
        let text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("PRISM_LIB_DIR names") && text.contains("Building Prism from source."),
            "{text}"
        );
    }

    #[test]
    fn a_job_with_no_output_says_none_yet() {
        let dir = tempfile::tempdir().unwrap();
        let mut quiet = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", ""]);
            c
        } else {
            Command::new("true")
        };
        quiet.env("LC_ALL", "C");
        let job = Job::start(2, "a wait", quiet, dir.path()).unwrap();
        assert_eq!(job.wait(Duration::from_secs(10)), Some(true));
        assert_eq!(job.output(), NO_OUTPUT);
        assert_eq!(job.last_line(), "none yet");
    }

    #[test]
    fn a_long_log_gives_only_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("game.log");
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str(&format!("[t INFO  a] line {i}\r\n"));
            if i % 100 == 0 {
                text.push_str(&format!("[t WARN  a] trouble {i}\n"));
            }
        }
        text.push_str("[t ERROR a] last\nno newline at the end");
        fs::write(&log, &text).unwrap();
        let end = tail_of_file(&log);
        assert_eq!(end.len(), MAX_LOG_LINES);
        assert_eq!(end.last().unwrap(), "no newline at the end");
        assert_eq!(end, tail(&text));

        let (found, seen) = new_troubles(&log, 0);
        let want: Vec<String> = troubles(&text).into_iter().map(str::to_owned).collect();
        assert_eq!(found, want);
        assert_eq!(found.len(), MAX_LOG_LINES);
        // The unfinished last line is left for the next look.
        assert_eq!(seen, (text.len() - "no newline at the end".len()) as u64);
        assert_eq!(new_troubles(&log, seen).0, Vec::<String>::new());
        assert!(tail_of_file(&dir.path().join("missing")).is_empty());
    }
}
