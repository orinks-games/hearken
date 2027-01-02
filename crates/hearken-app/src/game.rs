//! What the engine needs to know about one game.

use hearken_audio::acoustics::Scene;
use hearken_audio::{Backend, ClipSource, Vec3};
use hearken_speech::Verbosity;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;

use crate::bindings::Action;
use crate::ctx::Ctx;
use crate::screens::settings::SettingsRow;
use crate::sound::SoundConfig;

pub trait Game: Sized + 'static {
    /// The window title, and the name the game is known by.
    const TITLE: &'static str;
    /// The folder under the platform's local data folder that holds the
    /// settings and the session log. Also names the single-instance lock.
    const DATA_DIR: &'static str;
    /// Prefix of the game's environment overrides: `<PREFIX>_DATA_DIR`,
    /// `<PREFIX>_LOG`, `<PREFIX>_LOG_FILE`, `<PREFIX>_NO_SPEECH`, `<PREFIX>_SPEECH_BACKEND`,
    /// `<PREFIX>_STREAM_TRANSCRIPT`, `<PREFIX>_AUDIO_BACKEND` (`silent` turns sound off),
    /// `<PREFIX>_SOUNDS` (the loose sounds folder). A release made with a
    /// sound pack ignores `<PREFIX>_SOUNDS`, and one made with `seal = true`
    /// ignores `<PREFIX>_DATA_DIR`, so neither can swap in other files.
    const ENV_PREFIX: &'static str;
    /// Whether a release made with `seal = true` still imports plain save
    /// files an older, unsealed version left (`Opened::Legacy`). While this
    /// is true, the vault leaves one small marker outside the data folder,
    /// listing the old saves still to import, so a wiped folder cannot pass
    /// a hand-written plain file off as old saves.
    /// Leave it false (the default) and no marker is ever written; turn it
    /// off once players have had a sealing release.
    const IMPORTS_PLAIN_SAVES: bool = false;

    /// What the game's rules emit. The top screen receives each one in
    /// `State::on_event`.
    type Event;
    /// The game's own state and services, at `ctx.game`.
    type Data;
    /// The game's settings, saved under `"game"` in `settings.json`.
    type Settings: Serialize + DeserializeOwned + Default + Clone;
    /// The controls the player can move to other keys and buttons, from
    /// Settings. `hearken_app::NoAction` when there are none.
    type Action: Action;
    /// The game's own event categories for the verbosity table, or
    /// `hearken_app::NoCategory` for a game with none.
    type Category: hearken_speech::Category;

    /// The events the game's rules produced this frame. Called once per
    /// frame, after input.
    fn pump(_ctx: &mut Ctx<Self>, _dt: f64) -> Vec<Self::Event> {
        Vec::new()
    }

    /// Sees every pumped event before the top screen does: bookkeeping that
    /// must happen whichever screen is open.
    fn observe(_ctx: &mut Ctx<Self>, _event: &Self::Event) {}

    /// Called once when the run ends, before the settings are saved and
    /// speech shuts down.
    fn on_exit(_ctx: &mut Ctx<Self>) {}

    /// The game's own sound configuration: its buses, ducking, spatial model
    /// and UI earcons.
    fn sound() -> SoundConfig {
        SoundConfig::default()
    }

    /// What each event category does at each verbosity level the player can
    /// choose. Empty by default: the game has no categories to speak of.
    fn verbosity() -> Verbosity<Self::Category> {
        Verbosity::NONE
    }

    /// A sound backend the game supplies itself. Runs off the game loop,
    /// while the device opens. `None` uses the engine's own default;
    /// `Some(Err(reason))` reaches the player the same way a failed default
    /// backend would, through the "no sound device" notice.
    fn audio_backend() -> Option<Result<Box<dyn Backend>, String>> {
        None
    }

    /// Sounds the game carries inside itself, such as synthesized
    /// placeholders. A file of the same key in the sounds folder wins, so a
    /// real recording replaces a built-in sound with no code change.
    fn builtin_clips() -> Option<Box<dyn ClipSource>> {
        None
    }

    /// Whether something between the listener and a sound at `pos` should
    /// muffle it. Asked every frame for every positioned sound.
    fn occluded(_data: &Self::Data, _listener: Vec3, _pos: Vec3) -> bool {
        false
    }

    /// The game's acoustic scene (walls, materials, weather), for the
    /// acoustic path: when this gives a scene, positioned sounds are
    /// rendered through it each frame (`Audio::update_acoustic`) and
    /// [`Game::occluded`] is not asked. `None`, the default, keeps the plain
    /// spatial model and `occluded`. Return the same `Arc` while the scene
    /// is unchanged; see `docs/acoustics.md`.
    fn acoustic_scene(_data: &Self::Data) -> Option<Arc<Scene>> {
        None
    }

    /// The game's server for verified runs (`ctx.online`), or `None` for
    /// no online play. A developer build (any build `hearken release` did
    /// not make) takes `<PREFIX>_ONLINE_URL` in its place, to try a local
    /// server.
    #[cfg(feature = "online")]
    fn online() -> Option<crate::online::OnlineConfig> {
        None
    }

    /// Show a separate receive level in Settings for games which expose
    /// live voice. Building a dependency with live enabled is not consent.
    #[cfg(feature = "live")]
    fn live_voice_chat() -> bool {
        false
    }

    /// Chat between the players in a room: the engine's keys (T says a
    /// line, Shift+T reads the chat back) and whether it speaks incoming
    /// lines under the player's chat setting. A game whose keys clash
    /// moves them; one that speaks lines its own way, or has no chat, turns
    /// parts off. `None` leaves chat to the game entirely.
    #[cfg(feature = "online")]
    fn chat() -> Option<crate::chat::ChatConfig> {
        Some(crate::chat::ChatConfig::default())
    }

    /// A player-facing name for another room kind reached through a shared
    /// list or invite code. Unknown kinds keep their server name.
    #[cfg(feature = "online")]
    fn room_label(_kind: &str) -> Option<&'static str> {
        None
    }

    /// Chat for the screen named `top`: by default [`Game::chat`] for
    /// every screen. A collection whose games use different keys moves
    /// them here for the screens of one game.
    #[cfg(feature = "online")]
    fn chat_for(_ctx: &crate::ctx::Ctx<Self>, _top: &str) -> Option<crate::chat::ChatConfig> {
        Self::chat()
    }

    /// The lobby across the whole game: a pulse that shows the player as
    /// here, notices of invites, moves and friends wherever they are, the
    /// notice key, and the Play online screens (`screens::lobby`). `None`
    /// (the default) keeps all of it off. See [`crate::lobby`].
    #[cfg(feature = "online")]
    fn lobby() -> Option<crate::lobby::LobbyConfig<Self>> {
        None
    }

    /// Whether this player has the lobby and chat now. A game that opens
    /// them to some accounts only (testers, say) answers per player; the
    /// answer may change while the game runs. When it is no, the pulse
    /// stops, the notice key is the game's, and the Settings rows for
    /// chat, notices, showing as here and blocked players are left out.
    /// The game's own [`Game::chat_for`] should answer `None` then too.
    #[cfg(feature = "online")]
    fn lobby_open(_ctx: &crate::ctx::Ctx<Self>) -> bool {
        true
    }

    /// Where the game's updates are published, for a released copy to
    /// update itself: GitHub releases, a manifest URL on any HTTPS host, or
    /// a source of the game's own. `None` (the default) offers no updates.
    /// Only a copy `hearken release` built for a game with `update = true`
    /// in its `Cargo.toml` ever checks; see `docs/updates.md`.
    #[cfg(feature = "update")]
    fn updates() -> Option<crate::updates::UpdateConfig> {
        None
    }

    /// Where the game's problem reports go: a relay that emails them to
    /// the developer, with the game log attached. `None` (the default)
    /// takes no reports. See `docs/reports.md`.
    #[cfg(feature = "report")]
    fn reports() -> Option<crate::reports::ReportConfig> {
        None
    }

    /// Where the player is, for a problem report: `("Game", "Tightrope")`,
    /// `("Screen", "driving")`. The first pair is the headline, and goes in
    /// the report's subject. Read as a report starts, and kept with the
    /// crash marker whenever it changes, so a report of a crash names where
    /// the last run was. Empty (the default) says nothing. See
    /// `docs/reports.md`.
    #[cfg(feature = "report")]
    fn report_details(_ctx: &Ctx<Self>) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The game's Discord application, for Rich Presence: friends see
    /// "Playing <the application's name>" and what [`crate::State::presence`] or
    /// [`Game::presence`] reports. `None` (the default) keeps Discord out
    /// entirely. Needs Hearken's `discord` feature to reach Discord.
    fn discord() -> Option<crate::discord::DiscordConfig> {
        None
    }

    /// What Discord shows when no screen on the stack reports a presence:
    /// the game's own fallback, read from `ctx.game`. `None` leaves the
    /// status as it was.
    fn presence(_ctx: &Ctx<Self>) -> Option<crate::discord::Presence> {
        None
    }

    /// Apple Game Center on iPhone and iPad (`ctx.game_center`): sign-in,
    /// achievements, leaderboards, and the native dashboard. `None` (the
    /// default) keeps Game Center off. Needs Hearken's `game-center` feature
    /// to reach GameKit on iOS.
    fn game_center() -> Option<crate::game_center::GameCenterConfig> {
        None
    }

    /// Built-in translation catalogs compiled into the game: `(code, po text)`.
    /// Empty by default. Drop-in files under `lang/` still override these.
    /// See `docs/l10n.md`.
    fn translation_catalogs() -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Language written into a brand-new settings file. Defaults to English.
    /// Return [`hearken_l10n::AUTO`] so a first launch follows the system
    /// locale instead.
    fn default_language() -> &'static str {
        hearken_l10n::ENGLISH
    }

    /// The Settings screen's rows, built-in ones first: a chance to hide,
    /// reorder or add to them. The default keeps every built-in row as is.
    fn settings_rows(_ctx: &Ctx<Self>, rows: Vec<SettingsRow<Self>>) -> Vec<SettingsRow<Self>> {
        rows
    }

    /// Whether Settings opens on a list of categories, such as Speech,
    /// Sound and Controls, each its own screen of rows. Off by default: one
    /// long list. Built-in rows carry their categories (see
    /// [`crate::screens::settings::categories`]); a game's own rows pick one
    /// with [`SettingsRow::in_category`], and rows with none stay on the
    /// first screen.
    fn settings_categories() -> bool {
        false
    }

    /// The game's soundtrack: the pieces a player unlocks and plays from
    /// [`crate::SoundtrackScreen`]. Empty by default. A game whose list
    /// changes as it runs sets it with `ctx.soundtrack.set_tracks`.
    fn soundtrack() -> Vec<crate::soundtrack::Track> {
        Vec::new()
    }

    /// The soundtrack's unlocked ids, read on the first frame and again
    /// before each save, so a read that failed loses nothing. By default from
    /// `soundtrack.json` through the vault, sealed in a sealing release. A
    /// plain `soundtrack.json` is never imported into a sealing release,
    /// whatever `IMPORTS_PLAIN_SAVES` says: no unsealed release wrote one
    /// worth keeping, and a hand-written one would open every track.
    fn load_soundtrack(ctx: &mut Ctx<Self>) -> std::collections::BTreeSet<String> {
        crate::soundtrack::load_from_vault(&mut ctx.vault, false)
    }

    /// Saves the soundtrack's unlocked ids, each time one is unlocked: true
    /// once they are safely stored. A save that returns false is tried
    /// again every few seconds, and once more as the game closes. By
    /// default to `soundtrack.json` through the vault.
    fn save_soundtrack(ctx: &mut Ctx<Self>, unlocked: &std::collections::BTreeSet<String>) -> bool {
        crate::soundtrack::save_to_vault(&mut ctx.vault, unlocked)
    }
}
