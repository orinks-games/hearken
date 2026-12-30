//! What every screen is handed.

use hearken_audio::{Audio, Bus, Sound, Take, TakeState};
use hearken_l10n::Translator;
use hearken_speech::SpeechSink;
use std::sync::Arc;

use crate::bindings::KeyBindings;
use crate::controller::rumble::Effect;
use crate::controller::{ControllerManager, InputDevice};
use crate::game::Game;
use crate::held_keys::HeldKeys;
use crate::input::{InputEvent, Key};
use crate::paths::Paths;
use crate::settings::Settings;
use crate::sound::{SoundConfig, UiSound, UiSounds, BUS_LABELS};
use crate::speech_delivery::Delivery;
use crate::state::{Reveal, StackOp, State};
use hearken_seal::Vault;

/// The `log` target every spoken line is written under, so a session log
/// reads as a transcript of the run.
pub const TRANSCRIPT_TARGET: &str = "hearken.transcript";

/// Which speech channel carried a spoken line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechChannel {
    Main,
    Event,
    Commentary,
}

impl SpeechChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            SpeechChannel::Main => "main",
            SpeechChannel::Event => "event",
            SpeechChannel::Commentary => "commentary",
        }
    }
}

/// Structured speech activity recorded for agent recordings and QA checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechEvent {
    Spoken {
        channel: SpeechChannel,
        interrupt: bool,
    },
    Silenced,
}

/// How many spoken lines `Ctx::transcript` keeps.
pub const TRANSCRIPT_CAP: usize = 2000;

/// The `log` target every screen-stack change is written under: a push, a
/// pop, what a pop revealed and how.
pub const SCREENS_TARGET: &str = "hearken.screens";

/// The `log` target every phase change (`Phases::set`) is written under.
pub const PHASE_TARGET: &str = "hearken.phase";

/// How many state changes `Ctx::changes` keeps.
pub const CHANGES_CAP: usize = 500;

