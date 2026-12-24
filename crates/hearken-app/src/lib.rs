//! The shell of an audio-first, screen-reader-first game.
//!
//! Extracted from Lucky Break Casino (commit a101970) and Freight Fate (commit c5d3ef8d).

#[cfg(feature = "agent-server")]
pub mod agent_server;
pub mod app;
pub mod bindings;
#[cfg(feature = "online")]
pub mod chat;
pub mod clock;
pub mod commentary;
pub mod controller;
pub mod ctx;
pub mod discord;
pub mod game;
pub mod game_center;
pub mod held_keys;
pub mod input;
pub mod language;
#[cfg(feature = "online")]
pub mod lobby;
pub mod logging;
pub mod menu;
#[cfg(feature = "online")]
pub mod online;
#[cfg(feature = "live")]
pub use hearken_comms as comms;
pub mod pad_keys;
pub mod paths;
pub mod phase;
pub mod platform;
#[cfg(feature = "report")]
pub mod reports;
pub mod run;
pub mod screens;
pub mod sdl_shell;
pub mod settings;
pub mod shell;
pub mod single_instance;
pub mod sound;
pub mod soundtrack;
pub mod speech_delivery;
pub mod speech_hold;
pub mod state;
pub mod status_key;
#[cfg(feature = "online")]
pub mod sync;
#[cfg(feature = "testing")]
pub mod testing;
pub mod text;
pub mod touch;
#[cfg(feature = "update")]
pub mod updates;
pub mod visuals;

pub use app::App;
pub use bindings::{Action, Chord, KeyBindings, NoAction, PadChord};
#[cfg(feature = "online")]
pub use chat::{ChatConfig, ChatLevel};
pub use clock::LocalTime;
pub use commentary::{Commentary, Line};
pub use controller::rumble;
pub use controller::{ControllerManager, InputDevice};
pub use ctx::{Ctx, CHANGES_CAP, PHASE_TARGET, SCREENS_TARGET, TRANSCRIPT_CAP, TRANSCRIPT_TARGET};
pub use discord::{Discord, DiscordConfig, Presence};
pub use game::Game;
pub use game_center::{GameCenter, GameCenterConfig};
pub use hearken_audio as audio;
#[cfg(feature = "kira")]
pub use hearken_audio::KiraBackend;
pub use hearken_audio::{
    Audio, Backend, BackendError, Bus, Call, Channel, ClipSource, Fades, LayeredClips, Listener,
    LiveSound, LoopRegion, LooseClips, MadeClips, MemoryClips, Mix, Recorder, RecordingBackend,
    SilentBackend, Sound, Source, SpatialConfig, Take, TakeEvent, TakeState, Vec3,
};
pub use hearken_l10n as l10n;
/// Problem reports, without the engine: the report, its limits, sending.
#[cfg(feature = "report")]
pub use hearken_report as report;
#[cfg(feature = "online")]
pub use hearken_rooms as rooms;
pub use hearken_seal as seal;
pub use hearken_seal::{Opened, Tamper, Vault};
pub use hearken_speech::{
    Category, EventPriority, Level, NoCategory, PacerConfig, Rule, Verbosity,
};
pub use hearken_synth as synth;
/// Signed updates, without the engine: sources, keys, manifests, checks.
#[cfg(feature = "update")]
pub use hearken_update as update;
pub use held_keys::HeldKeys;
pub use input::{controller_key_map, ControllerAxis, ControllerButton, InputEvent, Key, Mods};
#[cfg(feature = "online")]
pub use lobby::{LobbyConfig, NoticeLevel, NoticeState};
#[cfg(feature = "online")]
pub use online::{Connect, Online, OnlineConfig, OnlineError, Plan, Ticket};
pub use pad_keys::{PadKey, PadKeys};
pub use paths::Paths;
pub use phase::{Phase, Phases};
#[cfg(feature = "report")]
pub use reports::{ReportConfig, Reports};
pub use run::{already_running_line, run};
pub use screens::SettingsRow;
pub use sdl_shell::SdlShell;
pub use settings::{
    default_volume, AudioSettings, ControllerSettings, DiscordSettings, MenuSettings,
    OnlineSettings, ReportSettings, Settings, TouchSettings, UpdateSettings,
};
pub use shell::{HeadlessShell, Shell, FRAME_SECONDS};
pub use sound::{SoundConfig, UiSound, UiSounds, BUS_LABELS};
pub use soundtrack::{
    Performer, Piece, Replay, Soundtrack, SoundtrackScreen, Stems, TakePerformer, Track, Variation,
    Variety,
};
pub use speech_delivery::SayEvent;
pub use speech_hold::{SpeechHold, SpeechHoldState};
pub use state::{Reveal, StackOp, State};
pub use status_key::StatusKey;
#[cfg(feature = "testing")]
pub use testing::Headless;
pub use touch::{Direction, Gesture, Haptic, Recognizer, TouchMode, Tuning};
#[cfg(feature = "update")]
pub use updates::{UpdateConfig, Updates};
