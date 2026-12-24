//! Apple Game Center (GameKit) bridge for iPhone and iPad games.
//!
//! Off iOS (or when built without the `ios` feature), [`GameCenter::native`]
//! returns a dormant bridge whose methods are safe no-ops, so games call the
//! same API on every platform without `#[cfg(target_os = "ios")]` scatter.
//!
//! All GameKit work is asynchronous and never blocks the game loop:
//! - Call [`GameCenter::authenticate`] once the window is up.
//! - Report achievements or submit scores at any time; calls made while
//!   authentication is still in flight are queued (bounded) and flushed once
//!   sign-in succeeds.
//! - Drain results each frame with [`GameCenter::poll`] (standalone callers)
//!   or [`GameCenter::tick`] + [`GameCenter::take_events`] (inside an engine
//!   loop).

pub mod backend;
#[cfg(all(target_os = "ios", feature = "ios"))]
mod ios;
pub mod types;

use std::collections::VecDeque;

pub use backend::{FakeBackend, FakeState, GameCenterBackend, NoopBackend};
pub use types::{
    decode_wire_event, AccessPointLocation, AchievementProgress, AuthState, DashboardPage,
    GameCenterEvent, LeaderboardEntry, LeaderboardPage, LeaderboardScope, LeaderboardTimeScope,
    PlayerInfo, ScoreSubmission,
};

/// Maximum queued achievement writes held while authentication is in flight.
const MAX_PENDING_ACHIEVEMENTS: usize = 256;
/// Maximum queued score submissions held while authentication is in flight.
const MAX_PENDING_SCORES: usize = 64;
/// Maximum unread events buffered in [`GameCenter::inbox`].
const MAX_INBOX_EVENTS: usize = 256;

/// Game Center controller: manages authentication state, pre-auth write
/// queuing, and event delivery over a [`GameCenterBackend`].
pub struct GameCenter {
    backend: Box<dyn GameCenterBackend>,
    auth_state: AuthState,
    pending_achievements: Vec<AchievementProgress>,
    pending_scores: VecDeque<ScoreSubmission>,
    inbox: VecDeque<GameCenterEvent>,
}

impl Default for GameCenter {
    fn default() -> Self {
        Self::dormant()
    }
}

impl GameCenter {
    /// A dormant bridge that never touches GameKit.
    pub fn dormant() -> Self {
        Self::with_backend(Box::new(NoopBackend))
    }

    /// The platform's native bridge: live GameKit on iOS with the `ios`
    /// feature enabled, dormant everywhere else.
    pub fn native() -> Self {
        #[cfg(all(target_os = "ios", feature = "ios"))]
        {
            Self::with_backend(Box::new(ios::IosBackend::new()))
        }
        #[cfg(not(all(target_os = "ios", feature = "ios")))]
        {
            Self::dormant()
        }
    }

    /// Wrap a custom backend (such as [`FakeBackend`] in tests).
    pub fn with_backend(backend: Box<dyn GameCenterBackend>) -> Self {
        let auth_state = if backend.is_available() {
            AuthState::Unauthenticated
        } else {
            AuthState::Unavailable
        };
        GameCenter {
            backend,
            auth_state,
            pending_achievements: Vec::new(),
            pending_scores: VecDeque::new(),
            inbox: VecDeque::new(),
        }
    }

    /// Whether Game Center is available on this runtime.
    pub fn is_available(&self) -> bool {
        self.auth_state.is_available()
    }

    /// Current authentication state.
    pub fn auth_state(&self) -> &AuthState {
        &self.auth_state
    }

    /// Whether the local player is signed in to Game Center.
    pub fn is_authenticated(&self) -> bool {
        self.auth_state.is_authenticated()
    }

    /// Signed-in player details, if authenticated.
    pub fn player(&self) -> Option<&PlayerInfo> {
        self.auth_state.player()
    }

    /// Start or retry local-player authentication.
    ///
    /// Safe to call on any platform; does nothing when unavailable or already
    /// authenticating / authenticated.
    pub fn authenticate(&mut self) {
        match self.auth_state {
            AuthState::Unavailable | AuthState::Authenticating | AuthState::Authenticated(_) => {}
            AuthState::Unauthenticated | AuthState::Failed(_) => {
                self.auth_state = AuthState::Authenticating;
                self.backend.authenticate();
            }
        }
    }

