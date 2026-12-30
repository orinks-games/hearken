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

/// How long a call waits for its job before replying that it still runs,
/// unless its `wait` says otherwise.
const REPLY_WAIT: Duration = Duration::from_secs(45);
/// The longest `wait` a call may ask for.
const MAX_REPLY_WAIT: u64 = 1800;
/// A playtest call may run the game for 300 seconds; past this it hangs.
const GAME_WAIT: Duration = Duration::from_secs(330);
/// Lines of a game's log a reply carries at most: new warnings, or the end
/// of the log when the game fails.
const MAX_LOG_LINES: usize = 30;
/// The end of a job's output a reply carries.
const MAX_OUTPUT: usize = 12_000;
/// What comes before the game's log lines in a reply.
const FROM_LOG: &str = "\n\nFrom the game's log:\n";
/// What a job that wrote nothing is said to have written.
const NO_OUTPUT: &str = "(no output)";
/// Files `list_files` names at most.
const MAX_FILES: usize = 500;
/// Lines `search_files` returns at most, how long each may be, and the size
/// past which a file is not searched.
const MAX_MATCHES: usize = 200;
const MAX_MATCH_CHARS: usize = 300;
const MAX_SEARCHED: u64 = 2_000_000;
/// Steps `playtest_steps` takes at most, repeats counted, and how long it
/// goes on starting new ones.
const MAX_STEPS: u64 = 1000;
const STEPS_SECONDS: f64 = 45.0;
const MAX_STEPS_SECONDS: f64 = 1800.0;
const PREFIX: &str = "playtest_";
/// The job whose output is counted rather than sent whole.
const TESTS: &str = "the tests";
/// What a `hearken play --playtest` build says before the program's path.
pub const PLAYTEST_BUILT: &str = "Playtest build: ";