pub struct Ctx<G: Game> {
    pub speech: Box<dyn SpeechSink>,
    /// Translates finished English lines before they are spoken.
    pub translator: Arc<Translator>,
    pub settings: Settings<G::Settings>,
    pub paths: Paths,
    /// The game's data folder, read and written through the seal: the
    /// place for records, saves and progress a player should not be able
    /// to edit. Sealed in a release built with `seal = true`, plain in
    /// every other build (see [`hearken_seal`]).
    pub vault: Vault,
    pub game: G::Data,
    /// Verified runs sent to the game's server, and the player's account
    /// there (see [`crate::online`]).
    #[cfg(feature = "online")]
    pub online: crate::online::Online,
    /// Play between players: rooms, seats and server-ordered turns, on the
    /// same server and token as `online` (see `hearken_rooms`). Polled by
    /// the app; what changed waits in `take_room_notices` for the screen.
    #[cfg(feature = "online")]
    pub rooms: hearken_rooms::Rooms,
    #[cfg(feature = "online")]
    room_notices: Vec<hearken_rooms::Notice>,
    /// Chat: lines sent and not yet answered, and the read-back place.
    #[cfg(feature = "online")]
    pub(crate) chat: crate::chat::ChatState,
    /// The lobby's notices this session (see [`crate::lobby`]).
    #[cfg(feature = "online")]
    pub(crate) lobby: crate::lobby::LobbyState,
    /// The game's updates (see [`crate::updates`]): what the check at start
    /// found, and the way to check and install.
    #[cfg(feature = "update")]
    pub updates: crate::updates::Updates,
    /// Problem reports (see [`crate::reports`]): the relay they go to, the
    /// logs they carry, and whether the last run crashed.
    #[cfg(feature = "report")]
    pub reports: crate::reports::Reports,
    /// The game's Discord status (see [`crate::discord`]). Dormant unless
    /// the game offers it and `run` started it.
    pub discord: crate::discord::Discord,
    /// Apple Game Center on iPhone and iPad (see [`crate::game_center`]).
    /// Dormant unless the game offers it and `run` started it on iOS.
    pub game_center: crate::game_center::GameCenter,
    /// Which keys are down now, for a screen that polls instead of reacting
    /// to presses.
    pub held: HeldKeys,
    /// The bound game controller. Headless contexts get one that never
    /// reaches a real subsystem; `run` swaps in SDL's.
    pub controller: ControllerManager,
    /// The game's controls, with the player's changes. Change them through
    /// `KeyBindings::set_chord` and friends, then `save_bindings`.
    pub bindings: KeyBindings<G::Action>,
    /// The player's controller keys: which keyboard key a free pad input
    /// presses. Change them with `PadKeys::set`, then `save_pad_keys`.
    pub pad_keys: crate::pad_keys::PadKeys,
    /// The top screen's own controller keys (`State::pad_keys`), set by
    /// the app before each frame's input.
    pub(crate) screen_pad_keys: &'static [crate::pad_keys::PadKey],
    /// The nearest screen's own controller keys, from the top of the stack
    /// down: what Settings lists as the game's while it is open over play.
    pub(crate) stack_pad_keys: &'static [crate::pad_keys::PadKey],
    /// The key each pad button pressed as it went down, so its release lets
    /// go of the same key whatever changed in between.
    pub(crate) pad_held: Vec<(crate::input::ControllerButton, Key)>,
    /// The touch screen: whether the player is on it, and the hold in
    /// progress.
    pub(crate) touch: crate::touch::TouchState,
    pub running: bool,
    /// Recorded lines this run, newest last. Excludes `say_private`.
    /// Event lines start `[event] `.
    pub transcript: Vec<String>,
    /// Lines spoken this run, counting those `transcript` has let go.
    pub said: u64,
    /// Structured speech channel/interrupt/silence events for recordings.
    pub(crate) speech_events: Vec<SpeechEvent>,
    /// Speech events logged this run, counting those `speech_events` has let go.
    pub(crate) speech_logged: u64,
    /// Lines for the player once the first screen has announced itself.
    pub notices: Vec<String>,
    /// Every state change this run, newest last, as the logs write them:
    /// `[screen] push pause over play`, `[phase] play: ready -> ending`.
    /// Nothing here is spoken; it is for tests, recordings and the agent
    /// server's inspector.
    pub changes: Vec<String>,
    /// State changes this run, counting those `changes` has let go.
    pub changed: u64,
    /// The screen on top of the stack, by `State::name`, as the app last
    /// set it; `"none"` before the first screen.
    pub(crate) screen: &'static str,
    /// The screen whose take is recording (`begin_take`), if any.
    pub(crate) take_owner: Option<&'static str>,
    /// Where on the stack the take's owner last stood.
    take_slot: Option<usize>,
    /// Screens that may stand in the owner's place without dropping its
    /// take ([`Ctx::lend_take`]); empty unless lent.
    take_lent: &'static [&'static str],
    pub frame: u64,
    /// Seconds since the run started, the sum of every frame's `dt`.
    pub clock: f64,
    /// The pool of positioned sounds, buses and live voices.
    pub audio: Audio,
    /// Which sound plays for each UI moment; the game's own copy of
    /// `sound().ui`, so a screen can point an earcon at nothing or a
    /// different sound at runtime.
    pub ui_sounds: UiSounds,
    /// The game's soundtrack and what the player has unlocked of it.
    pub soundtrack: crate::soundtrack::Soundtrack,
    sound: SoundConfig,
    pub(crate) delivery: Delivery<G::Category>,
    pending: Vec<StackOp<G>>,
    /// The game's own voices, if it installed any (`set_commentary`).
    pub(crate) commentary: Option<Box<dyn crate::commentary::Commentary<G>>>,
    /// Set while `queued_speech` runs: `say` queues instead of interrupting.
    hold_interrupt: bool,
    /// Set while a screen passed through enters (`push_quiet`): nothing
    /// it says is spoken or kept.
    pub(crate) hush: bool,
    /// Whether this run has said `language::ENGLISH_ONLY_VOICE`.
    pub(crate) told_english_only: bool,
    /// What the voice could speak when the language was last loaded: when
    /// the voice behind it changes, the language follows.
    pub(crate) language_fit: Option<crate::language::VoiceFit>,
}

