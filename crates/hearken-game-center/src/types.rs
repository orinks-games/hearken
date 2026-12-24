//! Data types and events for Apple Game Center.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Information about the signed-in Game Center player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerInfo {
    /// Player identifier scoped to this game (`GKPlayer.gamePlayerID`).
    pub game_player_id: String,
    /// Player identifier scoped to the developer team (`GKPlayer.teamPlayerID`).
    pub team_player_id: String,
    /// Display name suitable for UI and spoken announcements.
    pub display_name: String,
    /// Player's Game Center alias / nickname.
    pub alias: String,
    /// Whether the account is marked as underage by Apple.
    pub is_underage: bool,
}

/// Explicit authentication state machine for Game Center.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AuthState {
    /// Game Center is unavailable (off iOS, built without the `ios` feature,
    /// or kept dormant in tests / agent sessions).
    #[default]
    Unavailable,
    /// Available, but authentication has not been started yet.
    Unauthenticated,
    /// Waiting on GameKit's `authenticateHandler`.
    Authenticating,
    /// Signed in as the given local player.
    Authenticated(PlayerInfo),
    /// Authentication failed or was cancelled by the player.
    Failed(String),
}

impl AuthState {
    /// Whether Game Center is available on this runtime.
    pub fn is_available(&self) -> bool {
        !matches!(self, AuthState::Unavailable)
    }

    /// Whether the local player is signed in.
    pub fn is_authenticated(&self) -> bool {
        matches!(self, AuthState::Authenticated(_))
    }

    /// The signed-in player, if authenticated.
    pub fn player(&self) -> Option<&PlayerInfo> {
        match self {
            AuthState::Authenticated(info) => Some(info),
            _ => None,
        }
    }
}

/// Progress toward a Game Center achievement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AchievementProgress {
    /// Achievement identifier configured in App Store Connect.
    pub id: String,
    /// Completion percentage in `0.0..=100.0`.
    pub percent_complete: f64,
    /// Whether the achievement is complete (`percent_complete >= 100.0`).
    #[serde(default)]
    pub completed: bool,
    /// Whether GameKit shows its system banner when completed.
    #[serde(default = "default_show_banner")]
    pub show_banner: bool,
}

fn default_show_banner() -> bool {
    true
}

impl AchievementProgress {
    /// Progress entry with percentage clamped to `0.0..=100.0`.
    pub fn new(id: impl Into<String>, percent_complete: f64, show_banner: bool) -> Self {
        let clamped = if percent_complete.is_nan() {
            0.0
        } else {
            percent_complete.clamp(0.0, 100.0)
        };
        AchievementProgress {
            id: id.into(),
            percent_complete: clamped,
            completed: clamped >= 100.0,
            show_banner,
        }
    }

    /// A 100% unlocked achievement that shows GameKit's completion banner.
    pub fn unlocked(id: impl Into<String>) -> Self {
        Self::new(id, 100.0, true)
    }

    /// A 100% unlocked achievement with the completion banner suppressed
    /// (useful when syncing previously earned local achievements on sign-in).
    pub fn unlocked_silent(id: impl Into<String>) -> Self {
        Self::new(id, 100.0, false)
    }
}

/// A score to submit to a Game Center leaderboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreSubmission {
    /// Leaderboard identifier configured in App Store Connect.
    pub leaderboard_id: String,
    /// Raw integer score in the leaderboard's configured units.
    pub score: i64,
    /// Optional developer-defined context bits stored alongside the score.
    pub context: u64,
}

impl ScoreSubmission {
    pub fn new(leaderboard_id: impl Into<String>, score: i64) -> Self {
        ScoreSubmission {
            leaderboard_id: leaderboard_id.into(),
            score,
            context: 0,
        }
    }

    pub fn with_context(mut self, context: u64) -> Self {
        self.context = context;
        self
    }
}

/// Which players to include when loading leaderboard entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeaderboardScope {
    #[default]
    Global,
    FriendsOnly,
}

impl LeaderboardScope {
    #[cfg_attr(not(all(target_os = "ios", feature = "ios")), allow(dead_code))]
    pub(crate) fn to_ffi(self) -> i32 {
        match self {
            LeaderboardScope::Global => 0,
            LeaderboardScope::FriendsOnly => 1,
        }
    }
}

/// Time window for leaderboard queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeaderboardTimeScope {
    Today,
    Week,
    #[default]
    AllTime,
}

impl LeaderboardTimeScope {
    #[cfg_attr(not(all(target_os = "ios", feature = "ios")), allow(dead_code))]
    pub(crate) fn to_ffi(self) -> i32 {
        match self {
            LeaderboardTimeScope::Today => 0,
            LeaderboardTimeScope::Week => 1,
            LeaderboardTimeScope::AllTime => 2,
        }
    }
}

/// One row from a Game Center leaderboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaderboardEntry {
    pub rank: i64,
    pub score: i64,
    pub formatted_score: String,
    pub context: u64,
    pub player_display_name: String,
    pub game_player_id: String,
    pub is_local_player: bool,
}

