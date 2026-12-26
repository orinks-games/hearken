//! iOS FFI bridge to `ios/hk_game_center.m`.

use std::collections::VecDeque;
use std::ffi::{c_char, CStr, CString};
use std::sync::{Mutex, OnceLock};

use crate::backend::GameCenterBackend;
use crate::types::{
    decode_wire_event, AccessPointLocation, AchievementProgress, DashboardPage, GameCenterEvent,
    LeaderboardScope, LeaderboardTimeScope, ScoreSubmission,
};

/// Maximum number of unread GameKit events kept in the FFI queue.
const MAX_QUEUED_EVENTS: usize = 256;

static EVENT_QUEUE: OnceLock<Mutex<VecDeque<GameCenterEvent>>> = OnceLock::new();

fn queue() -> &'static Mutex<VecDeque<GameCenterEvent>> {
    EVENT_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

extern "C" fn on_native_event(json_utf8: *const c_char) {
    if json_utf8.is_null() {
        return;
    }
    // SAFETY: `hk_game_center.m` passes a valid NUL-terminated UTF-8 string
    // for the duration of this synchronous callback.
    let text = match unsafe { CStr::from_ptr(json_utf8) }.to_str() {
        Ok(s) => s,
        Err(e) => {
            log::warn!("game_center: non-UTF-8 event from GameKit: {e}");
            return;
        }
    };
    let event = match decode_wire_event(text) {
        Ok(ev) => ev,
        Err(e) => {
            log::warn!("game_center: {e}");
            return;
        }
    };
    if let Ok(mut guard) = queue().lock() {
        if guard.len() >= MAX_QUEUED_EVENTS {
            guard.pop_front();
        }
        guard.push_back(event);
    }
}

extern "C" {
    fn hk_gc_set_callback(cb: Option<extern "C" fn(*const c_char)>);
    fn hk_gc_authenticate();
    fn hk_gc_report_achievements(json_utf8: *const c_char);
    fn hk_gc_load_achievements();
    fn hk_gc_reset_achievements();
    fn hk_gc_submit_score(leaderboard_id: *const c_char, score: i64, context: u64);
    fn hk_gc_load_scores(
        leaderboard_id: *const c_char,
        player_scope: i32,
        time_scope: i32,
        range_start: i32,
        range_len: i32,
    );
    fn hk_gc_show_dashboard(page_kind: i32, leaderboard_id: *const c_char);
    fn hk_gc_set_access_point(visible: i32, location: i32);
}

/// Live GameKit backend on iPhone and iPad.
pub struct IosBackend;

impl IosBackend {
    pub fn new() -> Self {
        let _ = queue();
        // SAFETY: `on_native_event` is an `extern "C"` function that stays
        // valid for the process lifetime and is thread-safe.
        unsafe { hk_gc_set_callback(Some(on_native_event)) };
        IosBackend
    }
}

impl Default for IosBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl GameCenterBackend for IosBackend {
    fn is_available(&self) -> bool {
        true
    }

    fn authenticate(&mut self) {
        // SAFETY: dispatches to the main queue inside Objective-C.
        unsafe { hk_gc_authenticate() };
    }

    fn report_achievements(&mut self, achievements: &[AchievementProgress]) {
        let Ok(json) = serde_json::to_string(achievements) else {
            log::warn!("game_center: failed to serialize achievement batch");
            return;
        };
        let Ok(cstr) = CString::new(json) else {
            log::warn!("game_center: achievement payload contained interior NUL");
            return;
        };
        // SAFETY: `cstr` is a valid NUL-terminated UTF-8 string that outlives
        // the synchronous Objective-C parse call.
        unsafe { hk_gc_report_achievements(cstr.as_ptr()) };
    }

    fn load_achievements(&mut self) {
        // SAFETY: no pointer arguments; completion handler fires asynchronously.
        unsafe { hk_gc_load_achievements() };
    }

    fn reset_achievements(&mut self) {
        // SAFETY: no pointer arguments; completion handler fires asynchronously.
        unsafe { hk_gc_reset_achievements() };
    }

    fn submit_score(&mut self, submission: &ScoreSubmission) {
        let Ok(cstr) = CString::new(submission.leaderboard_id.as_str()) else {
            log::warn!("game_center: leaderboard ID contained interior NUL");
            return;
        };
        // SAFETY: `cstr` is copied into an NSString synchronously before return.
        unsafe { hk_gc_submit_score(cstr.as_ptr(), submission.score, submission.context) };
    }

    fn load_scores(
        &mut self,
        leaderboard_id: &str,
        scope: LeaderboardScope,
        time_scope: LeaderboardTimeScope,
        range: (u32, u32),
    ) {
        let Ok(cstr) = CString::new(leaderboard_id) else {
            log::warn!("game_center: leaderboard ID contained interior NUL");
            return;
        };
        let start = range.0.clamp(1, i32::MAX as u32) as i32;
        let len = range.1.clamp(1, 100) as i32;
        // SAFETY: `cstr` is copied into an NSString synchronously before return.
        unsafe {
            hk_gc_load_scores(
                cstr.as_ptr(),
                scope.to_ffi(),
                time_scope.to_ffi(),
                start,
                len,
            );
        }
    }

    fn show_dashboard(&mut self, page: &DashboardPage) {
        let (kind, lb) = match page {
            DashboardPage::Default => (0, None),
            DashboardPage::Leaderboards => (1, None),
            DashboardPage::Leaderboard(id) => (2, CString::new(id.as_str()).ok()),
            DashboardPage::Achievements => (3, None),
            DashboardPage::LocalPlayerProfile => (4, None),
        };
        let ptr = lb.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: `ptr` is either null or a valid NUL-terminated C string
        // copied synchronously before `hk_gc_show_dashboard` returns.
        unsafe { hk_gc_show_dashboard(kind, ptr) };
    }

    fn set_access_point(&mut self, visible: bool, location: AccessPointLocation) {
        // SAFETY: plain integer arguments; dispatches to the main queue inside Objective-C.
        unsafe { hk_gc_set_access_point(i32::from(visible), location.to_ffi()) };
    }

    fn poll_events(&mut self) -> Vec<GameCenterEvent> {
        match queue().lock() {
            Ok(mut guard) => guard.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}
