//! Apple Game Center on iPhone and iPad (`ctx.game_center`).
//!
//! A game opts in with [`crate::Game::game_center`] and enables Hearken's
//! `game-center` feature in its iOS build. Off iOS, without the feature, or in
//! tests and agent sessions, `ctx.game_center` stays dormant and every call is
//! a safe no-op.
//!
//! Standalone games that do not use `hearken-app`'s `Ctx`/`App` shell can use
//! [`hearken_game_center::GameCenter`] directly through `hearken::game_center`
//! or the `hearken-game-center` crate.

pub use hearken_game_center::{
    decode_wire_event, AccessPointLocation, AchievementProgress, AuthState, DashboardPage,
    FakeBackend, FakeState, GameCenter, GameCenterBackend, GameCenterEvent, LeaderboardEntry,
    LeaderboardPage, LeaderboardScope, LeaderboardTimeScope, NoopBackend, PlayerInfo,
    ScoreSubmission,
};

/// Configuration returned by [`crate::Game::game_center`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameCenterConfig {
    /// Start local-player authentication automatically at launch. On by default.
    pub authenticate_at_start: bool,
    /// Show GameKit's floating Access Point button. Off by default so it does
    /// not interfere with direct-touch VoiceOver areas unless requested.
    pub show_access_point: bool,
    /// Corner for the Access Point button when `show_access_point` is true.
    pub access_point_location: AccessPointLocation,
}

impl Default for GameCenterConfig {
    fn default() -> Self {
        GameCenterConfig {
            authenticate_at_start: true,
            show_access_point: false,
            access_point_location: AccessPointLocation::TopLeading,
        }
    }
}

impl GameCenterConfig {
    /// Default configuration: authenticates at launch, Access Point hidden.
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait for the game to call `ctx.game_center.authenticate()` itself
    /// instead of starting sign-in at launch.
    pub fn manual_auth(mut self) -> Self {
        self.authenticate_at_start = false;
        self
    }

    /// Show GameKit's floating Access Point button at the given corner.
    pub fn with_access_point(mut self, location: AccessPointLocation) -> Self {
        self.show_access_point = true;
        self.access_point_location = location;
        self
    }
}

/// Start the native Game Center bridge according to `config`.
pub(crate) fn start(config: &GameCenterConfig) -> GameCenter {
    let mut gc = GameCenter::native();
    if !gc.is_available() {
        return gc;
    }
    if config.show_access_point {
        gc.set_access_point(true, config.access_point_location);
    }
    if config.authenticate_at_start {
        gc.authenticate();
    }
    gc
}