impl<G: Game> Ctx<G> {
    pub fn new(
        speech: Box<dyn SpeechSink>,
        settings: Settings<G::Settings>,
        paths: Paths,
        game: G::Data,
    ) -> Self {
        let mut controller = ControllerManager::detached(settings.controller.enabled);
        controller.set_rumble(settings.controller.rumble);
        let bindings = KeyBindings::from_saved(&settings.bindings);
        let pad_keys = crate::pad_keys::PadKeys::from_saved(&settings.controller.keys);
        let sound = G::sound();
        let ui_sounds = sound.ui.clone();
        let delivery = Delivery::new(sound.pacer, G::verbosity());
        // Witnesses only guard the import of old plain files, so a game that
        // does not import leaves none.
        let (witnesses, checked) = if G::IMPORTS_PLAIN_SAVES {
            (paths.witnesses.clone(), paths.checked_witnesses.clone())
        } else {
            (Vec::new(), Vec::new())
        };
        let vault = Vault::new(&paths.data_dir)
            .with_witnesses(witnesses)
            .checking_witnesses(checked);
        #[cfg(feature = "online")]
        let online_config = online_config::<G>();
        #[cfg(feature = "online")]
        let rooms = hearken_rooms::Rooms::new(
            online_config
                .as_ref()
                .filter(|c| c.rooms)
                .map(|c| hearken_rooms::RoomsConfig::new(c.url.clone(), c.site.clone())),
        );
        #[cfg(feature = "online")]
        let online = crate::online::Online::new(online_config, &settings.online);
        let mut ctx = Ctx {
            #[cfg(feature = "online")]
            online,
            #[cfg(feature = "online")]
            rooms,
            #[cfg(feature = "online")]
            room_notices: Vec::new(),
            #[cfg(feature = "online")]
            chat: Default::default(),
            #[cfg(feature = "online")]
            lobby: Default::default(),
            #[cfg(feature = "update")]
            updates: crate::updates::Updates::new(G::updates()),
            #[cfg(feature = "report")]
            reports: crate::reports::Reports::new(G::reports()),
            speech,
            translator: Arc::new(Translator::english()),
            discord: crate::discord::Discord::dormant(),
            game_center: crate::game_center::GameCenter::dormant(),
            settings,
            vault,
            paths,
            game,
            held: HeldKeys::default(),
            controller,
            bindings,
            pad_keys,
            screen_pad_keys: &[],
            stack_pad_keys: &[],
            pad_held: Vec::new(),
            touch: crate::touch::TouchState {
                active: crate::platform::MOBILE && !crate::platform::hardware_keyboard(),
                ..Default::default()
            },
            running: true,
            transcript: Vec::new(),
            said: 0,
            speech_events: Vec::new(),
            speech_logged: 0,
            notices: Vec::new(),
            changes: Vec::new(),
            changed: 0,
            screen: "none",
            take_owner: None,
            take_slot: None,
            take_lent: &[],
            frame: 0,
            clock: 0.0,
            audio: Audio::silent(),
            ui_sounds,
            soundtrack: crate::soundtrack::Soundtrack::new(G::soundtrack()),
            sound,
            delivery,
            pending: Vec::new(),
            commentary: None,
            hold_interrupt: false,
            hush: false,
            told_english_only: false,
            language_fit: None,
        };
        // So saved bus volumes are in effect from the very first frame, not
        // just once the real backend has finished opening.
        ctx.install_audio(Audio::silent());
        ctx
    }

    /// Installs `audio` as the pool the game plays through: shuts down the
    /// pool it replaces (a harmless no-op the first time, since that one
    /// never played anything), then applies the game's spatial model, fades
    /// and duck buses, then the player's saved volumes.
    pub fn install_audio(&mut self, audio: Audio) {
        self.audio.shutdown();
        self.audio = audio;
        self.audio.spatial = self.sound.spatial;
        self.audio.fades = self.sound.fades;
        let duck_buses = self.sound.duck_buses.clone();
        self.audio.set_duck_buses(&duck_buses);
        self.apply_audio_settings();
    }

    /// Pushes the player's saved per-bus volumes (or this game's own default
    /// for a bus with nothing saved) to the audio pool.
    pub fn apply_audio_settings(&mut self) {
        for (bus, _) in self.buses() {
            let percent = self.volume_percent(bus);
            self.audio.set_bus_volume(bus, percent as f32 / 100.0);
        }
    }

    /// `bus`'s volume as a percent: the player's saved value (capped at
    /// 100), or this game's own default (`sound().default_volume`) when
    /// nothing is saved for it.
    pub fn volume_percent(&self, bus: Bus) -> u8 {
        self.settings
            .audio
            .saved_volume(bus)
            .unwrap_or_else(|| (self.sound.default_volume)(bus))
    }