/// A loaded page of leaderboard entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaderboardPage {
    pub leaderboard_id: String,
    pub local_player_entry: Option<LeaderboardEntry>,
    pub entries: Vec<LeaderboardEntry>,
    pub total_player_count: i64,
}

/// Which page of the native Game Center dashboard to open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DashboardPage {
    #[default]
    Default,
    Leaderboards,
    /// Open directly to a specific leaderboard by its App Store Connect ID.
    Leaderboard(String),
    Achievements,
    LocalPlayerProfile,
}

/// Corner of the screen for GameKit's floating Access Point button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccessPointLocation {
    #[default]
    TopLeading,
    TopTrailing,
    BottomLeading,
    BottomTrailing,
}

impl AccessPointLocation {
    #[cfg_attr(not(all(target_os = "ios", feature = "ios")), allow(dead_code))]
    pub(crate) fn to_ffi(self) -> i32 {
        match self {
            AccessPointLocation::TopLeading => 0,
            AccessPointLocation::TopTrailing => 1,
            AccessPointLocation::BottomLeading => 2,
            AccessPointLocation::BottomTrailing => 3,
        }
    }
}

/// Events produced asynchronously by GameKit and drained on the game loop.
#[derive(Clone, Debug, PartialEq)]
pub enum GameCenterEvent {
    Authenticated(PlayerInfo),
    AuthFailed(String),
    AchievementReported {
        id: String,
        percent_complete: f64,
        error: Option<String>,
    },
    AchievementsLoaded(Result<Vec<AchievementProgress>, String>),
    AchievementsReset(Result<(), String>),
    ScoreSubmitted {
        leaderboard_id: String,
        score: i64,
        error: Option<String>,
    },
    ScoresLoaded(Result<LeaderboardPage, String>),
    DashboardOpened,
    DashboardClosed,
}

/// Decodes a JSON event object emitted by `ios/hk_game_center.m`.
pub fn decode_wire_event(json: &str) -> Result<GameCenterEvent, String> {
    let val: Value =
        serde_json::from_str(json).map_err(|e| format!("invalid Game Center event JSON: {e}"))?;
    let kind = val
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Game Center event missing type".to_string())?;

    let opt_err = |v: &Value| -> Option<String> {
        v.get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };

    match kind {
        "authenticated" => Ok(GameCenterEvent::Authenticated(PlayerInfo {
            game_player_id: val
                .get("game_player_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            team_player_id: val
                .get("team_player_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            display_name: val
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            alias: val
                .get("alias")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            is_underage: val
                .get("is_underage")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })),
        "auth_failed" => Ok(GameCenterEvent::AuthFailed(
            opt_err(&val).unwrap_or_else(|| "Game Center authentication failed.".to_string()),
        )),
        "achievement_reported" => Ok(GameCenterEvent::AchievementReported {
            id: val
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            percent_complete: val
                .get("percent_complete")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            error: opt_err(&val),
        }),
        "achievements_loaded" => {
            if let Some(err) = opt_err(&val) {
                return Ok(GameCenterEvent::AchievementsLoaded(Err(err)));
            }
            let items = val
                .get("achievements")
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            let list: Vec<AchievementProgress> = serde_json::from_value(items)
                .map_err(|e| format!("invalid achievements_loaded payload: {e}"))?;
            Ok(GameCenterEvent::AchievementsLoaded(Ok(list)))
        }
        "achievements_reset" => match opt_err(&val) {
            Some(err) => Ok(GameCenterEvent::AchievementsReset(Err(err))),
            None => Ok(GameCenterEvent::AchievementsReset(Ok(()))),
        },
        "score_submitted" => Ok(GameCenterEvent::ScoreSubmitted {
            leaderboard_id: val
                .get("leaderboard_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            score: val.get("score").and_then(Value::as_i64).unwrap_or(0),
            error: opt_err(&val),
        }),
        "scores_loaded" => {
            if let Some(err) = opt_err(&val) {
                return Ok(GameCenterEvent::ScoresLoaded(Err(err)));
            }
            let leaderboard_id = val
                .get("leaderboard_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let local_player_entry = match val.get("local_player_entry") {
                Some(v) if !v.is_null() => Some(
                    serde_json::from_value(v.clone())
                        .map_err(|e| format!("invalid local_player_entry: {e}"))?,
                ),
                _ => None,
            };
            let entries: Vec<LeaderboardEntry> = serde_json::from_value(
                val.get("entries")
                    .cloned()
                    .unwrap_or(Value::Array(Vec::new())),
            )
            .map_err(|e| format!("invalid leaderboard entries: {e}"))?;
            let total_player_count = val
                .get("total_player_count")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            Ok(GameCenterEvent::ScoresLoaded(Ok(LeaderboardPage {
                leaderboard_id,
                local_player_entry,
                entries,
                total_player_count,
            })))
        }
        "dashboard_opened" => Ok(GameCenterEvent::DashboardOpened),
        "dashboard_closed" => Ok(GameCenterEvent::DashboardClosed),
        other => Err(format!("unknown Game Center event type: {other}")),
    }
}
