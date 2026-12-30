//! The `hearken` command.
//!
//! `hearken play [game]` starts a game with one command. With Rust installed
//! it plays the latest source as a developer build (agent server and all):
//! it finds or clones the checkout, pulls, builds and starts it. Without
//! Rust, or with `--download`, it fetches the game's latest GitHub release
//! for this computer instead, so a player needs nothing but this command.
//!
//! `hearken release [game]` builds the zip players get: no agent server,
//! the game's files beside it, portable when the game says so.
//!
//! A game is named by its GitHub repository (`owner/name`, or its URL) or
//! by a folder on this computer; nothing about any game is built in. Inside
//! a game's own workspace the name can be left out.

mod ai_apps;
mod doctor;
mod ios;
mod ios_signing;
mod macos_app;
mod macos_sign;
mod mcp;
mod new;
mod prepare;
mod project;
mod qa;
mod release;
mod rules_module;
mod seal_key;
mod testflight;
mod update;
mod update_key;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use project::Project;

const USAGE: &str = "Usage: hearken new <name> [--template=menu|blank|multiplayer] [--title=TITLE]
       hearken play [game] [--download | --source] [--ios]
       hearken release [game] [--channel=NAME] [--notes=FILE] [--label=NAME]
       hearken release [game] --ios [--build=N] [--sign-identity=NAME]
                              [--profile=FILE] [--upload]
                              [--whats-new=TEXT | --whats-new-file=FILE]
                              [--groups=all|internal|NAME,...] [--locale=LOCALE]
       hearken release [game] --ios --simulator [--udid=UDID] [--no-launch]
       hearken ios-distribute [--check-notes] [--bundle-id=ID] [--version=X.Y.Z]
                              [--build=N] [--ipa=FILE]
                              [--whats-new=TEXT | --whats-new-file=FILE]
                              [--groups=all|internal|NAME,...] [--locale=LOCALE]
                              [--allow-empty-internal]
       hearken sign-macos <app|zip> [--output=FILE] [--no-notarize]
       hearken qa smoke [folder] [--config=FILE] [--binary=PATH] [--out=DIR]
                        [--no-audio] [--check-screen-names] [--check-voiceover]
       hearken qa screen-names [folder] [--trees=DIR,...] [--prefix-trees=DIR,...]
                               [--shared=NAME,...] [--list]
       hearken qa verify-recording <wav-or-log> [--min-rms=FLOAT] [--min-seconds=FLOAT]
                                   [--min-spoken=N] [--min-channels=N] [--no-audio]
       hearken seal-key [game] [--print]
       hearken update-key [game] [--print]
       hearken update [game]
       hearken doctor
       hearken mcp [folder] [--add]

new      makes a game in a new folder called <name> (lowercase, hyphens):
           menu (the default) has a title menu, settings, help and a
           practice room. Blank is one screen. Multiplayer turns on the
           shared world, radio, chat, friends and invitations. See
           MULTIPLAYER.md in the new game for the local two-player setup.
           HEARKEN_NEW_ENGINE_DIR selects a local engine checkout.
play       starts a game. With Rust installed it builds the latest source as a
           developer build; otherwise it downloads the latest release.
           --download and --source choose. --ios, on a Mac with Xcode,
           builds for the iPhone Simulator and starts it there.
release    builds the zip players get, without the agent server, into dist/,
           and the rules module for verified runs when the game names one.
           A game with update = true also gets a signed update manifest
           for --channel (stable unless named), with --notes as its notes.
           --label adds NAME to the file names, after the platform, so
           copies of one version built for several channels can share a
           GitHub release.
           --ios builds the iPhone and iPad app instead, on a Mac with
           Xcode: dist/<game>-<version>-ios.ipa, signed with
           --sign-identity (or IOS_SIGN_IDENTITY) and the provisioning
           profile in --profile (or IOS_PROVISIONING_PROFILE). With an App
           Store Connect API key in ASC_KEY_ID, ASC_ISSUER_ID and ASC_KEY_P8
           the profile and the next build number are found for you, and
           --upload sends the build to App Store Connect for TestFlight.
           --build sets the build number. With no identity the app is
           signed ad hoc, for a sideloading tool to sign again.
           --ios --simulator builds for the Simulator, installs the app on
           the booted one (or --udid) and starts it; --no-launch only
           installs.
seal-key   shows where a game's seal key is kept and its ID; --print shows
           the key itself, for a CI secret.
update-key shows where a game's update key is kept and its public half;
           --print shows the secret, for a CI secret.
update     moves the game to the latest Hearken: every Hearken pin in its
           Cargo.toml files and Cargo.lock. hearken play says when a game
           is behind but never moves the pin itself.
doctor     checks that this computer has what building a game from source
           needs, and says how to get what is missing.