    /// Every bus the player can set a volume for: the engine's own six, then
    /// the game's own.
    pub fn buses(&self) -> Vec<(Bus, &'static str)> {
        let mut buses: Vec<(Bus, &'static str)> = BUS_LABELS.to_vec();
        buses.extend(self.sound.buses.iter().copied());
        buses
    }

    /// Plays `sound` on the UI bus; `Sound::NONE` when the game has pointed
    /// it at nothing.
    pub fn play_ui(&mut self, sound: UiSound) -> Sound {
        match self.ui_sounds.get(sound) {
            Some(key) => self.audio.play(key, Bus::UI),
            None => Sound::NONE,
        }
    }

    /// The game's sound configuration, as `sound()` returned it at startup.
    pub fn sound_config(&self) -> &SoundConfig {
        &self.sound
    }

    /// Per-frame audio upkeep: re-mixes positioned sounds against the
    /// listener and the game's acoustic scene or occlusion hook, and speaks a one-time notice
    /// (such as "no sound device") once the pool has one.
    pub(crate) fn update_audio(&mut self) {
        match G::acoustic_scene(&self.game) {
            Some(scene) => self.audio.update_acoustic(&scene),
            None => {
                let listener = self.audio.listener().pos;
                let game = &self.game;
                self.audio.update(&|pos| G::occluded(game, listener, pos));
            }
        }
        if let Some(notice) = self.audio.take_notice() {
            self.say_queued(notice);
        }
    }

    /// Collects finished online requests, and saves the account when it
    /// changed; keeps `rooms` on the account's token and collects what
    /// changed in its rooms. Once a frame.
    #[cfg(feature = "online")]
    pub(crate) fn update_online(&mut self) {
        if self.online.update() {
            // The account changed; the chat, notice and shown settings are
            // the player's.
            let kept = self.settings.online.clone();
            self.settings.online = self.online.saved();
            self.settings.online.chat = kept.chat;
            self.settings.online.notices = kept.notices;
            self.settings.online.show = kept.show;
            self.settings.online.shown_told = kept.shown_told;
            self.settings.online.chat_rules = kept.chat_rules;
            self.save_settings();
        }
        self.rooms
            .set_token(self.online.token().map(str::to_string));
        let notices = self.rooms.update();
        if self.rooms.was_signed_out() {
            self.online.signed_out_elsewhere();
        }
        if let Some(chat) = self.chat_config() {
            self.update_chat(&notices, &chat);
        }
        self.room_notices.extend(notices);
        if self.room_notices.len() > MAX_ROOM_NOTICES {
            let drop = self.room_notices.len() - MAX_ROOM_NOTICES;
            self.room_notices.drain(..drop);
        }
    }

    /// What changed in the player's rooms since the last call: joins, turns,
    /// phases and the connection. The top screen takes them in `update`;
    /// what no screen takes is dropped after a while.
    #[cfg(feature = "online")]
    pub fn take_room_notices(&mut self) -> Vec<hearken_rooms::Notice> {
        std::mem::take(&mut self.room_notices)
    }

    /// Collects the check at start, and announces an update it found. Once
    /// a frame.
    #[cfg(feature = "update")]
    pub(crate) fn update_updates(&mut self, safe_to_prompt: bool) {
        let update = self.updates.poll_background(&self.settings.updates);
        if self.updates.announces() {
            if self.updates.prompts_at_start() {
                if safe_to_prompt && !self.has_pending() && self.updates.take_prompt() {
                    let found = self.updates.available().cloned();
                    self.push(crate::screens::UpdateCheckScreen::at_start(found));
                }
                return;
            }
            let Some(update) = update else {
                return;
            };
            let title = self.updates.title(&update);
            self.say_queued(format!(
                "{title} is available. To install it, choose Check for updates in Settings."
            ));
        }
    }

    /// Offers to report a crash, once, on the first screen that allows an
    /// offer. Once a frame.
    #[cfg(feature = "report")]
    pub(crate) fn update_reports(&mut self, safe_to_prompt: bool) {
        if self.reports.is_offered() {
            let details = G::report_details(self);
            self.reports.note_details(details);
        }
        if !safe_to_prompt || self.has_pending() || !self.reports.offers_crash_report() {
            return;
        }
        if !self.reports.take_crash_offer() {
            return;
        }
        if !self.settings.reports.ask_after_crash {
            return;
        }
        let name = self.reports.name().to_string();
        self.push(
            crate::screens::ConfirmScreen::with_options(
                format!("{name} closed unexpectedly the last time it ran. Report the problem?"),
                vec![
                    crate::screens::ConfirmOption::new("Yes", |ctx: &mut Ctx<G>| {
                        if ctx.reports.uses_web_form() {
                            ctx.replace(crate::screens::ReportLinkScreen::<G>::after_crash());
                        } else {
                            ctx.replace(crate::screens::ReportScreen::<G>::after_crash());
                        }
                    })
                    .help("Describe what you were doing and send it, with the game log."),
                    crate::screens::ConfirmOption::close("Not now"),
                    crate::screens::ConfirmOption::new("Don't ask again", |ctx: &mut Ctx<G>| {
                        ctx.settings.reports.ask_after_crash = false;
                        ctx.save_settings();
                    })
                    .help("Never offers to report a crash. Settings can turn it back on."),
                ],
            )
            .cancel(1),
        );
    }

    /// Speak on the main channel now, cutting off what it was saying.
    pub fn say(&mut self, text: impl Into<String>) {
        self.speak(text.into(), true);
    }

    /// Speak on the main channel after what it is saying.
    pub fn say_queued(&mut self, text: impl Into<String>) {
        self.speak(text.into(), false);
    }

    /// Speak player-entered text verbatim, including the usual braille
    /// projection, without copying it into the transcript or session log.
    /// This does not suppress a screen reader's own speech history.
    pub fn say_private(&mut self, text: &str, interrupt: bool) {
        if self.hush || text.trim().is_empty() {
            return;
        }
        let interrupt = interrupt && !self.hold_interrupt;
        self.speech.say(text, interrupt);
        self.delivery.project_main(text, interrupt);
    }

    /// Read a settings change back through the voice it changed, so a new
    /// speech rate is heard at that rate; on the main channel when no voice
    /// can be adjusted that way. `setting` is a key such as `"speech_rate"`.
    pub fn say_preview(&mut self, setting: &str, text: impl Into<String>) {
        let text = self.tr(&text.into());
        if text.trim().is_empty() {
            return;
        }
        if !self.speech.say_adjustment_preview(setting, &text, true) {
            self.speech.say(&text, true);
        }
        self.delivery.project_main(&text, true);
        self.record_on(SpeechChannel::Main, true, text);
    }

    /// Runs `f` with every `say` in it queued behind what is already being
    /// said instead of cutting it off, so a screen's own announcement can
    /// follow a line spoken first (a result, a notice) without silencing it.
    pub fn queued_speech<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let held = std::mem::replace(&mut self.hold_interrupt, true);
        let out = f(self);
        self.hold_interrupt = held;
        out
    }

