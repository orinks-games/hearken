//! Boot a game: data folder, log, single instance, window, settings,
//! speech, then the loop.

use std::time::Duration;

#[cfg(feature = "kira")]
use hearken_audio::KiraBackend;
use hearken_audio::{Audio, Backend, SilentBackend};
use hearken_speech::{SpeechEnv, SpeechSink, ThreadedSpeech};

use crate::app::App;
use crate::controller::ControllerManager;
use crate::ctx::Ctx;
use crate::game::Game;
use crate::paths::Paths;
use crate::sdl_shell::SdlShell;
use crate::settings::Settings;
use crate::single_instance::{mutex_name, SingleInstanceGuard};
use crate::state::State;

/// What a second copy says before it closes.
pub fn already_running_line<G: Game>() -> String {
    format!("{} is already running.", G::TITLE)
}

fn start_speech<G: Game>() -> ThreadedSpeech {
    ThreadedSpeech::spawn(SpeechEnv::with_prefix(G::ENV_PREFIX))
}

// Give each local playtester a separate profile and a window they can
// identify in the task switcher. Never use this in a sealed or retail game.
fn playtest_profile<G: Game>() -> Option<String> {
    if !cfg!(all(debug_assertions, feature = "live")) || hearken_seal::build_key().is_some() {
        return None;
    }
    std::env::var(format!("{}_TEST_PROFILE", G::ENV_PREFIX))
        .ok()
        .filter(|name| {
            (1..=24).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_alphanumeric())
        })
}

/// Say `line` to a player the game is about to leave with nothing else,
/// then exit with `code`. The line is flushed to the voice, bounded, and
/// given time to be spoken before speech shuts down, which would otherwise
/// skip it.
fn say_and_exit<G: Game>(line: &str, code: i32) -> i32 {
    let mut speech = start_speech::<G>();
    speech.say(line, true);
    if !speech.flush(Duration::from_secs(3)) {
        log::warn!("speech did not take the last line in time");
    }
    // A software voice is still reading it.
    std::thread::sleep(Duration::from_millis(1500));
    speech.shutdown();
    code
}

/// Chooses the backend `run` opens: the silent backend when the game or the
/// player asked for it, else the game's own backend, else the engine's
/// default. Runs entirely off the game loop, on `Audio::deferred`'s opener
/// thread.
fn open_backend<G: Game>() -> Result<Box<dyn Backend>, String> {
    let game_var = format!("{}_AUDIO_BACKEND", G::ENV_PREFIX);
    let requested = std::env::var(&game_var)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var("HEARKEN_AUDIO_BACKEND")
                .ok()
                .filter(|v| !v.trim().is_empty())
        });
    if requested
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("offline"))
    {
        return offline_backend();
    }
    let forced_silent = requested
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("silent"));
    let dummy_driver = std::env::var("SDL_AUDIODRIVER").is_ok_and(|v| v == "dummy");
    if forced_silent || dummy_driver {
        log::info!("audio: using the silent backend ({game_var}, HEARKEN_AUDIO_BACKEND, or SDL_AUDIODRIVER=dummy)");
        return Ok(Box::new(SilentBackend::default()));
    }
    if let Some(r) = G::audio_backend() {
        if r.is_ok() {
            log::info!("audio: using the game's own backend");
        }
        return r;
    }
    default_backend(G::ENV_PREFIX)
}

#[cfg(feature = "kira")]
fn offline_backend() -> Result<Box<dyn Backend>, String> {
    let backend = KiraBackend::offline(48_000).map_err(|e| e.0)?;
    log::info!("audio: using Kira offline mixer (48000 Hz)");
    Ok(Box::new(backend))
}

#[cfg(not(feature = "kira"))]
fn offline_backend() -> Result<Box<dyn Backend>, String> {
    log::warn!(
        "audio: offline backend requested without the `kira` feature; falling back to silent"
    );
    Ok(Box::new(SilentBackend::default()))
}

#[cfg(feature = "kira")]
fn default_backend(_prefix: &str) -> Result<Box<dyn Backend>, String> {
    let backend = KiraBackend::open()?;
    log::info!("audio: using Kira");
    Ok(Box::new(backend))
}

#[cfg(not(feature = "kira"))]
fn default_backend(_prefix: &str) -> Result<Box<dyn Backend>, String> {
    log::info!("audio: using the silent backend (no backend built in)");
    Ok(Box::new(SilentBackend::default()))
}

/// Run `G` until the player quits. Returns the process exit code.
///
/// On iPhone and iPad the main thread belongs to UIKit: this hands it over
/// and runs the game from inside the application, so a game's `main` is
/// the same on every platform.
pub fn run<G: Game>(game: G::Data, first: impl FnOnce() -> Box<dyn State<G>>) -> i32 {
    crate::platform::launch(move || run_game::<G>(game, first))
}