    /// Report progress toward one achievement (`percent_complete` is clamped
    /// to `0.0..=100.0`).
    pub fn report_achievement(
        &mut self,
        id: impl Into<String>,
        percent_complete: f64,
        show_banner: bool,
    ) {
        let progress = AchievementProgress::new(id, percent_complete, show_banner);
        self.report_achievements(std::slice::from_ref(&progress));
    }

    /// Unlock an achievement at 100% and show GameKit's completion banner.
    pub fn unlock_achievement(&mut self, id: impl Into<String>) {
        self.report_achievement(id, 100.0, true);
    }

    /// Unlock an achievement at 100% without showing GameKit's banner (for
    /// backfilling previously earned local achievements on sign-in).
    pub fn unlock_achievement_silent(&mut self, id: impl Into<String>) {
        self.report_achievement(id, 100.0, false);
    }

    /// Report a batch of achievements.
    ///
    /// Empty IDs are skipped. If authentication is still in flight, entries
    /// are queued (deduplicated by ID, keeping the highest percentage) and
    /// flushed automatically once sign-in completes.
    pub fn report_achievements(&mut self, achievements: &[AchievementProgress]) {
        let valid: Vec<AchievementProgress> = achievements
            .iter()
            .filter(|a| !a.id.trim().is_empty())
            .map(|a| AchievementProgress::new(a.id.clone(), a.percent_complete, a.show_banner))
            .collect();
        if valid.is_empty() {
            return;
        }
        match self.auth_state {
            AuthState::Authenticated(_) => {
                self.backend.report_achievements(&valid);
            }
            AuthState::Authenticating => {
                for item in valid {
                    self.queue_achievement(item);
                }
            }
            AuthState::Unavailable | AuthState::Unauthenticated | AuthState::Failed(_) => {}
        }
    }

    /// Load the local player's achievement progress from Game Center.
    /// Result arrives as [`GameCenterEvent::AchievementsLoaded`].
    pub fn load_achievements(&mut self) {
        if self.is_authenticated() {
            self.backend.load_achievements();
        }
    }

    /// Reset all achievements for the local player (for development/testing).
    /// Result arrives as [`GameCenterEvent::AchievementsReset`].
    pub fn reset_achievements(&mut self) {
        if self.is_authenticated() {
            self.backend.reset_achievements();
        }
    }

    /// Submit a score to a Game Center leaderboard (with context `0`).
    pub fn submit_score(&mut self, leaderboard_id: impl Into<String>, score: i64) {
        self.submit_score_with_context(leaderboard_id, score, 0);
    }

    /// Submit a score with a custom 64-bit context value.
    ///
    /// If authentication is still in flight, the submission is queued and
    /// flushed once sign-in completes.
    pub fn submit_score_with_context(
        &mut self,
        leaderboard_id: impl Into<String>,
        score: i64,
        context: u64,
    ) {
        let leaderboard_id = leaderboard_id.into();
        if leaderboard_id.trim().is_empty() {
            return;
        }
        let submission = ScoreSubmission::new(leaderboard_id, score).with_context(context);
        match self.auth_state {
            AuthState::Authenticated(_) => {
                self.backend.submit_score(&submission);
            }
            AuthState::Authenticating => {
                if self.pending_scores.len() >= MAX_PENDING_SCORES {
                    self.pending_scores.pop_front();
                }
                self.pending_scores.push_back(submission);
            }
            AuthState::Unavailable | AuthState::Unauthenticated | AuthState::Failed(_) => {}
        }
    }

    /// Load a page of leaderboard scores. `range` is `(start_rank, count)`
    /// with 1-based `start_rank` and `count` clamped to `1..=100`.
    /// Result arrives as [`GameCenterEvent::ScoresLoaded`].
    pub fn load_scores(
        &mut self,
        leaderboard_id: &str,
        scope: LeaderboardScope,
        time_scope: LeaderboardTimeScope,
        range: (u32, u32),
    ) {
        if !self.is_authenticated() || leaderboard_id.trim().is_empty() {
            return;
        }
        let start = range.0.max(1);
        let count = range.1.clamp(1, 100);
        self.backend
            .load_scores(leaderboard_id, scope, time_scope, (start, count));
    }