    fn speak(&mut self, text: String, interrupt: bool) {
        if self.hush || text.trim().is_empty() {
            return;
        }
        let text = self.tr(&text);
        if text.trim().is_empty() {
            return;
        }
        let interrupt = interrupt && !self.hold_interrupt;
        self.speech.say(&text, interrupt);
        self.delivery.project_main(&text, interrupt);
        self.record_on(SpeechChannel::Main, interrupt, text);
    }

    /// Writes `line` to the transcript and the session log without
    /// speaking it, for speech that reached the player another way (the
    /// commentary's voice).
    pub fn transcribe(&mut self, line: impl Into<String>) {
        self.record_on(SpeechChannel::Commentary, false, line.into());
    }

    pub(crate) fn record(&mut self, line: String) {
        self.record_on(SpeechChannel::Main, true, line);
    }

    pub(crate) fn record_on(&mut self, channel: SpeechChannel, interrupt: bool, line: String) {
        log::info!(target: TRANSCRIPT_TARGET, "{line}");
        self.transcript.push(line);
        self.said += 1;
        if self.transcript.len() > TRANSCRIPT_CAP {
            let excess = self.transcript.len() - TRANSCRIPT_CAP;
            self.transcript.drain(..excess);
        }
        self.push_speech_event(SpeechEvent::Spoken { channel, interrupt });
    }

    pub(crate) fn push_speech_event(&mut self, ev: SpeechEvent) {
        self.speech_events.push(ev);
        self.speech_logged += 1;
        if self.speech_events.len() > TRANSCRIPT_CAP {
            let excess = self.speech_events.len() - TRANSCRIPT_CAP;
            self.speech_events.drain(..excess);
        }
    }

