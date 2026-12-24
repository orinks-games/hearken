//! Pluggable backend trait for Game Center, plus dormant and fake
//! implementations for non-iOS platforms and tests.

use std::sync::{Arc, Mutex};

use crate::types::{
    AccessPointLocation, AchievementProgress, DashboardPage, GameCenterEvent, LeaderboardScope,
    LeaderboardTimeScope, ScoreSubmission,
};

/// Low-level platform operations behind [`crate::GameCenter`].
///
/// Every call is non-blocking; asynchronous results are collected by
/// [`GameCenterBackend::poll_events`].
pub trait GameCenterBackend: Send {
    /// Whether this backend can reach a real (or simulated) Game Center service.
    fn is_available(&self) -> bool;

    /// Begin or retry local-player authentication.
    fn authenticate(&mut self);

    /// Report one or more achievement progress updates.
    fn report_achievements(&mut self, achievements: &[AchievementProgress]);

    /// Load the player's achievements from Game Center.
    fn load_achievements(&mut self);

    /// Reset all achievements for the local player (for development/testing).
    fn reset_achievements(&mut self);

    /// Submit a score to a leaderboard.
    fn submit_score(&mut self, submission: &ScoreSubmission);

    /// Load leaderboard entries for the given scope and 1-based range `(start, len)`.
    fn load_scores(
        &mut self,
        leaderboard_id: &str,
        scope: LeaderboardScope,
        time_scope: LeaderboardTimeScope,
        range: (u32, u32),
    );

    /// Present the native Game Center dashboard overlay.
    fn show_dashboard(&mut self, page: &DashboardPage);

    /// Show or hide GameKit's floating Access Point button.
    fn set_access_point(&mut self, visible: bool, location: AccessPointLocation);

    /// Drain any events emitted since the last poll.
    fn poll_events(&mut self) -> Vec<GameCenterEvent>;
}

/// Do-nothing backend used off iOS, when built without the `ios` feature,
/// or when kept dormant in tests and agent sessions.
#[derive(Default)]
pub struct NoopBackend;

impl GameCenterBackend for NoopBackend {
    fn is_available(&self) -> bool {
        false
    }
    fn authenticate(&mut self) {}
    fn report_achievements(&mut self, _achievements: &[AchievementProgress]) {}
    fn load_achievements(&mut self) {}
    fn reset_achievements(&mut self) {}
    fn submit_score(&mut self, _submission: &ScoreSubmission) {}
    fn load_scores(
        &mut self,
        _leaderboard_id: &str,
        _scope: LeaderboardScope,
        _time_scope: LeaderboardTimeScope,
        _range: (u32, u32),
    ) {
    }
    fn show_dashboard(&mut self, _page: &DashboardPage) {}
    fn set_access_point(&mut self, _visible: bool, _location: AccessPointLocation) {}
    fn poll_events(&mut self) -> Vec<GameCenterEvent> {
        Vec::new()
    }
}

/// Recorded calls made against a [`FakeBackend`], for assertions in tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FakeState {
    pub auth_calls: usize,
    pub reported_achievements: Vec<AchievementProgress>,
    pub load_achievements_calls: usize,
    pub reset_achievements_calls: usize,
    pub submitted_scores: Vec<ScoreSubmission>,
    pub loaded_scores: Vec<(String, LeaderboardScope, LeaderboardTimeScope, (u32, u32))>,
    pub shown_dashboards: Vec<DashboardPage>,
    pub access_point: Option<(bool, AccessPointLocation)>,
    pub queued_events: Vec<GameCenterEvent>,
}

/// In-memory backend for unit tests and headless game tests.
#[derive(Clone, Default)]
pub struct FakeBackend {
    state: Arc<Mutex<FakeState>>,
}

impl FakeBackend {
    pub fn new() -> Self {
        FakeBackend::default()
    }

    /// Inspect recorded calls and queued events.
    pub fn state(&self) -> Arc<Mutex<FakeState>> {
        Arc::clone(&self.state)
    }

    /// Enqueue an event to be returned on the next `poll_events` call.
    pub fn push_event(&self, event: GameCenterEvent) {
        if let Ok(mut guard) = self.state.lock() {
            guard.queued_events.push(event);
        }
    }
}

impl GameCenterBackend for FakeBackend {
    fn is_available(&self) -> bool {
        true
    }

    fn authenticate(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.auth_calls += 1;
        }
    }

    fn report_achievements(&mut self, achievements: &[AchievementProgress]) {
        if let Ok(mut guard) = self.state.lock() {
            guard.reported_achievements.extend_from_slice(achievements);
        }
    }

    fn load_achievements(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.load_achievements_calls += 1;
        }
    }

    fn reset_achievements(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.reset_achievements_calls += 1;
        }
    }

    fn submit_score(&mut self, submission: &ScoreSubmission) {
        if let Ok(mut guard) = self.state.lock() {
            guard.submitted_scores.push(submission.clone());
        }
    }

    fn load_scores(
        &mut self,
        leaderboard_id: &str,
        scope: LeaderboardScope,
        time_scope: LeaderboardTimeScope,
        range: (u32, u32),
    ) {
        if let Ok(mut guard) = self.state.lock() {
            guard
                .loaded_scores
                .push((leaderboard_id.to_string(), scope, time_scope, range));
        }
    }

    fn show_dashboard(&mut self, page: &DashboardPage) {
        if let Ok(mut guard) = self.state.lock() {
            guard.shown_dashboards.push(page.clone());
        }
    }

    fn set_access_point(&mut self, visible: bool, location: AccessPointLocation) {
        if let Ok(mut guard) = self.state.lock() {
            guard.access_point = Some((visible, location));
        }
    }

    fn poll_events(&mut self) -> Vec<GameCenterEvent> {
        match self.state.lock() {
            Ok(mut guard) => std::mem::take(&mut guard.queued_events),
            Err(_) => Vec::new(),
        }
    }
}