    /// Present the native Game Center dashboard overlay.
    pub fn show_dashboard(&mut self, page: DashboardPage) {
        if self.is_authenticated() {
            self.backend.show_dashboard(&page);
        }
    }

    /// Show or hide GameKit's floating Access Point button.
    pub fn set_access_point(&mut self, visible: bool, location: AccessPointLocation) {
        if self.is_available() {
            self.backend.set_access_point(visible, location);
        }
    }

    /// Drain backend events, advance [`AuthState`], flush queued writes on
    /// authentication, and buffer events in the inbox for [`Self::take_events`].
    pub fn tick(&mut self) {
        let events = self.backend.poll_events();
        for event in events {
            match &event {
                GameCenterEvent::Authenticated(player) => {
                    log::info!("game_center: signed in as {}", player.display_name);
                    self.auth_state = AuthState::Authenticated(player.clone());
                    self.flush_pending();
                }
                GameCenterEvent::AuthFailed(reason) => {
                    log::info!("game_center: not signed in: {reason}");
                    self.auth_state = AuthState::Failed(reason.clone());
                    self.pending_achievements.clear();
                    self.pending_scores.clear();
                }
                GameCenterEvent::AchievementReported {
                    id,
                    error: Some(err),
                    ..
                } => {
                    log::warn!("game_center: failed to report achievement {id}: {err}");
                }
                GameCenterEvent::ScoreSubmitted {
                    leaderboard_id,
                    error: Some(err),
                    ..
                } => {
                    log::warn!("game_center: failed to submit score to {leaderboard_id}: {err}");
                }
                _ => {}
            }
            if self.inbox.len() >= MAX_INBOX_EVENTS {
                self.inbox.pop_front();
            }
            self.inbox.push_back(event);
        }
    }

    /// Return all events buffered since the last call.
    pub fn take_events(&mut self) -> Vec<GameCenterEvent> {
        self.inbox.drain(..).collect()
    }

    /// Convenience for standalone callers: runs [`Self::tick`] and returns
    /// every event in one call.
    pub fn poll(&mut self) -> Vec<GameCenterEvent> {
        self.tick();
        self.take_events()
    }

    fn queue_achievement(&mut self, item: AchievementProgress) {
        if let Some(existing) = self
            .pending_achievements
            .iter_mut()
            .find(|a| a.id == item.id)
        {
            if item.percent_complete > existing.percent_complete {
                existing.percent_complete = item.percent_complete;
                existing.completed = item.completed;
            }
            existing.show_banner |= item.show_banner;
            return;
        }
        if self.pending_achievements.len() < MAX_PENDING_ACHIEVEMENTS {
            self.pending_achievements.push(item);
        }
    }