mcp        lets an AI app make, test, play and release games in a folder
           (Hearken Games in your home folder unless named). The app starts
           this itself; --add adds it to the AI apps on this computer. See
           the README.

play and release build for this computer only: Windows on Windows, macOS
on a Mac, Linux on Linux. --windows, --macos or --linux may name it, and
--ios builds for iPhone and iPad (on a Mac). A game's prepare step, when its
Cargo.toml names one, runs before each build.

A game is its GitHub repository, as owner/name or its URL, or a folder on
this computer. Inside a game's own folder it can be left out.";

/// What a build is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Windows,
    Macos,
    Linux,
    Ios,
}

impl Platform {
    /// The computer this runs on.
    fn host() -> Platform {
        match std::env::consts::OS {
            "windows" => Platform::Windows,
            "macos" => Platform::Macos,
            _ => Platform::Linux,
        }
    }

    /// The flag that names it, without its dashes, as a prepare step is
    /// told it in `HEARKEN_TARGET`.
    fn name(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Macos => "macos",
            Platform::Linux => "linux",
            Platform::Ios => "ios",
        }
    }

    /// How people call it.
    fn title(self) -> &'static str {
        match self {
            Platform::Windows => "Windows",
            Platform::Macos => "macOS",
            Platform::Linux => "Linux",
            Platform::Ios => "iPhone and iPad",
        }
    }

    fn from_flag(flag: &str) -> Option<Platform> {
        [
            Platform::Windows,
            Platform::Macos,
            Platform::Linux,
            Platform::Ios,
        ]
        .into_iter()
        .find(|p| flag.strip_prefix("--") == Some(p.name()))
    }
}

/// The platform `flags` name (this computer when none does) and the flags
/// left. `--ios` stays in the flags, as `hearken release --ios` reads its
/// own. Naming two, or a computer this is not, is refused with one line.
fn split_platform<'a>(flags: &[&'a str]) -> Result<(Platform, Vec<&'a str>), String> {
    let host = Platform::host();
    let named: Vec<Platform> = flags
        .iter()
        .filter_map(|f| Platform::from_flag(f))
        .collect();
    let platform = match named.as_slice() {
        [] => host,
        [one] => *one,
        _ => return Err("Name one platform to build for.".into()),
    };
    if platform != host && platform != Platform::Ios {
        return Err(format!(
            "This computer runs {}, so hearken builds for {}. A {} build is made on {}.",
            host.title(),
            host.title(),
            platform.title(),
            match platform {
                Platform::Windows => "a Windows PC",
                Platform::Macos => "a Mac",
                _ => "a Linux computer",
            }
        ));
    }
    let rest = flags
        .iter()
        .copied()
        .filter(|f| f == &"--ios" || Platform::from_flag(f).is_none())
        .collect();
    Ok((platform, rest))
}

/// Where a game comes from.
#[derive(Debug, PartialEq)]
enum Game {
    /// A game's workspace, or any folder inside it, on this computer.
    Folder(PathBuf),
    /// A GitHub repository, `owner/name`.
    Repo(String),
}

impl Game {
    /// A folder that exists, else a GitHub repository as `owner/name`,
    /// `github.com/owner/name` or its URL.
    fn parse(arg: &str) -> Result<Game, String> {
        let path = Path::new(arg);
        if path.is_dir() {
            return Ok(Game::Folder(path.to_path_buf()));
        }
        let repo = arg
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("github.com/")
            .trim_end_matches('/')
            .trim_end_matches(".git");
        match repo.split('/').collect::<Vec<_>>().as_slice() {
            [owner, name]
                if !owner.is_empty() && !name.is_empty() && !repo.contains(char::is_whitespace) =>
            {
                Ok(Game::Repo(format!("{owner}/{name}")))
            }
            _ => Err(format!(
                "{arg} is neither a folder here nor a GitHub repository (owner/name)."
            )),
        }
    }
}