    /// The name of the screen on top of the stack: the one whose handlers
    /// run. `"none"` before the first screen.
    pub fn top_screen(&self) -> &'static str {
        self.screen
    }

    /// Notes a phase change on the top screen: logged under
    /// [`PHASE_TARGET`] and kept in `changes`. `Phases::set` calls this.
    pub(crate) fn note_phase(&mut self, from: &'static str, to: &'static str) {
        let line = format!("{}: {from} -> {to}", self.screen);
        log::info!(target: PHASE_TARGET, "{line}");
        self.note_change(format!("[phase] {line}"));
    }

    /// Notes a screen-stack change: logged under [`SCREENS_TARGET`] and kept
    /// in `changes`.
    pub(crate) fn note_screen(&mut self, line: String) {
        log::info!(target: SCREENS_TARGET, "{line}");
        self.note_change(format!("[screen] {line}"));
    }

    /// Starts a take of every clip started on `buses` from now on (see
    /// [`hearken_audio::take`]). The take belongs to the screen on top: it
    /// is held while another screen covers that one (a pause menu,
    /// Settings, the Soundtrack), so the held span is left out of it and a
    /// covering screen's own music leaves no trace; and it is dropped if
    /// that screen leaves the stack without ending it. Each change of its
    /// state is kept in `changes` as `[take] recording -> held`.
    pub fn begin_take(&mut self, buses: &[Bus]) {
        let from = self.audio.take_state();
        self.audio.begin_take(buses);
        self.take_owner = Some(self.screen);
        self.take_slot = None;
        self.take_lent = &[];
        self.note_take(from, TakeState::Recording);
    }

    /// Ends the take and hands it back; `None` when none was recording.
    pub fn end_take(&mut self) -> Option<Take> {
        let from = self.audio.take_state();
        let take = self.audio.end_take();
        self.take_owner = None;
        self.take_lent = &[];
        if take.is_some() {
            self.note_take(from, TakeState::Ended);
        }
        take
    }

    /// Lets the take outlive its owner leaving the stack, for a game whose
    /// run screen hands over to screens of its own between rounds (an
    /// upgrade menu, a route menu) and comes back as a new screen of the
    /// same name. While one of `screens` stands where the owner stood, the
    /// take is held, as under a pause menu; when a screen with the owner's
    /// name is back on top it records again, so the whole run is one take.
    /// Anything else in that place drops it, as before. Call it before the
    /// owner leaves; it lasts until the owner is back or the take ends.
    pub fn lend_take(&mut self, screens: &'static [&'static str]) {
        if self.take_owner.is_some() {
            self.take_lent = screens;
        }
    }

    /// Where the take recorder is: idle with no take.
    pub fn take_state(&self) -> TakeState {
        self.audio.take_state()
    }

    /// Holds the take while a screen other than its owner is on top, lets
    /// it run when its owner is back, and drops it once its owner has left
    /// the stack. The app calls it after every stack change, with the
    /// stack's screen names bottom to top.
    pub(crate) fn sync_take(&mut self, stack: &[&'static str]) {
        let Some(owner) = self.take_owner else {
            return;
        };
        let from = self.audio.take_state();
        if let Some(at) = stack.iter().rposition(|s| *s == owner) {
            self.take_slot = Some(at);
            self.take_lent = &[];
        } else if self
            .take_slot
            .and_then(|at| stack.get(at))
            .is_some_and(|s| self.take_lent.contains(s))
        {
            self.audio.hold_take(true);
            let to = self.audio.take_state();
            if from != to {
                self.note_take(from, to);
            }
            return;
        }
        if !stack.contains(&owner) {
            log::warn!(target: hearken_audio::take::TARGET, "{owner} left without ending its take; dropped");
            self.audio.end_take();
            self.take_owner = None;
            self.note_take(from, TakeState::Idle);
            return;
        }
        self.audio.hold_take(stack.last() != Some(&owner));
        let to = self.audio.take_state();
        if from != to {
            self.note_take(from, to);
        }
    }

    fn note_take(&mut self, from: TakeState, to: TakeState) {
        self.note_change(format!("[take] {} -> {}", from.name(), to.name()));
    }

    /// Play a one-shot rumble on the controller, such as
    /// [`Effect::thump`]. Felt only while a pad is bound and the player has
    /// rumble on; every request is kept in `changes` as `[rumble] thump`,
    /// so a recording shows it either way.
    pub fn rumble(&mut self, effect: Effect) {
        self.controller.rumble(effect);
    }

    /// Keep the continuous rumble `name` going at `low` (left grip) and
    /// `high` (right grip), 0.0 to 1.0. Call it every frame its cause
    /// lasts; it stops on its own a few frames after the calls stop.
    pub fn hold_rumble(&mut self, name: &'static str, low: f64, high: f64) {
        self.controller.hold_rumble(name, low, high);
    }

    /// Stop every rumble now: a pause, a run ending early.
    pub fn stop_rumble(&mut self) {
        self.controller.stop_rumble();
    }

    /// Moves the rumble's `[rumble]` lines into `changes`. The app calls it
    /// every frame.
    pub(crate) fn note_rumble(&mut self) {
        for line in self.controller.take_rumble_notes() {
            log::debug!(target: crate::controller::rumble::RUMBLE_TARGET, "{line}");
            self.note_change(line);
        }
    }

    pub(crate) fn note_change(&mut self, line: String) {
        self.changes.push(line);
        self.changed += 1;
        if self.changes.len() > CHANGES_CAP {
            let excess = self.changes.len() - CHANGES_CAP;
            self.changes.drain(..excess);
        }
    }

    /// Silence both voices and the commentary, and drop the event backlog
    /// the pacer was projecting.
    pub fn stop_speech(&mut self) {
        self.speech.stop();
        self.delivery.main.clear();
        self.delivery.event_speaking_at = None;
        if let Some(pacer) = self.delivery.pacer.as_mut() {
            pacer.reset();
        }
        self.stop_commentary();
        // Nothing is talking now, so the duck lifts on the next frame.
        self.delivery.duck_until = 0.0;
        self.push_speech_event(SpeechEvent::Silenced);
    }

    /// Push the saved speech settings to the voices.
    pub fn apply_speech_settings(&mut self) {
        hearken_speech::apply_speech_settings(self.speech.as_mut(), &mut self.settings.speech);
    }

    /// Switches between the player's chosen built-in voice and automatic
    /// speech selection, announces the selection, and saves it.
    pub fn toggle_builtin_voice(&mut self) {
        if hearken_speech::builtin_voices().is_empty() {
            return;
        }
        let speech = &mut self.settings.speech;
        speech.self_voicing = !speech.self_voicing;
        let line = if speech.self_voicing {
            "Speech voice set to built-in."
        } else {
            "Speech voice set to automatic."
        };
        self.apply_speech_settings();
        self.save_settings();
        self.say(line);
        // Automatic follows the voice: English for the built-in one.
        self.apply_language();
    }

    /// Turns Discord status on or off, as the player's setting. Saved with
    /// the other settings.
    pub fn set_discord_status(&mut self, on: bool) {
        self.settings.discord.enabled = on;
        self.discord.set_enabled(on);
    }

    /// Write `settings.json`. A failure is logged: the game plays on with
    /// the settings it has.
    pub fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.paths) {
            log::error!("could not save settings: {e}");
        }
    }

    /// Keep the player's bindings in the settings and save them.
    pub fn save_bindings(&mut self) {
        self.bindings.store(&mut self.settings.bindings);
        self.save_settings();
    }

    /// Save the controller keys after a change.
    pub fn save_pad_keys(&mut self) {
        self.pad_keys.store(&mut self.settings.controller.keys);
        self.save_settings();
    }

    /// The controller keys the nearest screen in play gives, under any
    /// Settings or menu screen open over it.
    pub fn stack_pad_keys(&self) -> &'static [crate::pad_keys::PadKey] {
        self.stack_pad_keys
    }

    /// `key` as a prompt names it: on the controller, the pad input that
    /// presses it on this screen ("the right trigger"), else the key
    /// itself ("R").
    pub fn key_name(&self, key: Key) -> String {
        if self.controller.device() == InputDevice::Controller {
            if let Some(chord) = self.pad_keys.input_for(key, self.screen_pad_keys) {
                if self
                    .bindings
                    .pad_action_for(chord.button, chord.modified)
                    .is_none()
                {
                    return chord.spoken();
                }
            }
        }
        crate::bindings::key_spoken_name(key)
    }

    /// The game action a key press or pad button means, by the player's
    /// bindings. `None` for anything else, and for a press no action has.
    pub fn action_for(&self, event: &InputEvent) -> Option<G::Action> {
        match event {
            InputEvent::KeyDown { key, mods, .. } => self.bindings.action_for(*key, *mods),
            InputEvent::ControllerButtonDown { button, .. } => self
                .bindings
                .pad_action_for(*button, self.controller.modifier()),
            InputEvent::Gesture { gesture, .. } => self.bindings.gesture_action_for(*gesture),
            _ => None,
        }
    }

    /// The game action whose held gesture just ended: the fingers of a
    /// swipe and hold lifted. `None` for anything else. A key coming up
    /// reads through `InputEvent::KeyUp` as before.
    pub fn action_released(&self, event: &InputEvent) -> Option<G::Action> {
        match event {
            InputEvent::GestureEnd { gesture } => self.bindings.gesture_action_for(*gesture),
            _ => None,
        }
    }

    /// Whether prompts should name gestures: the player touched the screen
    /// last, or this is a phone or tablet and no key or button has been
    /// pressed yet with no keyboard connected.
    pub fn uses_touch(&self) -> bool {
        self.touch.active
    }

    /// Tells the game which control the player is on, for a test or a game
    /// with its own input path.
    pub fn set_uses_touch(&mut self, on: bool) {
        self.touch.active = on;
    }

    /// The swipe and hold in progress, if any.
    pub fn held_gesture(&self) -> Option<crate::touch::Gesture> {
        self.touch.held
    }

    /// `keys` or `touch`, whichever the player is on: for help and prompts
    /// that name a control the engine cannot name itself.
    pub fn keys_or_touch<'a>(&self, keys: &'a str, touch: &'a str) -> &'a str {
        if self.uses_touch() {
            touch
        } else {
            keys
        }
    }

    /// Play a haptic on a phone, unless the player turned haptics off.
    pub fn haptic(&mut self, kind: crate::touch::Haptic) {
        if self.settings.touch.haptics {
            // Tests read this; in play it only keeps the latest few.
            if self.touch.haptics.len() >= 64 {
                self.touch.haptics.remove(0);
            }
            self.touch.haptics.push(kind);
            crate::platform::haptic(kind);
        }
    }

    /// The haptics played since the last call, for tests.
    pub fn take_haptics(&mut self) -> Vec<crate::touch::Haptic> {
        std::mem::take(&mut self.touch.haptics)
    }

    /// Whether `action`'s key or pad button is held down right now.
    pub fn action_held(&self, action: G::Action) -> bool {
        self.bindings.pressed(&self.held, action)
            || self
                .touch
                .held
                .is_some_and(|gesture| self.bindings.gesture_action_for(gesture) == Some(action))
            || self.bindings.pad_chords(action).iter().any(|chord| {
                self.controller.is_down(chord.button)
                    && (!chord.modified || self.controller.modifier())
            })
    }

    /// `action`'s control as a prompt names it: its gesture while the
    /// player is on the touch screen and the action has one ("double
    /// tap"), the pad button while the player is on a controller and the
    /// action has one, else the key.
    pub fn control_name(&self, action: G::Action) -> String {
        if self.uses_touch() && !self.bindings.gestures(action).is_empty() {
            return self.bindings.gesture_spoken(action);
        }
        if self.controller.device() == InputDevice::Controller
            && !self.bindings.pad_chords(action).is_empty()
        {
            self.bindings.pad_spoken(action)
        } else {
            self.bindings.spoken(action)
        }
    }

    /// How to use `action`, as the start of a sentence: "Press Space",
    /// "Press the A button", or on the touch screen "Double tap", "Flick
    /// down with two fingers", "Swipe up and hold". Write prompts with this
    /// rather than "Press {control_name}", which reads wrong for a gesture.
    pub fn control_prompt(&self, action: G::Action) -> String {
        match self.bindings.gestures(action).into_iter().next() {
            Some(gesture) if self.uses_touch() => gesture.instruction(),
            _ => format!("Press {}", self.control_name(action)),
        }
    }

    pub fn push(&mut self, screen: impl State<G> + 'static) {
        self.pending.push(StackOp::Push(Box::new(screen)));
    }

    /// Runs `f`, and every screen it pushes is one the player only passes
    /// through, such as a game's title on the way to one of its tables
    /// pushed straight after: it enters without saying anything, and
    /// speaks again once revealed.
    pub fn passing_through(&mut self, f: impl FnOnce(&mut Self)) {
        let from = self.pending.len();
        f(self);
        for op in self.pending.iter_mut().skip(from) {
            if matches!(op, StackOp::Push(_)) {
                let StackOp::Push(screen) = std::mem::replace(op, StackOp::Pop) else {
                    unreachable!()
                };
                *op = StackOp::PushQuiet(screen);
            }
        }
    }

    /// Close the top screen. The screen revealed announces itself afresh.
    pub fn pop(&mut self) {
        self.pending.push(StackOp::Pop);
    }

    /// Close the top screen without the one revealed saying anything, for
    /// a screen that has already said everything the player needs.
    pub fn pop_quiet(&mut self) {
        self.pending.push(StackOp::PopReveal(Reveal::Quiet));
    }

    /// Close the top screen and hand `result` to the one revealed, which
    /// speaks it first and then its context instead of its whole
    /// announcement: "Via Ames added.", then the menu's current row.
    pub fn pop_with(&mut self, result: impl Into<String>) {
        self.pending
            .push(StackOp::PopReveal(Reveal::With(result.into())));
    }

    /// Close screens until the top one's `State::name` is `name`, which
    /// then announces itself afresh. When no screen on the stack has that
    /// name, nothing is closed and a warning is logged.
    pub fn pop_to(&mut self, name: &str) {
        self.pending
            .push(StackOp::PopTo(name.to_string(), Reveal::Announce));
    }

    /// `pop_to`, with the revealed screen saying nothing, as `pop_quiet`.
    pub fn pop_to_quiet(&mut self, name: &str) {
        self.pending
            .push(StackOp::PopTo(name.to_string(), Reveal::Quiet));
    }

    /// `pop_to`, handing `result` to the revealed screen, as `pop_with`.
    pub fn pop_to_with(&mut self, name: &str, result: impl Into<String>) {
        self.pending.push(StackOp::PopTo(
            name.to_string(),
            Reveal::With(result.into()),
        ));
    }

    pub fn replace(&mut self, screen: impl State<G> + 'static) {
        self.pending.push(StackOp::Replace(Box::new(screen)));
    }

    pub fn reset_to(&mut self, screen: impl State<G> + 'static) {
        self.pending.push(StackOp::Reset(Box::new(screen)));
    }

    pub fn quit(&mut self) {
        self.running = false;
    }

    pub(crate) fn take_pending(&mut self) -> Vec<StackOp<G>> {
        std::mem::take(&mut self.pending)
    }

    pub(crate) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn clear_pending(&mut self) {
        self.pending.clear();
    }
}