    fn flush_pending(&mut self) {
        if !self.pending_achievements.is_empty() {
            let batch = std::mem::take(&mut self.pending_achievements);
            self.backend.report_achievements(&batch);
        }
        while let Some(score) = self.pending_scores.pop_front() {
            self.backend.submit_score(&score);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_player() -> PlayerInfo {
        PlayerInfo {
            game_player_id: "G:12345".into(),
            team_player_id: "T:67890".into(),
            display_name: "Orinks".into(),
            alias: "Orinks".into(),
            is_underage: false,
        }
    }

    #[test]
    fn dormant_bridge_is_unavailable_and_ignores_calls() {
        let mut gc = GameCenter::dormant();
        assert!(!gc.is_available());
        assert!(!gc.is_authenticated());
        assert_eq!(gc.auth_state(), &AuthState::Unavailable);

        gc.authenticate();
        gc.unlock_achievement("first_delivery");
        gc.submit_score("top_miles", 1000);
        gc.show_dashboard(DashboardPage::Achievements);
        assert!(gc.poll().is_empty());
        assert_eq!(gc.auth_state(), &AuthState::Unavailable);
    }

    #[test]
    fn auth_state_machine_and_pending_writes_flush_on_sign_in() {
        let fake = FakeBackend::new();
        let state = fake.state();
        let mut gc = GameCenter::with_backend(Box::new(fake.clone()));

        assert!(gc.is_available());
        assert_eq!(gc.auth_state(), &AuthState::Unauthenticated);

        gc.authenticate();
        assert_eq!(gc.auth_state(), &AuthState::Authenticating);
        assert_eq!(state.lock().unwrap().auth_calls, 1);

        // Duplicate authenticate while already authenticating is a no-op.
        gc.authenticate();
        assert_eq!(state.lock().unwrap().auth_calls, 1);

        // Writes while authenticating are queued and deduplicated.
        gc.report_achievement("haul_100", 40.0, false);
        gc.report_achievement("haul_100", 85.0, true);
        gc.report_achievement("haul_100", 50.0, false);
        gc.unlock_achievement("first_delivery");
        gc.submit_score_with_context("total_miles", 5000, 42);
        assert!(state.lock().unwrap().reported_achievements.is_empty());
        assert!(state.lock().unwrap().submitted_scores.is_empty());

        // Authentication succeeds -> queued writes flush.
        let player = sample_player();
        fake.push_event(GameCenterEvent::Authenticated(player.clone()));
        let events = gc.poll();
        assert_eq!(events, vec![GameCenterEvent::Authenticated(player.clone())]);
        assert!(gc.is_authenticated());
        assert_eq!(gc.player(), Some(&player));

        let guard = state.lock().unwrap();
        assert_eq!(guard.reported_achievements.len(), 2);
        assert_eq!(guard.reported_achievements[0].id, "haul_100");
        assert_eq!(guard.reported_achievements[0].percent_complete, 85.0);
        assert!(guard.reported_achievements[0].show_banner);
        assert_eq!(guard.reported_achievements[1].id, "first_delivery");
        assert_eq!(guard.reported_achievements[1].percent_complete, 100.0);
        assert_eq!(guard.submitted_scores.len(), 1);
        assert_eq!(guard.submitted_scores[0].leaderboard_id, "total_miles");
        assert_eq!(guard.submitted_scores[0].score, 5000);
        assert_eq!(guard.submitted_scores[0].context, 42);
    }

    #[test]
    fn auth_failure_drops_pending_writes_and_allows_retry() {
        let fake = FakeBackend::new();
        let state = fake.state();
        let mut gc = GameCenter::with_backend(Box::new(fake.clone()));

        gc.authenticate();
        gc.unlock_achievement("first_delivery");
        gc.submit_score("top_miles", 100);

        fake.push_event(GameCenterEvent::AuthFailed("cancelled".into()));
        let events = gc.poll();
        assert_eq!(
            events,
            vec![GameCenterEvent::AuthFailed("cancelled".into())]
        );
        assert_eq!(gc.auth_state(), &AuthState::Failed("cancelled".into()));
        assert!(state.lock().unwrap().reported_achievements.is_empty());
        assert!(state.lock().unwrap().submitted_scores.is_empty());

        // Retry authentication after failure works.
        gc.authenticate();
        assert_eq!(gc.auth_state(), &AuthState::Authenticating);
        assert_eq!(state.lock().unwrap().auth_calls, 2);
    }

    #[test]
    fn percent_complete_is_clamped_and_empty_ids_are_ignored() {
        let fake = FakeBackend::new();
        let state = fake.state();
        let mut gc = GameCenter::with_backend(Box::new(fake.clone()));

        gc.authenticate();
        fake.push_event(GameCenterEvent::Authenticated(sample_player()));
        gc.poll();

        gc.report_achievement("", 100.0, true);
        gc.report_achievement("   ", 50.0, true);
        gc.report_achievement("over", 250.0, true);
        gc.report_achievement("under", -10.0, false);
        gc.report_achievement("nan", f64::NAN, false);
        gc.submit_score("", 999);

        let guard = state.lock().unwrap();
        assert_eq!(guard.reported_achievements.len(), 3);
        assert_eq!(guard.reported_achievements[0].percent_complete, 100.0);
        assert!(guard.reported_achievements[0].completed);
        assert_eq!(guard.reported_achievements[1].percent_complete, 0.0);
        assert!(!guard.reported_achievements[1].completed);
        assert_eq!(guard.reported_achievements[2].percent_complete, 0.0);
        assert!(guard.submitted_scores.is_empty());
    }

    #[test]
    fn dashboard_and_score_loading_require_authentication() {
        let fake = FakeBackend::new();
        let state = fake.state();
        let mut gc = GameCenter::with_backend(Box::new(fake.clone()));

        gc.show_dashboard(DashboardPage::Leaderboards);
        gc.load_scores(
            "daily_score",
            LeaderboardScope::Global,
            LeaderboardTimeScope::Today,
            (0, 500),
        );
        assert!(state.lock().unwrap().shown_dashboards.is_empty());
        assert!(state.lock().unwrap().loaded_scores.is_empty());

        gc.authenticate();
        fake.push_event(GameCenterEvent::Authenticated(sample_player()));
        gc.poll();

        gc.show_dashboard(DashboardPage::Leaderboard("daily_score".into()));
        gc.load_scores(
            "daily_score",
            LeaderboardScope::FriendsOnly,
            LeaderboardTimeScope::Week,
            (0, 500),
        );
        gc.set_access_point(true, AccessPointLocation::TopTrailing);

        let guard = state.lock().unwrap();
        assert_eq!(
            guard.shown_dashboards,
            vec![DashboardPage::Leaderboard("daily_score".into())]
        );
        assert_eq!(
            guard.loaded_scores,
            vec![(
                "daily_score".into(),
                LeaderboardScope::FriendsOnly,
                LeaderboardTimeScope::Week,
                (1, 100),
            )]
        );
        assert_eq!(
            guard.access_point,
            Some((true, AccessPointLocation::TopTrailing))
        );
    }

    #[test]
    fn wire_event_decoder_parses_all_ios_shim_payloads() {
        let ev = decode_wire_event(
            r#"{"type":"authenticated","game_player_id":"G:1","team_player_id":"T:2","display_name":"Josh","alias":"Orinks","is_underage":false}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            GameCenterEvent::Authenticated(PlayerInfo {
                game_player_id: "G:1".into(),
                team_player_id: "T:2".into(),
                display_name: "Josh".into(),
                alias: "Orinks".into(),
                is_underage: false,
            })
        );

        let ev = decode_wire_event(r#"{"type":"auth_failed","error":"not signed in"}"#).unwrap();
        assert_eq!(ev, GameCenterEvent::AuthFailed("not signed in".into()));

        let ev = decode_wire_event(
            r#"{"type":"achievement_reported","id":"a1","percent_complete":100.0,"error":null}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            GameCenterEvent::AchievementReported {
                id: "a1".into(),
                percent_complete: 100.0,
                error: None,
            }
        );

        let ev = decode_wire_event(
            r#"{"type":"achievements_loaded","achievements":[{"id":"a1","percent_complete":100.0,"completed":true,"show_banner":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            GameCenterEvent::AchievementsLoaded(Ok(vec![AchievementProgress {
                id: "a1".into(),
                percent_complete: 100.0,
                completed: true,
                show_banner: true,
            }]))
        );

        let ev = decode_wire_event(r#"{"type":"achievements_reset","error":null}"#).unwrap();
        assert_eq!(ev, GameCenterEvent::AchievementsReset(Ok(())));

        let ev = decode_wire_event(
            r#"{"type":"score_submitted","leaderboard_id":"lb1","score":4200,"error":null}"#,
        )
        .unwrap();
        assert_eq!(
            ev,
            GameCenterEvent::ScoreSubmitted {
                leaderboard_id: "lb1".into(),
                score: 4200,
                error: None,
            }
        );

        let ev = decode_wire_event(
            r#"{"type":"scores_loaded","leaderboard_id":"lb1","total_player_count":12,"local_player_entry":{"rank":3,"score":4200,"formatted_score":"4,200","context":0,"player_display_name":"Josh","game_player_id":"G:1","is_local_player":true},"entries":[{"rank":1,"score":9000,"formatted_score":"9,000","context":7,"player_display_name":"Ace","game_player_id":"G:9","is_local_player":false}]}"#,
        )
        .unwrap();
        match ev {
            GameCenterEvent::ScoresLoaded(Ok(page)) => {
                assert_eq!(page.leaderboard_id, "lb1");
                assert_eq!(page.total_player_count, 12);
                assert_eq!(page.local_player_entry.unwrap().rank, 3);
                assert_eq!(page.entries.len(), 1);
                assert_eq!(page.entries[0].score, 9000);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        assert_eq!(
            decode_wire_event(r#"{"type":"dashboard_opened"}"#).unwrap(),
            GameCenterEvent::DashboardOpened
        );
        assert_eq!(
            decode_wire_event(r#"{"type":"dashboard_closed"}"#).unwrap(),
            GameCenterEvent::DashboardClosed
        );
    }
}