/// The repository's own name: `name` in `owner/name`.
fn repo_name(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (names, flags): (Vec<&str>, Vec<&str>) =
        words.iter().skip(1).partition(|w| !w.starts_with("--"));
    let game = names.first().map(|n| Game::parse(n)).transpose();
    let platform = match words.first().copied() {
        Some("play" | "release") => split_platform(&flags),
        _ => Ok((Platform::host(), flags.clone())),
    };
    let (platform, flags) = match platform {
        Ok(found) => found,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let result = match (words.first().copied(), names.len(), game) {
        (Some("play" | "release" | "seal-key" | "update-key" | "update"), _, Err(e)) => Err(e),
        (Some("play"), 0 | 1, Ok(game)) if platform == Platform::Ios => match flags[..] {
            ["--ios"] => {
                let options = ios::Options {
                    simulator: true,
                    ..ios::Options::default()
                };
                release_ios(game, &options)
            }
            _ => Err(USAGE.to_string()),
        },
        (Some("play"), 0 | 1, Ok(game)) => play(game, &flags),
        (Some("release"), 0 | 1, Ok(game)) if platform == Platform::Ios => {
            match ios_options(&flags) {
                Ok(options) => release_ios(game, &options),
                Err(err) => Err(err),
            }
        }
        (Some("ios-distribute"), 0, _) => match ios_distribute_options(&flags) {
            Ok(options) => testflight::run_distribute(&options),
            Err(err) => Err(err),
        },
        (Some("sign-macos"), 1, _) => match sign_macos_options(names[0], &flags) {
            Ok(options) => macos_sign::run_sign_macos(&options),
            Err(err) => Err(err),
        },
        (Some("qa"), _, _) => qa::run(&names, &flags),
        (Some("release"), 0 | 1, Ok(game)) => match release_options(&flags) {
            Some(options) => release_game(game, &options),
            None => Err(USAGE.to_string()),
        },
        (Some("seal-key"), 0 | 1, Ok(game)) if matches!(flags[..], [] | ["--print"]) => {
            show_seal_key(game, !flags.is_empty())
        }
        (Some("update-key"), 0 | 1, Ok(game)) if matches!(flags[..], [] | ["--print"]) => {
            show_update_key(game, !flags.is_empty())
        }
        (Some("update"), 0 | 1, Ok(game)) if flags.is_empty() => {
            project_for(game).and_then(|project| update::run(&project.dir))
        }
        (Some("doctor"), 0, _) if flags.is_empty() => doctor::run(),
        // The folder need not exist yet, and is no game itself.
        (Some("mcp"), 0 | 1, _) if flags.is_empty() => mcp::run(names.first().copied()),
        (Some("mcp"), 0 | 1, _) if flags[..] == ["--add"] => ai_apps::add(names.first().copied()),
        // A new game's name is neither a folder nor a repository yet.
        (Some("new"), 1, _) => new::run(names[0], &flags),
        (Some("--version" | "-V"), 0, _) => {
            println!("hearken {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// `hearken play <folder> --playtest`: a debug build with the agent server,
/// for `hearken mcp` to start itself.
fn build_playtest(dir: &Path) -> Result<(), String> {
    let project = Project::load(dir, None)?;
    project.prepare("play", Platform::host().name())?;
    let exe = project.build_playtest()?;
    println!("{}{}", mcp::PLAYTEST_BUILT, exe.display());
    Ok(())
}

fn play(game: Option<Game>, flags: &[&str]) -> Result<(), String> {
    if let (Some(Game::Folder(dir)), ["--playtest"]) = (&game, flags) {
        return build_playtest(dir);
    }
    let from_source = match flags {
        [] => {
            !matches!(game, Some(Game::Repo(_))) || run_ok(Command::new("cargo").arg("--version"))
        }
        ["--source"] => true,
        ["--download"] => false,
        _ => return Err(USAGE.to_string()),
    };
    let (dir, exe, title) = match (game, from_source) {
        (Some(Game::Repo(repo)), false) => {
            let (dir, exe) = download(&repo)?;
            (dir, exe, repo_name(&repo).to_string())
        }
        (_, false) => return Err("Name the game's repository (owner/name) to download it.".into()),
        (None, true) => {
            // The game being worked on here: built as it is, no pull.
            let project = Project::load(Path::new("."), None)?;
            update::note(&project.dir);
            project.prepare("play", Platform::host().name())?;
            project.build(true)?;
            (project.dir.clone(), project.exe(), project.package)
        }
        (Some(Game::Folder(dir)), true) => {
            let project = Project::load(&dir, None)?;
            update::note(&project.dir);
            project.prepare("play", Platform::host().name())?;
            project.build(true)?;
            (project.dir.clone(), project.exe(), project.package)
        }
        (Some(Game::Repo(repo)), true) => {
            let dir = checkout(&repo, true)?;
            let project = Project::load(&dir, None)?;
            update::note(&project.dir);
            project.prepare("play", Platform::host().name())?;
            project.build(true)?;
            (dir, project.exe(), project.package)
        }
    };
    // Started from its own folder so the game finds its sounds and data, and
    // cut loose from this terminal so the prompt comes straight back.
    Command::new(&exe)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))?;
    println!("{title} is starting.");
    Ok(())
}

/// `--channel=NAME`, `--notes=FILE` and `--label=NAME`, each at most once; `None` for
/// anything else.
fn release_options(flags: &[&str]) -> Option<release::Options> {
    let mut options = release::Options::default();
    let (mut channel, mut notes, mut label) = (None, None, None);
    for flag in flags {
        let (slot, value) = match flag.split_once('=') {
            Some(("--channel", value)) => (&mut channel, value),
            Some(("--notes", value)) => (&mut notes, value),
            Some(("--label", value)) => (&mut label, value),
            _ => return None,
        };
        if slot.is_some() || value.is_empty() {
            return None;
        }
        *slot = Some(value.to_string());
    }
    if let Some(channel) = channel {
        options.channel = channel;
    }
    options.notes = notes.map(PathBuf::from);
    options.label = label;
    Some(options)
}

/// The flags of `hearken release --ios`, each at most once.
fn ios_options(flags: &[&str]) -> Result<ios::Options, String> {
    let mut options = ios::Options::default();
    let mut seen = Vec::new();
    for flag in flags {
        let (name, value) = match flag.split_once('=') {
            Some((name, value)) if !value.is_empty() => (name, Some(value.to_string())),
            Some(_) => return Err(USAGE.to_string()),
            None => (*flag, None),
        };
        if seen.contains(&name) {
            return Err(USAGE.to_string());
        }
        seen.push(name);
        match (name, value) {
            ("--ios", None) => {}
            ("--simulator", None) => options.simulator = true,
            ("--upload", None) => options.upload = true,
            ("--no-launch", None) => options.no_launch = true,
            ("--udid", Some(value)) => options.udid = Some(value),
            ("--build", Some(value)) => options.build = Some(value),
            ("--sign-identity", Some(value)) => options.identity = Some(value),
            ("--profile", Some(value)) => options.profile = Some(PathBuf::from(value)),
            ("--whats-new", Some(value)) => options.whats_new = Some(value),
            ("--whats-new-file", Some(value)) => {
                options.whats_new_file = Some(PathBuf::from(value))
            }
            ("--locale", Some(value)) => options.locale = Some(value),
            ("--groups", Some(value)) => {
                options.groups = Some(testflight::GroupSelection::parse(&value)?);
            }
            _ => return Err(USAGE.to_string()),
        }
    }
    Ok(options)
}

/// The flags of `hearken ios-distribute`, each at most once.
fn sign_macos_options(
    target: &str,
    flags: &[&str],
) -> Result<macos_sign::SignMacosOptions, String> {
    let mut options = macos_sign::SignMacosOptions {
        target: PathBuf::from(target),
        ..macos_sign::SignMacosOptions::default()
    };
    for &flag in flags {
        if flag == "--no-notarize" {
            if options.no_notarize {
                return Err("--no-notarize was passed twice.".into());
            }
            options.no_notarize = true;
        } else if let Some(value) = flag.strip_prefix("--output=") {
            if value.is_empty() {
                return Err("--output= needs a file path.".into());
            }
            if options.output.is_some() {
                return Err("--output= was passed twice.".into());
            }
            options.output = Some(PathBuf::from(value));
        } else {
            return Err(format!("Unknown flag for sign-macos: {flag}."));
        }
    }
    Ok(options)
}

fn ios_distribute_options(flags: &[&str]) -> Result<testflight::DistributeOptions, String> {
    let mut options = testflight::DistributeOptions::default();
    let mut seen = Vec::new();
    for flag in flags {
        let (name, value) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (*flag, None),
        };
        if seen.contains(&name) {
            return Err(USAGE.to_string());
        }
        seen.push(name);
        match (name, value) {
            ("--check-notes", None) => options.check_notes = true,
            ("--allow-empty-internal", None) => options.allow_empty_internal = true,
            ("--bundle-id", Some(value)) if !value.is_empty() => options.bundle_id = Some(value),
            ("--version", Some(value)) if !value.is_empty() => options.version = Some(value),
            ("--build", Some(value)) if !value.is_empty() => options.build = Some(value),
            ("--whats-new", Some(value)) => options.whats_new = Some(value),
            ("--whats-new-file", Some(value)) if !value.is_empty() => {
                options.whats_new_file = Some(PathBuf::from(value));
            }
            ("--locale", Some(value)) if !value.is_empty() => options.locale = Some(value),
            ("--groups", Some(value)) => {
                options.groups = Some(testflight::GroupSelection::parse(&value)?);
            }
            ("--ipa", Some(value)) if !value.is_empty() => {
                options.ipa = Some(PathBuf::from(value));
            }
            _ => return Err(USAGE.to_string()),
        }
    }
    Ok(options)
}

fn release_ios(game: Option<Game>, options: &ios::Options) -> Result<(), String> {
    let project = project_for(game)?;
    project.prepare("release", Platform::Ios.name())?;
    let made = ios::release(&project, options)?;
    println!("Made {}", made.display());
    Ok(())
}

/// The game a command that does not play it is about. A release builds
/// exactly what is checked out: no pull.
fn project_for(game: Option<Game>) -> Result<Project, String> {
    match game {
        Some(Game::Repo(repo)) => Project::load(&checkout(&repo, false)?, None),
        Some(Game::Folder(dir)) => Project::load(&dir, None),
        None => Project::load(Path::new("."), None),
    }
}

fn release_game(game: Option<Game>, options: &release::Options) -> Result<(), String> {
    let project = project_for(game)?;
    project.prepare("release", Platform::host().name())?;
    let archive = release::release(&project, options)?;
    println!("Packed {}", archive.display());
    Ok(())
}

fn show_seal_key(game: Option<Game>, print: bool) -> Result<(), String> {
    seal_key::command(&project_for(game)?, print)
}

fn show_update_key(game: Option<Game>, print: bool) -> Result<(), String> {
    update_key::command(&project_for(game)?, print)
}

/// The repository's checkout: the one holding the current folder, or else
/// a folder named after it in the home folder, cloned if missing. `pull`
/// brings it up to date first.
fn checkout(repo: &str, pull: bool) -> Result<PathBuf, String> {
    let name = repo_name(repo);
    let dir = match checkout_here(repo) {
        Some(dir) => dir,
        None => {
            let home = dirs::home_dir().ok_or("Could not find your home folder.")?;
            let dir = home.join(name);
            if !dir.exists() {
                println!("Getting {name} into {}...", dir.display());
                let url = format!("https://github.com/{repo}.git");
                if !run_ok(Command::new("git").arg("clone").arg(&url).arg(&dir)) {
                    return Err(format!("Could not clone {url}."));
                }
            }
            dir
        }
    };
    if pull {
        println!("Getting the latest {name}...");
        if !run_ok(
            Command::new("git")
                .args(["pull", "--ff-only"])
                .current_dir(&dir),
        ) {
            println!("Could not pull, so building the copy already here.");
        }
    }
    Ok(dir)
}

/// The git checkout holding the current folder, when it is `repo`'s.
fn checkout_here(repo: &str) -> Option<PathBuf> {
    let out = |args: &[&str]| {
        let o = Command::new("git").args(args).output().ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let remote = out(&["remote", "get-url", "origin"])?.to_lowercase();
    let matches = remote
        .trim_end_matches(".git")
        .ends_with(&repo.to_lowercase());
    matches.then(|| out(&["rev-parse", "--show-toplevel"]).map(PathBuf::from))?
}

/// Downloads and unpacks the latest release, once per version.
fn download(repo: &str) -> Result<(PathBuf, PathBuf), String> {
    let name = repo_name(repo);
    let api = format!("https://api.github.com/repos/{repo}/releases/latest");
    let release: serde_json::Value = ureq::get(&api)
        .set("User-Agent", "hearken-cli")
        .call()
        .map_err(|e| format!("{repo} has no release to download ({e})."))?
        .into_json()
        .map_err(|e| format!("Could not read the release list: {e}"))?;
    let tag = release["tag_name"].as_str().unwrap_or("latest");
    let assets: Vec<(&str, &str)> = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["name"].as_str()?, a["browser_download_url"].as_str()?)))
        .collect();
    let names: Vec<&str> = assets.iter().map(|(n, _)| *n).collect();
    let pick = pick_asset(&names, std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| format!("{name} {tag} has no download for this computer."))?;
    let (asset, url) = assets[pick];

    let base = dirs::data_local_dir().ok_or("Could not find your data folder.")?;
    let owner = repo.split('/').next().unwrap_or(name);
    let dir = base
        .join("hearken")
        .join("games")
        .join(owner)
        .join(name)
        .join(tag);
    if !dir.exists() {
        println!("Downloading {name} {tag}...");
        let partial = dir.with_extension("partial");
        let _ = std::fs::remove_dir_all(&partial);
        std::fs::create_dir_all(&partial).map_err(|e| e.to_string())?;
        let archive = partial.join(asset);
        let mut body = ureq::get(url)
            .set("User-Agent", "hearken-cli")
            .call()
            .map_err(|e| format!("The download failed: {e}"))?
            .into_reader();
        let mut file = std::fs::File::create(&archive).map_err(|e| e.to_string())?;
        std::io::copy(&mut body, &mut file).map_err(|e| format!("The download failed: {e}"))?;
        drop(file);
        // tar unpacks both .zip (Windows' bsdtar) and .tar.gz.
        if !run_ok(
            Command::new("tar")
                .arg("-xf")
                .arg(&archive)
                .current_dir(&partial),
        ) {
            return Err(format!("Could not unpack {asset}."));
        }
        let _ = std::fs::remove_file(&archive);
        std::fs::rename(&partial, &dir).map_err(|e| e.to_string())?;
    }
    let found = programs(&dir);
    let file_names: Vec<String> = found
        .iter()
        .map(|p| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let i = pick_program(&file_names, name).map_err(|e| format!("{asset}: {e}"))?;
    let exe = found[i].clone();
    let exe_dir = exe.parent().unwrap_or(&dir).to_path_buf();
    Ok((exe_dir, exe))
}

/// The release file for this OS and architecture. Linux takes a `.tar.gz`,
/// Windows and macOS a `.zip`, named for the OS (`linux`, `windows`/`win64`,
/// `macos`/`mac`/`osx`/`darwin`). Among those, in order: one built for this
/// processor; on a Mac a `universal` one; one that names no processor, as
/// Freight Fate's `windows-portable` and `macos` do, taken as x64; and on an
/// Arm Windows PC or Mac, which run x64 programs, an x64 one.
fn pick_asset(names: &[&str], os: &str, arch: &str) -> Option<usize> {
    let (ext, os_words): (&str, &[&str]) = match os {
        "linux" => (".tar.gz", &["linux"]),
        "windows" => (".zip", &["windows", "win64", "win"]),
        "macos" => (".zip", &["macos", "mac", "osx", "darwin"]),
        _ => return None,
    };
    let runs_x64 = arch == "x86_64" || (arch == "aarch64" && os != "linux");
    let rank = |name: &str| -> Option<u8> {
        let name = name.to_lowercase();
        let words: Vec<&str> = name
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .collect();
        if !name.ends_with(ext) || !words.iter().any(|w| os_words.contains(w)) {
            return None;
        }
        let built_for = words.iter().find_map(|w| match *w {
            "x64" | "x86_64" | "amd64" => Some("x86_64"),
            "arm64" | "aarch64" => Some("aarch64"),
            "x86" | "i386" | "i686" => Some("x86"),
            "universal" => Some("universal"),
            _ => None,
        });
        match built_for {
            Some(a) if a == arch => Some(0),
            Some("universal") if os == "macos" => Some(1),
            None if runs_x64 => Some(2),
            Some("x86_64") if runs_x64 => Some(3),
            _ => None,
        }
    };
    names
        .iter()
        .enumerate()
        // At the same rank the shortest name wins: a release can hold
        // labeled copies for other channels beside its own
        // (`hearken release --label`), and the plain one is for everyone.
        .filter_map(|(i, n)| Some((rank(n)?, n.len(), i)))
        .min()
        .map(|(_, _, i)| i)
}

/// The programs in an unpacked release, from the shallowest folder that
/// holds any.
fn programs(dir: &Path) -> Vec<PathBuf> {
    let mut level = vec![dir.to_path_buf()];
    while !level.is_empty() {
        let mut found = Vec::new();
        let mut deeper = Vec::new();
        for d in level {
            for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    deeper.push(path);
                } else if is_program(&path) {
                    found.push(path);
                }
            }
        }
        if !found.is_empty() {
            return found;
        }
        level = deeper;
    }
    Vec::new()
}