fn run_game<G: Game>(game: G::Data, first: impl FnOnce() -> Box<dyn State<G>>) -> i32 {
    // An agent session waits for its first tool call before anything opens,
    // saves in a sandbox, and holds a lock of its own (see `agent_server`).
    #[cfg(feature = "agent-server")]
    let mut agent = if crate::agent_server::asked() {
        match crate::agent_server::AgentServer::start() {
            Some(agent) => Some(agent),
            None => return 0,
        }
    } else {
        None
    };
    #[cfg(feature = "agent-server")]
    let (paths, lock) = if agent.is_some() {
        let real = Paths::discover(G::DATA_DIR, G::ENV_PREFIX);
        (
            real.nested("agent-sandbox"),
            format!("{}-agent", G::DATA_DIR),
        )
    } else {
        (
            Paths::discover(G::DATA_DIR, G::ENV_PREFIX),
            G::DATA_DIR.to_string(),
        )
    };
    #[cfg(not(feature = "agent-server"))]
    let (paths, lock) = (
        Paths::discover(G::DATA_DIR, G::ENV_PREFIX),
        G::DATA_DIR.to_string(),
    );
    let profile = playtest_profile::<G>();
    let (paths, lock, title) = if let Some(name) = &profile {
        let suffix = format!("playtest-{}", name.to_ascii_lowercase());
        (
            paths.nested(&suffix),
            format!("{lock}-{suffix}"),
            format!("{} - {name}", G::TITLE),
        )
    } else {
        (paths, lock, G::TITLE.to_string())
    };
    let mut guard = SingleInstanceGuard::new(&mutex_name(&lock));
    let first_copy = guard.acquire();
    // Only the copy holding the lock may move the last session's log aside.
    if first_copy {
        crate::logging::rotate(&paths, G::ENV_PREFIX);
    }
    crate::logging::init(&paths, G::ENV_PREFIX);
    if !first_copy {
        let line = already_running_line::<G>();
        log::warn!("{line}");
        return say_and_exit::<G>(&line, 0);
    }

    // From here on a run that never gets to a clean exit counts as a crash,
    // and the next start offers to report it.
    #[cfg(feature = "report")]
    let session = hearken_report::Session::begin(&paths.data_dir.join("session.running"));

    // An update stopped part-way is undone before anything is read from the
    // game's folder; only the copy holding the lock does it.
    #[cfg(feature = "update")]
    let recovered = crate::updates::recover_interrupted();

    // The window first, so a failure speaks through one voice started for
    // that line alone.
    let mut shell = match SdlShell::new(&title) {
        Ok(shell) => shell,
        Err(e) => {
            log::error!("could not open a window: {e}");
            return say_and_exit::<G>("The game window could not be opened.", 2);
        }
    };

    let fresh = !paths.settings_file().exists();
    let (mut settings, notice) = Settings::load(&paths);
    if fresh {
        settings.language = G::default_language().to_string();
    }
    #[cfg(feature = "report")]
    let paths_for_logs = paths.clone();
    let mut ctx = Ctx::new(Box::new(start_speech::<G>()), settings, paths, game);
    let sounds = hearken_audio::discover_clips(G::ENV_PREFIX);
    ctx.install_audio(Audio::deferred(
        open_backend::<G>,
        crate::sound::clip_source::<G>(sounds.clips),
    ));
    ctx.controller = ControllerManager::new(
        ctx.settings.controller.enabled,
        Some(shell.controller_factory()),
    );
    ctx.controller.set_rumble(ctx.settings.controller.rumble);
    ctx.notices.extend(notice);
    ctx.notices.extend(sounds.notice);
    #[cfg(feature = "update")]
    ctx.notices.extend(recovered);
    ctx.apply_speech_settings();
    ctx.apply_language();

    // An agent session plays in a sandbox and never shows on the player's
    // Discord.
    #[cfg(feature = "agent-server")]
    let sandboxed = agent.is_some() || profile.is_some();
    #[cfg(not(feature = "agent-server"))]
    let sandboxed = profile.is_some();
    if let (Some(config), false) = (G::discord(), sandboxed) {
        ctx.discord = crate::discord::Discord::start(&config, ctx.settings.discord.enabled);
    }
    if let (Some(config), false) = (G::game_center(), sandboxed) {
        ctx.game_center = crate::game_center::start(&config);
    }
    // Connecting an account opens its page in the browser; an agent session
    // never opens one on the player's desktop.
    #[cfg(feature = "online")]
    if !sandboxed {
        ctx.online.set_opener(Box::new(crate::platform::open_url));
    }

    // An agent session plays in a sandbox and never sends a report.
    #[cfg(feature = "report")]
    if sandboxed {
        ctx.reports = crate::reports::Reports::dormant();
        session.end();
    } else {
        let log = crate::logging::log_path(&paths_for_logs, G::ENV_PREFIX);
        let mut prev = log.clone().into_os_string();
        prev.push(".prev");
        ctx.reports.adopt_session(session, vec![log, prev.into()]);
        // The report's web form opens in the browser.
        ctx.reports.set_opener(Box::new(crate::platform::open_url));
    }

    // Off the game loop; an agent session never updates the real game.
    #[cfg(feature = "update")]
    if !sandboxed {
        let settings = ctx.settings.updates.clone();
        ctx.updates.check_at_start(&settings);
    }

    let mut app = App::new(ctx, first());
    #[cfg(feature = "agent-server")]
    if let Some(agent) = agent.as_mut() {
        agent.attach(&mut app);
        app.run_paced(&mut shell, |app, events, dt| agent.frame(app, events, dt));
        agent.finish(&mut app);
        guard.release();
        return 0;
    }
    app.run(&mut shell);
    guard.release();
    0
}