/// Room notices kept for a screen to take before the oldest are dropped.
#[cfg(feature = "online")]
const MAX_ROOM_NOTICES: usize = 256;

/// The game's server: `Game::online`, or in a developer build (not made by
/// `hearken release`), `<PREFIX>_ONLINE_URL` when it is set. The test
/// server offers guests and rooms whatever the game's own does, so a game
/// can try them before its server has them.
#[cfg(feature = "online")]
fn online_config<G: Game>() -> Option<crate::online::OnlineConfig> {
    let config = G::online();
    if hearken_replay::BuildId::is_release() || hearken_replay::BuildId::baked().is_some() {
        return config;
    }
    match std::env::var(format!("{}_ONLINE_URL", G::ENV_PREFIX)) {
        Ok(url) if !url.trim().is_empty() => {
            let url = url.trim().to_string();
            // Spoken as its host ("127.0.0.1"), the way a real site is.
            let host = url
                .split("://")
                .nth(1)
                .unwrap_or(&url)
                .split(['/', ':'])
                .next()
                .filter(|h| !h.is_empty())
                .unwrap_or("the test server")
                .to_string();
            let mut test = config.unwrap_or_else(|| crate::online::OnlineConfig::new("", host));
            test.url = url;
            test.guests = true;
            test.rooms = true;
            Some(test)
        }
        _ => config,
    }
}