#[cfg(windows)]
fn is_program(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

#[cfg(not(windows))]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.extension().is_none()
        && std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// The game's program among a release's programs: the only one, or the one
/// named like the repository (`freight-fate` finds `FreightFate.exe`).
fn pick_program(names: &[String], repo: &str) -> Result<usize, String> {
    let squash = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_lowercase()
    };
    match names {
        [] => return Err("it holds no program to run.".into()),
        [_] => return Ok(0),
        _ => {}
    }
    let want = squash(repo);
    let stem = |n: &str| squash(n.rsplit_once('.').map_or(n, |(s, _)| s));
    names.iter().position(|n| stem(n) == want).ok_or_else(|| {
        format!(
            "it holds several programs ({}) and none is named like {repo}.",
            names.join(", ")
        )
    })
}

fn run_ok(cmd: &mut Command) -> bool {
    cmd.status().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREIGHT_FATE: &[&str] = &[
        "checksums.txt",
        "FreightFate-v1.9.4.2-linux-aarch64.AppImage",
        "FreightFate-v1.9.4.2-linux-arm64.tar.gz",
        "FreightFate-v1.9.4.2-linux-x64.tar.gz",
        "FreightFate-v1.9.4.2-macos-arm64.zip",
        "FreightFate-v1.9.4.2-macos.zip",
        "FreightFate-v1.9.4.2-windows-portable.zip",
    ];

    #[test]
    fn picks_the_archive_for_each_platform() {
        let pick = |os, arch| pick_asset(FREIGHT_FATE, os, arch).map(|i| FREIGHT_FATE[i]);
        assert_eq!(
            pick("windows", "x86_64"),
            Some("FreightFate-v1.9.4.2-windows-portable.zip")
        );
        assert_eq!(
            pick("linux", "x86_64"),
            Some("FreightFate-v1.9.4.2-linux-x64.tar.gz")
        );
        assert_eq!(
            pick("linux", "aarch64"),
            Some("FreightFate-v1.9.4.2-linux-arm64.tar.gz")
        );
        assert_eq!(
            pick("macos", "aarch64"),
            Some("FreightFate-v1.9.4.2-macos-arm64.zip")
        );
        assert_eq!(
            pick("macos", "x86_64"),
            Some("FreightFate-v1.9.4.2-macos.zip")
        );
        assert_eq!(pick("freebsd", "x86_64"), None);
    }

    #[test]
    fn picks_a_hearken_release() {
        let names = &[
            "wickets-0.2.0-windows-x64.zip",
            "wickets-0.2.0-linux-x64.tar.gz",
        ];
        assert_eq!(pick_asset(names, "windows", "x86_64"), Some(0));
        assert_eq!(pick_asset(names, "linux", "x86_64"), Some(1));
        assert_eq!(pick_asset(names, "linux", "aarch64"), None);
    }

    #[test]
    fn picks_the_plain_copy_over_labeled_ones() {
        // Listed in name order, so the labeled copies come first.
        let names = &[
            "wickets-1.9.0-windows-x64-for-alpha.zip",
            "wickets-1.9.0-windows-x64-for-beta.zip",
            "wickets-1.9.0-windows-x64.zip",
        ];
        assert_eq!(pick_asset(names, "windows", "x86_64"), Some(2));
    }

    #[test]
    fn picks_this_processor_before_another() {
        // Listed in name order, so arm64 comes first.
        let names = &[
            "game-1.0.0-windows-arm64.zip",
            "game-1.0.0-windows-x64.zip",
            "game-1.0.0-macos-arm64.zip",
            "game-1.0.0-macos.zip",
            "game-1.0.0-linux-arm64.tar.gz",
            "game-1.0.0-linux-x64.tar.gz",
        ];
        assert_eq!(pick_asset(names, "windows", "x86_64"), Some(1));
        assert_eq!(pick_asset(names, "windows", "aarch64"), Some(0));
        assert_eq!(pick_asset(names, "linux", "aarch64"), Some(4));
    }

    #[test]
    fn an_arm_windows_pc_or_mac_falls_back_to_x64() {
        let names = &[
            "game-windows-x64.zip",
            "game-macos.zip",
            "game-linux-x64.tar.gz",
        ];
        assert_eq!(pick_asset(names, "windows", "aarch64"), Some(0));
        assert_eq!(pick_asset(names, "macos", "aarch64"), Some(1));
        // Linux on Arm does not run x64 programs.
        assert_eq!(pick_asset(names, "linux", "aarch64"), None);
    }

    #[test]
    fn a_universal_mac_build_suits_either_mac() {
        let names = &["game-macos-universal.zip", "game-windows-x64.zip"];
        assert_eq!(pick_asset(names, "macos", "aarch64"), Some(0));
        assert_eq!(pick_asset(names, "macos", "x86_64"), Some(0));
    }

    #[test]
    fn a_game_is_a_repository_in_any_spelling() {
        for arg in [
            "orinks-games/echo-parlor",
            "github.com/orinks-games/echo-parlor",
            "https://github.com/orinks-games/echo-parlor.git",
            "https://github.com/orinks-games/echo-parlor/",
        ] {
            assert_eq!(
                Game::parse(arg),
                Ok(Game::Repo("orinks-games/echo-parlor".into())),
                "{arg}"
            );
        }
        assert!(
            Game::parse("echo-parlor").is_err(),
            "a bare name is not enough"
        );
        assert!(Game::parse("a/b/c").is_err());
        assert!(Game::parse("owner/my game").is_err());
    }

    #[test]
    fn release_takes_a_channel_and_notes() {
        assert_eq!(release_options(&[]), Some(release::Options::default()));
        let options = release_options(&["--channel=beta", "--notes=NOTES.md"]).unwrap();
        assert_eq!(options.channel, "beta");
        assert_eq!(options.notes, Some(PathBuf::from("NOTES.md")));
        assert_eq!(release_options(&["--channel=a", "--channel=b"]), None);
        assert_eq!(release_options(&["--notes="]), None);
        assert_eq!(release_options(&["--print"]), None);
        let labeled = release_options(&["--channel=alpha", "--label=for-alpha"]).unwrap();
        assert_eq!(labeled.label.as_deref(), Some("for-alpha"));
        assert_eq!(release_options(&["--label="]), None);
    }

    #[test]
    fn release_for_ios_takes_its_own_flags() {
        let options = ios_options(&[
            "--ios",
            "--build=42",
            "--sign-identity=ABC",
            "--upload",
            "--whats-new=Try the new harbor route.",
            "--groups=all",
            "--locale=en-US",
        ])
        .unwrap();
        assert_eq!(options.build.as_deref(), Some("42"));
        assert_eq!(options.identity.as_deref(), Some("ABC"));
        assert!(options.upload && !options.simulator);
        assert_eq!(
            options.whats_new.as_deref(),
            Some("Try the new harbor route.")
        );
        assert_eq!(options.groups, Some(testflight::GroupSelection::All));
        assert_eq!(options.locale.as_deref(), Some("en-US"));
        let sim = ios_options(&["--ios", "--simulator", "--udid=X", "--no-launch"]).unwrap();
        assert!(sim.simulator && sim.no_launch);
        assert_eq!(sim.udid.as_deref(), Some("X"));
        assert!(ios_options(&["--ios", "--channel=beta"]).is_err());
        assert!(ios_options(&["--ios", "--build="]).is_err());
        assert!(ios_options(&["--ios", "--upload", "--upload"]).is_err());
        // Without --ios the release is the desktop one, flags unchanged.
        assert_eq!(release_options(&["--simulator"]), None);
    }

    #[test]
    fn ios_distribute_takes_its_own_flags() {
        let check =
            ios_distribute_options(&["--check-notes", "--whats-new=Try the new harbor route."])
                .unwrap();
        assert!(check.check_notes);
        assert_eq!(
            check.whats_new.as_deref(),
            Some("Try the new harbor route.")
        );
        let dist = ios_distribute_options(&[
            "--bundle-id=net.orinks.wickets",
            "--build=17",
            "--whats-new-file=notes.txt",
            "--groups=Friends,Beta",
            "--locale=en-US",
        ])
        .unwrap();
        assert_eq!(dist.bundle_id.as_deref(), Some("net.orinks.wickets"));
        assert_eq!(dist.build.as_deref(), Some("17"));
        assert_eq!(dist.whats_new_file, Some(PathBuf::from("notes.txt")));
        assert_eq!(
            dist.groups,
            Some(testflight::GroupSelection::Named(vec![
                "Friends".into(),
                "Beta".into()
            ]))
        );
        assert!(ios_distribute_options(&["--unknown"]).is_err());
        assert!(ios_distribute_options(&["--build=1", "--build=2"]).is_err());
    }

    #[test]
    fn sign_macos_parses_its_flags() {
        let basic = sign_macos_options("dist/game-macos.zip", &[]).unwrap();
        assert_eq!(basic.target, PathBuf::from("dist/game-macos.zip"));
        assert_eq!(basic.output, None);
        assert!(!basic.no_notarize);

        let full = sign_macos_options(
            "dist/Game.app",
            &["--output=dist/Game-signed.zip", "--no-notarize"],
        )
        .unwrap();
        assert_eq!(full.target, PathBuf::from("dist/Game.app"));
        assert_eq!(full.output, Some(PathBuf::from("dist/Game-signed.zip")));
        assert!(full.no_notarize);

        assert!(sign_macos_options("Game.app", &["--output="]).is_err());
        assert!(sign_macos_options("Game.app", &["--no-notarize", "--no-notarize"]).is_err());
        assert!(sign_macos_options("Game.app", &["--unknown"]).is_err());
    }

    #[test]
    fn builds_for_this_computer_unless_told_ios() {
        let host = Platform::host();
        let own = format!("--{}", host.name());
        assert_eq!(split_platform(&[]), Ok((host, vec![])));
        assert_eq!(
            split_platform(&[own.as_str(), "--channel=beta"]),
            Ok((host, vec!["--channel=beta"]))
        );
        assert_eq!(
            split_platform(&["--ios", "--upload"]),
            Ok((Platform::Ios, vec!["--ios", "--upload"]))
        );
        let other = if host == Platform::Windows {
            "--macos"
        } else {
            "--windows"
        };
        let err = split_platform(&[other]).unwrap_err();
        assert!(err.contains(host.title()), "{err}");
        assert!(split_platform(&["--ios", own.as_str()]).is_err());
    }

    #[test]
    fn a_game_can_be_a_folder() {
        let dir = std::env::temp_dir();
        assert_eq!(Game::parse(dir.to_str().unwrap()), Ok(Game::Folder(dir)));
    }

    #[test]
    fn the_program_is_the_only_one_or_the_one_named_like_the_repo() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_program(&names(&["wickets.exe"]), "echo-parlor"), Ok(0));
        assert_eq!(
            pick_program(&names(&["updater.exe", "FreightFate.exe"]), "freight-fate"),
            Ok(1)
        );
        assert!(pick_program(&names(&["a.exe", "b.exe"]), "game").is_err());
        assert!(pick_program(&[], "game").is_err());
    }
}