const DOCS: [(&str, &str); 12] = [
    ("readme", include_str!("../../../README.md")),
    ("ios", include_str!("../../../docs/ios.md")),
    ("l10n", include_str!("../../../docs/l10n.md")),
    ("live", include_str!("../../../docs/live.md")),
    ("online", include_str!("../../../docs/online.md")),
    ("qa-smoke", include_str!("../../../docs/qa-smoke.md")),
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

const INSTRUCTIONS: &str = "Makes games with the Hearken engine (Rust) on this computer. Read docs page readme before writing game code. Usual order: new_game, read and edit files, test_game, playtest_start and the playtest tools to play it, then release_game. In a game of many packages, name one in test_game, or every package is built. To play more than a few keys, send them together with playtest_steps. Everything a player needs must be spoken or heard.";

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

/// The one playtest. `playtest_start` moves it to `Building`, then `Open`;
/// a failed build, `quit_game` or the game closing itself, to `Closed`.
#[derive(Default)]
enum Playtest {
    #[default]
    Closed,
    /// The build under way, and the game it is for.
    Building(String, Arc<Job>),
    Open(Game),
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
            "search_files" => self.search_files(args),
            "read_file" => {
                let path = self.file(args)?;
                let text = read_text(&path, text(args, "path")?)?;
                Ok(page(&text, args))
            }
            "write_file" => self.write_file(args),
            "edit_file" => self.edit_file(args),
            "test_game" => self.test_game(args),
            "play_game" => self.hearken("the build", &["play"], &self.game(args)?, args),
            "release_game" => self.release(args),
            "update_hearken" => self.hearken("the update", &["update"], &self.game(args)?, args),
            "release_keys" => {
                let command = match text(args, "key")? {
                    "seal" => "seal-key",
                    "update" => "update-key",
                    _ => return Err("key is seal or update.".into()),
                };
                self.hearken("the key check", &[command], &self.game(args)?, args)
            }
            "check_computer" => self.hearken("the check", &["doctor"], &self.root, args),
            "job_status" => {
                let job = self.job(args)?;
                self.finish(&job, reply_wait(args)?)
            }
            "job_stop" => {
                self.job(args)?.stop()?;
                Ok("Stopped.".into())
            }
            "playtest_start" => self.playtest_start(args),
            "playtest_steps" => self.playtest_steps(args),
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
        self.hearken("making the game", &words, &self.root, args)
    }

    fn list_files(&self, args: &Value) -> Reply {
        let game = self.game(args)?;
        let mut found: Vec<String> = files(&game, args)?
            .into_iter()
            .map(|(rel, path)| {
                let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                format!("{rel} ({size} bytes)")
            })
            .collect();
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

    /// The lines that contain `text`, any case, as `path:line: text`.
    fn search_files(&self, args: &Value) -> Reply {
        let game = self.game(args)?;
        let want = text(args, "text")?.to_lowercase();
        if want.is_empty() {
            return Err("text is empty.".into());
        }
        let mut found = Vec::new();
        let mut more = 0usize;
        for (rel, path) in files(&game, args)? {
            if path.metadata().map_or(true, |m| m.len() > MAX_SEARCHED) {
                continue;
            }
            let Ok(body) = read_text(&path, &rel) else {
                continue;
            };
            for (i, line) in body.lines().enumerate() {
                if !line.to_lowercase().contains(&want) {
                    continue;
                }
                if found.len() == MAX_MATCHES {
                    more += 1;
                    continue;
                }
                let line: String = line.trim().chars().take(MAX_MATCH_CHARS).collect();
                found.push(format!("{rel}:{}: {line}", i + 1));
            }
        }
        if more > 0 {
            found.push(format!("and {more} more. Name a folder or longer text."));
        }
        Ok(if found.is_empty() {
            "Not found.".into()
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
        self.hearken("the release", &words, &game, args)
    }

    /// This same command with other words, as a job.
    fn hearken(&self, what: &'static str, words: &[&str], dir: &Path, args: &Value) -> Reply {
        self.run_job(what, hearken(words)?, dir, args)
    }

    fn run_job(&self, what: &'static str, cmd: Command, dir: &Path, args: &Value) -> Reply {
        let wait = reply_wait(args)?;
        let job = self.start_job(what, cmd, dir)?;
        self.finish(&job, wait)
    }

    /// `cargo test`, of the package the call names or of them all.
    fn test_game(&self, args: &Value) -> Reply {
        let dir = self.game(args)?;
        let mut cmd = Command::new("cargo");
        cmd.arg("test");
        let note = crate::doctor::prepare_build(&mut cmd);
        if let Some(package) = args["package"].as_str() {
            let packages = crate::project::package_names(&dir)?;
            // A test program is named with underscores, its package with
            // either: take both.
            let same = |name: &&String| name.replace('_', "-") == package.replace('_', "-");
            let name = packages.iter().find(same).ok_or_else(|| {
                format!("No package {package}. Packages: {}", packages.join(", "))
            })?;
            cmd.arg(format!("--package={name}"));
        }
        if let Some(filter) = args["filter"].as_str() {
            // After `--`, so a filter can never be read as a Cargo option.
            cmd.args(["--", filter]);
        }
        let reply = self.run_job(TESTS, cmd, &dir, args);
        match note {
            Some(note) => reply
                .map(|text| format!("{note}\n{text}"))
                .map_err(|text| format!("{note}\n{text}")),
            None => reply,
        }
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

    fn finish(&self, job: &Job, wait: Duration) -> Reply {
        match job.wait(wait) {
            Some(true) if job.what == TESTS => Ok(tests_passed(&job.all_output())),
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
        let wait = reply_wait(args)?;
        let env = variables(&args["env"])?;
        let hidden = words(&args["hide_sounds"], "hide_sounds")?;
        let mut playtest = lock(&self.playtest);
        // One at a time: replacing it closes its pipe, which ends the game.
        let job = match std::mem::take(&mut *playtest) {
            Playtest::Building(game, job) if game == name => job,
            _ => {
                let cmd = hearken(&["play", ".", "--playtest"])?;
                self.start_job("the playtest build", cmd, &dir)?
            }
        };
        match job.wait(wait) {
            None => {
                let reply = format!(
                    "Still building (job {}). Call playtest_start again with the same arguments. Last line: {}",
                    job.id,
                    job.last_line()
                );
                *playtest = Playtest::Building(name, job);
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
        let mut game = Game::open(Path::new(exe), &dir, &env, hidden)?;
        // The first call opens the window.
        let heard = game.call("listen", &json!({}))?;
        *playtest = Playtest::Open(game);
        Ok(heard)
    }

    /// Runs `with` on the open game, and closes the playtest if the game is
    /// gone after it.
    fn with_game(&self, with: impl FnOnce(&mut Game) -> Reply) -> Reply {
        let mut playtest = lock(&self.playtest);
        let Playtest::Open(game) = &mut *playtest else {
            return Err("No game is open. Call playtest_start.".into());
        };
        let reply = with(game);
        if game.quit || game.gone() {
            *playtest = Playtest::Closed;
        }
        reply
    }

    fn playtest_call(&self, tool: &str, args: &Value) -> Reply {
        self.with_game(|game| game.call(tool, args))
    }

    /// Several playtest calls in one, each with what it heard.
    fn playtest_steps(&self, args: &Value) -> Reply {
        let steps = steps(args)?;
        let until = args["until"].as_str().map(str::to_lowercase);
        let limit = args["seconds"]
            .as_f64()
            .unwrap_or(STEPS_SECONDS)
            .clamp(1.0, MAX_STEPS_SECONDS);
        let end = Instant::now() + Duration::from_secs_f64(limit);
        self.with_game(|game| run_steps(&steps, until.as_deref(), end, |t, a| game.call(t, a)))
    }
}

/// One step of `playtest_steps`: a game tool and its arguments.
struct Step {
    tool: String,
    args: Value,
}

/// The steps the call names, repeats written out.
fn steps(args: &Value) -> Result<Vec<(usize, Arc<Step>)>, String> {
    let list = args["steps"]
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or("steps is a list of at least one step.")?;
    let tools = game_tools();
    let mut once = Vec::new();
    for (i, step) in list.iter().enumerate() {
        let n = i + 1;
        let tool = step["tool"]
            .as_str()
            .ok_or_else(|| format!("Step {n} has no tool."))?;
        let tool = tool.strip_prefix(PREFIX).unwrap_or(tool);
        if tool == "quit_game" || !tools.iter().any(|t| t["name"] == tool) {
            return Err(format!("Step {n}: {tool} is not a tool a step can use."));
        }
        let mut args = step.clone();
        if let Some(args) = args.as_object_mut() {
            args.remove("tool");
        }
        once.push((
            n,
            Arc::new(Step {
                tool: tool.to_string(),
                args,
            }),
        ));
    }
    let repeat = args["repeat"].as_u64().unwrap_or(1).max(1);
    if repeat.saturating_mul(once.len() as u64) > MAX_STEPS {
        return Err(format!("That is more than {MAX_STEPS} steps."));
    }
    Ok((0..repeat).flat_map(|_| once.iter().cloned()).collect())
}

/// Takes the steps in order, until one fails, a `wait_for` misses, `until`
/// is heard or the time is up. The reply says which, unless all were taken.
fn run_steps(
    steps: &[(usize, Arc<Step>)],
    until: Option<&str>,
    end: Instant,
    mut call: impl FnMut(&str, &Value) -> Reply,
) -> Reply {
    let mut said = Vec::new();
    let total = steps.len();
    for (taken, (n, step)) in steps.iter().enumerate() {
        if taken > 0 && Instant::now() >= end {
            said.push(format!(
                "Stopped: time is up, after {taken} of {total} steps."
            ));
            return Ok(said.join("\n"));
        }
        let key = ["key", "button", "gesture", "text"]
            .iter()
            .find_map(|k| step.args[*k].as_str())
            .map(|k| format!(" {k}"))
            .unwrap_or_default();
        let heard = call(&step.tool, &step.args);
        let failed = heard.is_err();
        let heard = heard.unwrap_or_else(|e| e);
        said.push(format!("[{n}] {}{key}\n{}", step.tool, heard.trim_end()));
        let taken = taken + 1;
        // What the game said, without what it logged.
        let heard = heard.split(FROM_LOG).next().unwrap_or_default();
        if failed {
            said.push(format!(
                "Stopped: that failed, at {taken} of {total} steps."
            ));
            return Err(said.join("\n"));
        }
        // How the game's `wait_for` starts its reply when time ran out.
        if step.tool == "wait_for" && heard.starts_with("(not heard") {
            said.push(format!("Stopped: not heard, at {taken} of {total} steps."));
            return Ok(said.join("\n"));
        }
        if until.is_some_and(|u| step.tool != "screen" && heard.to_lowercase().contains(u)) {
            said.push(format!("Stopped: heard it, at {taken} of {total} steps."));
            return Ok(said.join("\n"));
        }
    }
    Ok(said.join("\n"))
}

/// The game's reply without the sounds that contain one of `hidden`.
fn without_sounds(heard: String, hidden: &[String]) -> String {
    if hidden.is_empty() {
        return heard;
    }
    let kept: Vec<&str> = heard
        .lines()
        .filter(|line| {
            let sound = line.strip_prefix("sound: ").map(str::to_lowercase);
            !sound.is_some_and(|s| hidden.iter().any(|h| s.contains(h.as_str())))
        })
        .collect();
    if kept.is_empty() && !heard.is_empty() {
        "(silence)".into()
    } else {
        kept.join("\n")
    }
}

/// How long the call says to wait for a job.
fn reply_wait(args: &Value) -> Result<Duration, String> {
    match &args["wait"] {
        Value::Null => Ok(REPLY_WAIT),
        wait => wait
            .as_u64()
            .map(|s| Duration::from_secs(s.min(MAX_REPLY_WAIT)))
            .ok_or_else(|| "wait is a whole number of seconds.".into()),
    }
}

/// A list of words, lowercase.
fn words(list: &Value, name: &str) -> Result<Vec<String>, String> {
    let wrong = || format!("{name} is a list of words.");
    match list {
        Value::Null => Ok(Vec::new()),
        Value::Array(list) => list
            .iter()
            .map(|w| {
                w.as_str()
                    .filter(|w| !w.is_empty())
                    .map(str::to_lowercase)
                    .ok_or_else(wrong)
            })
            .collect(),
        _ => Err(wrong()),
    }
}

/// Environment variables for a game, from an object of strings.
fn variables(env: &Value) -> Result<Vec<(String, String)>, String> {
    let wrong = || "env is an object of names and text values.".to_string();
    match env {
        Value::Null => Ok(Vec::new()),
        Value::Object(env) => env
            .iter()
            .map(|(name, value)| {
                let value = value.as_str().ok_or_else(wrong)?;
                if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                    return Err(wrong());
                }
                Ok((name.clone(), value.to_string()))
            })
            .collect(),
        _ => Err(wrong()),
    }
}

/// What `cargo test` said when all passed: how many, and in which programs.
fn tests_passed(output: &str) -> String {
    let mut program = "";
    let mut counts = Vec::new();
    let mut total = 0u64;
    for line in output.lines().map(str::trim) {
        if line.starts_with("Running ") || line.starts_with("Doc-tests ") {
            program = line.strip_prefix("Running ").unwrap_or(line);
        } else if let Some(result) = line.strip_prefix("test result: ok. ") {
            let passed: u64 = result
                .split(' ')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            if passed > 0 {
                total += passed;
                counts.push(format!("{passed} in {program}"));
            }
        }
    }
    if total == 0 {
        return "No tests ran. Nothing has that name, or there are none.".into();
    }
    format!("Passed: {total}.\n{}", counts.join("\n"))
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

/// The files of `game`, or of the folder in it that `path` names, sorted:
/// each one's path in the game, and in full. Not what Git and builds keep.
fn files(game: &Path, args: &Value) -> Result<Vec<(String, PathBuf)>, String> {
    let from = match args["path"].as_str().filter(|p| !p.is_empty()) {
        Some(path) => inside(game, path)?,
        None => game.to_path_buf(),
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
                let path = entry.path();
                let rel = path.strip_prefix(game).unwrap_or(&path);
                let rel = rel.to_string_lossy().replace('\\', "/");
                found.push((rel, path));
            }
        }
    }
    found.sort();
    Ok(found)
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

/// The last `most` bytes of `text`, to a whole character, and whether that
/// left any out.
fn end_of(text: &str, most: usize) -> (bool, &str) {
    let mut from = text.len().saturating_sub(most);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    (from > 0, &text[from..])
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

    fn all_output(&self) -> String {
        String::from_utf8_lossy(&fs::read(&self.log).unwrap_or_default()).into_owned()
    }

    /// The end of what it has written.
    fn output(&self) -> String {
        match end_of(self.all_output().trim(), MAX_OUTPUT) {
            (_, "") => NO_OUTPUT.into(),
            (false, all) => all.into(),
            (true, end) => format!("(start left out)\n{end}"),
        }
    }

    /// The last line it has written, or "none yet" when it has written none.
    fn last_line(&self) -> String {
        let all = self.all_output();
        all.trim().lines().next_back().unwrap_or("none yet").into()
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
    /// Sounds left out of replies.
    hidden: Vec<String>,
    /// Whether it was told to quit.
    quit: bool,
}

impl Game {
    fn open(
        exe: &Path,
        dir: &Path,
        env: &[(String, String)],
        hidden: Vec<String>,
    ) -> Result<Game, String> {
        let log = scratch("game", "log");
        let errors = File::options()
            .write(true)
            .create_new(true)
            .open(&log)
            .map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.arg("--agent-server")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors)
            .envs(env.iter().map(|(name, value)| (name, value)));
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
            hidden,
            quit: false,
            seen: 0,
        })
    }

    /// The game's answer, with what its log says about trouble: the new
    /// warnings and errors, or the end of it when the game is gone or silent.
    fn call(&mut self, tool: &str, args: &Value) -> Reply {
        self.quit |= tool == "quit_game";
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
            text.push_str(FROM_LOG);
            text.push_str(&lines.join("\n"));
        }
        reply
    }

    /// One call to the game. The outer error is the game not answering.
    fn ask(&mut self, tool: &str, args: &Value) -> Result<Reply, String> {
        self.next += 1;
        let args = if args.is_object() {
            args.clone()
        } else {
            json!({})
        };
        let ask = json!({ "jsonrpc": "2.0", "id": self.next, "method": "tools/call",
            "params": { "name": tool, "arguments": args } });
        if writeln!(self.input, "{ask}")
            .and_then(|()| self.input.flush())
            .is_err()
        {
            return Err(self.closed());
        }
        let until = Instant::now() + GAME_WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("The game stopped answering.".into())
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(self.closed()),
            };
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
            return Ok(if failed {
                Err(said)
            } else {
                Ok(without_sounds(said, &self.hidden))
            });
        }
    }

    /// Why a call got no answer: how the game ended.
    fn closed(&mut self) -> String {
        const AGAIN: &str = "Call playtest_start to open it again.";
        // Its pipe closes a moment before it is gone.
        let until = Instant::now() + Duration::from_secs(2);
        while !self.gone() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        match self.child.try_wait() {
            Ok(Some(status)) => format!("The game closed ({status}). {AGAIN}"),
            _ => format!("The game closed. {AGAIN}"),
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
            .run_job("a check", cmd, dir.path(), &Value::Null)
            .unwrap()
            .starts_with("cargo "));
        let mut cmd = Command::new("cargo");
        cmd.arg("no-such-command-here");
        assert!(s.run_job("a check", cmd, dir.path(), &Value::Null).is_err());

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
    fn a_search_names_the_file_and_line() {
        let (_dir, s) = server();
        let find = |text: &str| s.call("search_files", &json!({ "game": "cave", "text": text }));
        assert_eq!(find("TWO").unwrap(), "src/lib.rs:2: two\nsrc/lib.rs:3: two");
        assert_eq!(find("three").unwrap(), "Not found.");
        assert!(find("").is_err());
        let up = json!({ "game": "cave", "text": "secret", "path": ".." });
        assert!(s.call("search_files", &up).is_err());
    }

    /// The steps a call makes, against a game that answers with `answer`.
    fn take(args: Value, seconds: u64, answer: impl Fn(&str, &Value) -> Reply) -> Reply {
        let until = args["until"].as_str().map(str::to_lowercase);
        let end = Instant::now() + Duration::from_secs(seconds);
        run_steps(&steps(&args)?, until.as_deref(), end, answer)
    }

    #[test]
    fn steps_run_in_order_and_say_why_they_stopped() {
        let answer = |tool: &str, args: &Value| match (tool, args["key"].as_str()) {
            ("press", Some("enter")) => Ok("Round 2.".to_string()),
            ("press", None) => Err("key is required".to_string()),
            ("wait_for", _) => Ok("(not heard: \"x\")".to_string()),
            _ => Ok("Down.".to_string()),
        };
        let down = json!({ "tool": "press", "key": "down" });
        let enter = json!({ "tool": "playtest_press", "key": "enter" });
        assert_eq!(
            take(json!({ "steps": [down, enter] }), 60, answer).unwrap(),
            "[1] press down\nDown.\n[2] press enter\nRound 2."
        );
        let until = json!({ "steps": [down, enter], "repeat": 5, "until": "round 2" });
        let said = take(until, 60, answer).unwrap();
        assert!(
            said.ends_with("Stopped: heard it, at 2 of 10 steps."),
            "{said}"
        );
        let miss = json!({ "steps": [{ "tool": "wait_for", "text": "x" }, down] });
        let said = take(miss, 60, answer).unwrap();
        assert!(
            said.ends_with("Stopped: not heard, at 1 of 2 steps."),
            "{said}"
        );
        let said = take(json!({ "steps": [{ "tool": "press" }, down] }), 60, answer).unwrap_err();
        assert!(
            said.ends_with("Stopped: that failed, at 1 of 2 steps."),
            "{said}"
        );
        // Out of time, it still takes one step, so calling again gets on.
        let said = take(json!({ "steps": [down], "repeat": 3 }), 0, answer).unwrap();
        assert!(said.ends_with("after 1 of 3 steps."), "{said}");
    }

    #[test]
    fn until_is_what_the_game_said_not_what_it_logged() {
        let answer = |_: &str, _: &Value| Ok(format!("Step.{FROM_LOG}[t WARN a] the end is near"));
        let down = json!({ "tool": "press", "key": "down" });
        let args = json!({ "steps": [down], "repeat": 2, "until": "the end" });
        let said = take(args, 60, answer).unwrap();
        assert!(!said.contains("Stopped"), "{said}");
    }

    #[test]
    fn steps_that_cannot_run_are_refused_before_any_is_taken() {
        let never = |_: &str, _: &Value| -> Reply { panic!("a step was taken") };
        let down = json!({ "tool": "press", "key": "down" });
        for args in [
            json!({}),
            json!({ "steps": [] }),
            json!({ "steps": [down, { "key": "down" }] }),
            json!({ "steps": [down, { "tool": "quit_game" }] }),
            json!({ "steps": [down, { "tool": "write_file" }] }),
            json!({ "steps": [down], "repeat": MAX_STEPS + 1 }),
        ] {
            assert!(take(args.clone(), 60, never).is_err(), "{args}");
        }
    }

    #[test]
    fn hidden_sounds_leave_speech_and_other_sounds() {
        let hidden = words(&json!(["Music"]), "hide_sounds").unwrap();
        let hide = |heard: &str| without_sounds(heard.to_string(), &hidden);
        assert_eq!(
            hide("The music stops.\nsound: cave/music/bass (x3)\nsound: drip"),
            "The music stops.\nsound: drip"
        );
        assert_eq!(hide("sound: cave/music/bass"), "(silence)");
        assert_eq!(hide(""), "");
    }

    #[test]
    fn start_options_are_checked() {
        let env = variables(&json!({ "CAVE_DAY": "2026-10-31" })).unwrap();
        assert_eq!(env, [("CAVE_DAY".to_string(), "2026-10-31".to_string())]);
        for bad in [
            json!({ "A=B": "x" }),
            json!({ "": "x" }),
            json!({ "A": 1 }),
            json!([]),
        ] {
            assert!(variables(&bad).is_err(), "{bad}");
        }
        assert!(words(&json!("music"), "hide_sounds").is_err());
        assert_eq!(reply_wait(&json!({})).unwrap(), REPLY_WAIT);
        assert_eq!(reply_wait(&json!({ "wait": 90 })).unwrap().as_secs(), 90);
        assert_eq!(
            reply_wait(&json!({ "wait": 999_999 })).unwrap().as_secs(),
            MAX_REPLY_WAIT
        );
        assert!(reply_wait(&json!({ "wait": "long" })).is_err());
    }

    #[test]
    fn passed_tests_are_counted_by_program() {
        let output = "   Compiling cave v0.1.0\n     Running unittests src/lib.rs (target/debug/deps/cave-1f)\n\nrunning 2 tests\ntest a ... ok\ntest b ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored\n\n     Running tests/all.rs (target/debug/deps/all-2e)\ntest result: ok. 0 passed; 0 failed; 0 ignored\n   Doc-tests cave\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";
        assert_eq!(
            tests_passed(output),
            "Passed: 3.\n2 in unittests src/lib.rs (target/debug/deps/cave-1f)\n1 in Doc-tests cave"
        );
        assert!(tests_passed("test result: ok. 0 passed; 0 failed").starts_with("No tests ran."));
    }

    #[test]
    fn a_wrong_package_lists_the_right_ones() {
        let (dir, s) = server();
        let toml = "[package]\nname = \"cave-run\"\nversion = \"0.1.0\"\n[workspace]\n";
        fs::write(dir.path().join("games/cave/Cargo.toml"), toml).unwrap();
        let test = |package: &str| {
            let args = json!({ "game": "cave", "package": package, "wait": 0 });
            s.call("test_game", &args)
        };
        assert_eq!(
            test("mine").unwrap_err(),
            "No package mine. Packages: cave-run"
        );
        // Named as its test program is, it is found.
        assert!(!test("cave_run")
            .unwrap_or_else(|e| e)
            .starts_with("No package"));
        s.close();
    }

    /// A game that crashes says so, with the end of its log.
    #[cfg(unix)]
    #[test]
    fn a_game_that_closes_by_itself_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("game");
        fs::write(&exe, "#!/bin/sh\necho \"boom on $DAY\" >&2\nexit 3\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let env = [("DAY".to_string(), "Monday".to_string())];
        let mut game = Game::open(&exe, dir.path(), &env, Vec::new()).unwrap();
        let said = game.call("listen", &json!({})).unwrap_err();
        assert!(said.contains("exit status: 3"), "{said}");
        assert!(said.ends_with("boom on Monday"), "{said}");
        let log = game.log.clone();
        drop(game);
        assert!(!log.exists());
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
        let mut game = Game::open(&exe, dir.path(), &[], Vec::new()).unwrap();
        let err = game.call("listen", &json!({})).unwrap_err();
        assert!(err.contains("The game closed"), "{err}");
        assert!(err.contains("no sounds folder"), "{err}");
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
