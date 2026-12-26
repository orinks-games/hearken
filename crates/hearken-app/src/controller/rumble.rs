//! Controller rumble: the shape of every effect, how effects mix, and the
//! one place the rumble's state changes.
//!
//! A game asks for an effect through [`Ctx::rumble`](crate::Ctx::rumble)
//! (a one-shot) or [`Ctx::hold_rumble`](crate::Ctx::hold_rumble) (a
//! continuous effect refreshed every frame while its cause lasts). The
//! [`Rumble`] mixer knows nothing about SDL: each frame [`Rumble::tick`]
//! combines whatever is running (per motor, the strongest wins) and says
//! what the pad should do, which [`ControllerManager`] passes to its
//! [`PadDevice`]. Tests read that answer without a pad.
//!
//! The two motors:
//!
//! * `low`: the large motor in the left grip, a deep thump.
//! * `high`: the small motor in the right grip, a fine buzz.
//!
//! So [`Effect::sweep_left`] (right grip first, then left) is a high-to-low
//! sweep.
//!
//! The rumble's state is a [`RumbleState`], changed only through
//! `Rumble::set_state`. Every state change and every effect a game asks
//! for is logged under [`RUMBLE_TARGET`] and kept in
//! [`Ctx::changes`](crate::Ctx::changes) (`[rumble] still -> running`,
//! `[rumble] thump`), so a play-test recording shows what the pad felt
//! beside what was said, even on a machine with no pad.
//!
//! Effect shapes and the per-frame refresh come from Freight Fate's
//! `rumble.rs`, without its driving effects.
//!
//! [`ControllerManager`]: super::ControllerManager
//! [`PadDevice`]: super::PadDevice

use std::f64::consts::PI;

/// Log target for the rumble's state changes.
pub const RUMBLE_TARGET: &str = "hearken.rumble";

/// Each frame's motor levels are sent for this long, a few frames, so a
/// dropped frame never leaves a gap; each send replaces the last.
pub const FRAME_RUMBLE_MS: u32 = 120;

/// A held effect lapses this long after its last refresh (a few frames at
/// 60 fps), so a game never has to send an explicit "off".
pub const HOLD_TTL_S: f64 = 0.05;

/// How an effect's strength moves over its length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Envelope {
    /// The same strength from start to end.
    Flat,
    /// Full at the start, fading evenly to nothing.
    Fade,
    /// A hit: the low motor starts at full and decays, the high motor
    /// cracks for the first quarter.
    Thump,
    /// The right grip (high) leads and the left grip (low) trails, the two
    /// overlapping in the middle.
    SweepLeft,
    /// The left grip (low) leads and the right grip (high) trails.
    SweepRight,
    /// Throbs on and off `hz` times a second.
    Pulse { hz: f64 },
}

/// A one-shot rumble: how strong each motor is at its peak, how long it
/// runs, and its shape. Build one with the presets or [`Effect::new`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effect {
    /// What the recording calls it: `thump`, `blip`.
    pub name: &'static str,
    /// The left grip's peak, 0.0 to 1.0.
    pub low: f64,
    /// The right grip's peak, 0.0 to 1.0.
    pub high: f64,
    pub duration_ms: u32,
    pub envelope: Envelope,
}

fn clamp01(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

/// A raised-cosine bump peaking at `center` with half-width `half`; zero
/// outside it.
fn bump(t: f64, center: f64, half: f64) -> f64 {
    let d = (t - center).abs();
    if d >= half {
        return 0.0;
    }
    0.5 * (1.0 + (PI * d / half).cos())
}

impl Effect {
    pub fn new(
        name: &'static str,
        low: f64,
        high: f64,
        duration_ms: u32,
        envelope: Envelope,
    ) -> Self {
        Effect {
            name,
            low: clamp01(low),
            high: clamp01(high),
            duration_ms,
            envelope,
        }
    }

    /// The lightest touch: a 60 ms tick of the right grip. For a step, a
    /// catch, a click into place.
    pub fn tap() -> Self {
        Effect::new("tap", 0.0, 0.35, 60, Envelope::Flat)
    }

    /// A short buzz of the right grip that goes with an alert.
    pub fn blip() -> Self {
        Effect::new("blip", 0.0, 0.6, 120, Envelope::Flat)
    }

    /// A soft low bump that fades: a landing, a knock.
    pub fn bump(strength: f64) -> Self {
        let s = clamp01(strength);
        Effect::new("bump", 0.5 * s, 0.0, 200, Envelope::Fade)
    }

    /// A heavy hit: a low thump that decays, with a brief crack on top.
    /// `strength` 0.0 to 1.0; even the lightest is clearly felt.
    pub fn thump(strength: f64) -> Self {
        let s = clamp01(strength);
        Effect::new("thump", 0.6 + 0.4 * s, 0.4 * s, 350, Envelope::Thump)
    }

    /// A 750 ms sweep from the right grip to the left: something passing,
    /// a warning that comes from the right.
    pub fn sweep_left() -> Self {
        Effect::new("sweep left", 1.0, 0.85, 750, Envelope::SweepLeft)
    }

    /// A 750 ms sweep from the left grip to the right.
    pub fn sweep_right() -> Self {
        Effect::new("sweep right", 0.85, 1.0, 750, Envelope::SweepRight)
    }

    /// Both grips throbbing together, three times a second, for
    /// `duration_ms`: a win, a fanfare.
    pub fn celebrate(duration_ms: u32) -> Self {
        Effect::new(
            "celebrate",
            0.5,
            0.7,
            duration_ms,
            Envelope::Pulse { hz: 3.0 },
        )
    }

    /// `(low, high)` at normalized time `t` in 0..1.
    pub fn at(&self, t: f64) -> (f64, f64) {
        let t = t.clamp(0.0, 1.0);
        match self.envelope {
            Envelope::Flat => (self.low, self.high),
            Envelope::Fade => (self.low * (1.0 - t), self.high * (1.0 - t)),
            Envelope::Thump => (
                self.low * (1.0 - t).powf(1.5),
                self.high * (1.0 - 4.0 * t).max(0.0),
            ),
            Envelope::SweepLeft => (
                self.low * bump(t, 0.62, 0.34),
                self.high * bump(t, 0.25, 0.32),
            ),
            Envelope::SweepRight => (
                self.low * bump(t, 0.25, 0.32),
                self.high * bump(t, 0.62, 0.34),
            ),
            Envelope::Pulse { hz } => {
                let seconds = t * f64::from(self.duration_ms) / 1000.0;
                let level = 0.5 * (1.0 - (2.0 * PI * hz * seconds).cos());
                (self.low * level, self.high * level)
            }
        }
    }
}

/// Where the rumble is. Changed only through `Rumble::set_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RumbleState {
    /// The player turned rumble (or the controller) off: effects are
    /// dropped and the pad is never driven.
    Off,
    /// Rumble is on but no pad is bound: effects run their course unfelt,
    /// so a pad plugged in partway through a long one feels the rest.
    NoPad,
    /// A pad is bound and its motors are still.
    Still,
    /// A pad is bound and its motors are running.
    Running,
}

impl RumbleState {
    /// For the log and `[rumble]` changes.
    pub fn name(self) -> &'static str {
        match self {
            RumbleState::Off => "off",
            RumbleState::NoPad => "no pad",
            RumbleState::Still => "still",
            RumbleState::Running => "running",
        }
    }
}

/// What the pad should do this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotorCommand {
    /// Leave it as it is: still, or nothing to drive.
    Leave,
    /// Run the motors at `low` and `high` (0..1) for `duration_ms`.
    Run {
        low: f64,
        high: f64,
        duration_ms: u32,
    },
    /// Silence the motors.
    Stop,
}

#[derive(Clone, Copy, Debug)]
struct Running {
    effect: Effect,
    elapsed: f64,
}

#[derive(Clone, Copy, Debug)]
struct Hold {
    name: &'static str,
    low: f64,
    high: f64,
    ttl: f64,
}

/// Mixes the running effects and owns the rumble's state.
#[derive(Debug)]
pub struct Rumble {
    enabled: bool,
    pad: bool,
    state: RumbleState,
    effects: Vec<Running>,
    holds: Vec<Hold>,
    /// The `[rumble]` lines not yet handed to `Ctx::changes`.
    notes: Vec<String>,
}

impl Default for Rumble {
    fn default() -> Self {
        Rumble::new(true)
    }
}

impl Rumble {
    /// A mixer with no pad, on or off as the setting says.
    pub fn new(enabled: bool) -> Self {
        Rumble {
            enabled,
            pad: false,
            state: if enabled {
                RumbleState::NoPad
            } else {
                RumbleState::Off
            },
            effects: Vec::new(),
            holds: Vec::new(),
            notes: Vec::new(),
        }
    }

    pub fn state(&self) -> RumbleState {
        self.state
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The names of the one-shots and holds running now.
    pub fn running(&self) -> Vec<&'static str> {
        self.effects
            .iter()
            .map(|r| r.effect.name)
            .chain(self.holds.iter().map(|h| h.name))
            .collect()
    }

    /// The one place the state changes; notes the change (the app logs the
    /// notes as it keeps them).
    fn set_state(&mut self, to: RumbleState) {
        if self.state == to {
            return;
        }
        let line = format!("{} -> {}", self.state.name(), to.name());
        self.notes.push(format!("[rumble] {line}"));
        self.state = to;
    }

    /// The state the setting and the pad call for while nothing runs.
    fn resting(&self) -> RumbleState {
        match (self.enabled, self.pad) {
            (false, _) => RumbleState::Off,
            (true, false) => RumbleState::NoPad,
            (true, true) => RumbleState::Still,
        }
    }

    /// Turn rumble on or off. Off drops every effect; the caller stops the
    /// pad with the `Stop` this returns.
    pub fn set_enabled(&mut self, enabled: bool) -> MotorCommand {
        self.enabled = enabled;
        if enabled {
            if self.state == RumbleState::Off {
                self.set_state(self.resting());
            }
            MotorCommand::Leave
        } else {
            self.clear()
        }
    }

    /// A pad was bound (`true`) or let go (`false`).
    pub fn set_pad(&mut self, pad: bool) {
        self.pad = pad;
        if self.state != RumbleState::Running || !pad {
            self.set_state(self.resting());
        }
    }

    /// Drop every effect. Returns `Stop` when the motors were running.
    pub fn clear(&mut self) -> MotorCommand {
        self.effects.clear();
        self.holds.clear();
        let was_running = self.state == RumbleState::Running;
        self.set_state(self.resting());
        if was_running {
            MotorCommand::Stop
        } else {
            MotorCommand::Leave
        }
    }

    /// Start a one-shot. Dropped (and noted as such) while rumble is off.
    pub fn play(&mut self, effect: Effect) {
        if !self.enabled {
            self.notes.push(format!("[rumble] {} (off)", effect.name));
            return;
        }
        self.notes.push(format!("[rumble] {}", effect.name));
        if effect.duration_ms == 0 {
            return;
        }
        self.effects.push(Running {
            effect,
            elapsed: 0.0,
        });
    }

    /// Keep the continuous effect `name` running at `low` and `high` (0..1)
    /// for a few more frames. Call it every frame its cause lasts; it lapses
    /// on its own once the calls stop. Noted when it starts, not on every
    /// refresh.
    pub fn hold(&mut self, name: &'static str, low: f64, high: f64) {
        if !self.enabled {
            return;
        }
        let (low, high) = (clamp01(low), clamp01(high));
        if let Some(hold) = self.holds.iter_mut().find(|h| h.name == name) {
            hold.low = low;
            hold.high = high;
            hold.ttl = HOLD_TTL_S;
            return;
        }
        self.notes.push(format!("[rumble] hold {name}"));
        self.holds.push(Hold {
            name,
            low,
            high,
            ttl: HOLD_TTL_S,
        });
    }

    /// End the continuous effect `name` now, without waiting for it to
    /// lapse.
    pub fn release(&mut self, name: &'static str) {
        self.holds.retain(|h| h.name != name);
    }

    /// Advance `dt` seconds: what the pad should do this frame.
    pub fn tick(&mut self, dt: f64) -> MotorCommand {
        for running in &mut self.effects {
            running.elapsed += dt;
        }
        self.effects
            .retain(|r| r.elapsed * 1000.0 < f64::from(r.effect.duration_ms));
        for hold in &mut self.holds {
            hold.ttl -= dt;
        }
        self.holds.retain(|h| h.ttl > 0.0);

        let mut low = 0.0_f64;
        let mut high = 0.0_f64;
        for running in &self.effects {
            let t = running.elapsed * 1000.0 / f64::from(running.effect.duration_ms);
            let (l, h) = running.effect.at(t);
            low = low.max(l);
            high = high.max(h);
        }
        for hold in &self.holds {
            low = low.max(hold.low);
            high = high.max(hold.high);
        }
        let (low, high) = (clamp01(low), clamp01(high));

        if !self.enabled || !self.pad {
            return MotorCommand::Leave;
        }
        if low > 0.0 || high > 0.0 {
            self.set_state(RumbleState::Running);
            MotorCommand::Run {
                low,
                high,
                duration_ms: FRAME_RUMBLE_MS,
            }
        } else if self.state == RumbleState::Running {
            self.set_state(RumbleState::Still);
            MotorCommand::Stop
        } else {
            MotorCommand::Leave
        }
    }

    /// The `[rumble]` lines since the last call, for `Ctx::changes`.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }
}

/// 0..1 motor level to SDL's 16-bit range.
pub fn to_motor(level: f64) -> u16 {
    (clamp01(level) * 65535.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_pad() -> Rumble {
        let mut r = Rumble::new(true);
        r.set_pad(true);
        r.take_notes();
        r
    }

    fn levels(cmd: MotorCommand) -> (f64, f64) {
        match cmd {
            MotorCommand::Run { low, high, .. } => (low, high),
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn a_blip_runs_the_right_grip_then_stops_once() {
        let mut r = with_pad();
        r.play(Effect::blip());
        let (low, high) = levels(r.tick(0.05));
        assert_eq!(low, 0.0);
        assert!(high > 0.0);
        assert_eq!(r.state(), RumbleState::Running);
        assert_eq!(r.tick(0.1), MotorCommand::Stop);
        assert_eq!(r.state(), RumbleState::Still);
        assert_eq!(r.tick(0.1), MotorCommand::Leave);
    }

    #[test]
    fn sweep_left_leads_with_the_right_grip() {
        let mut r = with_pad();
        r.play(Effect::sweep_left());
        let mut samples = Vec::new();
        let mut t = 0.0;
        loop {
            t += 0.025;
            match r.tick(0.025) {
                MotorCommand::Run { low, high, .. } => samples.push((t, low, high)),
                MotorCommand::Stop => break,
                MotorCommand::Leave => {}
            }
        }
        let peak = |pick: fn(&(f64, f64, f64)) -> f64| {
            samples
                .iter()
                .max_by(|a, b| pick(a).partial_cmp(&pick(b)).unwrap())
                .unwrap()
                .0
        };
        assert!(peak(|s| s.2) < peak(|s| s.1), "high peaks first");
        assert!(samples.iter().any(|&(_, l, h)| l > 0.1 && h > 0.1));
        assert!((0.7..=0.8).contains(&t), "about 750 ms, got {t}");
    }

    #[test]
    fn sweep_right_leads_with_the_left_grip() {
        let e = Effect::sweep_right();
        assert!(e.at(0.25).0 > e.at(0.25).1);
        assert!(e.at(0.62).1 > e.at(0.62).0);
    }

    #[test]
    fn a_thump_starts_strong_and_decays() {
        let e = Effect::thump(1.0);
        assert!(e.at(0.0).0 > 0.9);
        assert!(e.at(0.5).0 < e.at(0.1).0);
        assert_eq!(e.at(0.5).1, 0.0, "the crack is over by a quarter");
        assert!(Effect::thump(0.0).low >= 0.6, "even a light hit is felt");
    }

    #[test]
    fn mixing_takes_the_stronger_of_each_motor() {
        let mut r = with_pad();
        r.play(Effect::bump(1.0)); // low 0.5
        r.play(Effect::blip()); // high 0.6
        let (low, high) = levels(r.tick(0.01));
        assert!(low > 0.45 && high > 0.55);
    }

    #[test]
    fn a_hold_lapses_on_its_own_and_is_noted_once() {
        let mut r = with_pad();
        for _ in 0..5 {
            r.hold("engine", 0.3, 0.1);
            assert_eq!(levels(r.tick(0.016)), (0.3, 0.1));
        }
        assert_eq!(
            r.take_notes(),
            vec!["[rumble] hold engine", "[rumble] still -> running"]
        );
        let mut stopped = false;
        for _ in 0..5 {
            stopped |= r.tick(0.016) == MotorCommand::Stop;
        }
        assert!(stopped);
        assert!(r.running().is_empty());
    }

    #[test]
    fn release_ends_a_hold_now() {
        let mut r = with_pad();
        r.hold("engine", 0.3, 0.0);
        r.tick(0.01);
        r.release("engine");
        assert_eq!(r.tick(0.0), MotorCommand::Stop);
    }

    #[test]
    fn off_drops_everything_and_never_drives_the_pad() {
        let mut r = with_pad();
        r.play(Effect::thump(1.0));
        r.tick(0.01);
        assert_eq!(r.set_enabled(false), MotorCommand::Stop);
        assert_eq!(r.state(), RumbleState::Off);
        r.play(Effect::blip());
        r.hold("engine", 1.0, 1.0);
        assert_eq!(r.tick(0.01), MotorCommand::Leave);
        assert!(r.take_notes().contains(&"[rumble] blip (off)".to_string()));
        r.set_enabled(true);
        assert_eq!(r.state(), RumbleState::Still);
    }

    #[test]
    fn without_a_pad_effects_run_unfelt() {
        let mut r = Rumble::new(true);
        r.play(Effect::sweep_left());
        assert_eq!(r.tick(0.1), MotorCommand::Leave);
        assert_eq!(r.state(), RumbleState::NoPad);
        // A pad plugged in partway feels the rest.
        r.set_pad(true);
        assert!(matches!(r.tick(0.1), MotorCommand::Run { .. }));
        // Unplugged mid-run: back to no pad, not stuck running.
        r.set_pad(false);
        assert_eq!(r.state(), RumbleState::NoPad);
    }

    #[test]
    fn state_changes_are_noted() {
        let mut r = Rumble::new(false);
        r.set_enabled(true);
        r.set_pad(true);
        r.play(Effect::tap());
        r.tick(0.01);
        r.tick(0.1);
        assert_eq!(
            r.take_notes(),
            vec![
                "[rumble] off -> no pad",
                "[rumble] no pad -> still",
                "[rumble] tap",
                "[rumble] still -> running",
                "[rumble] running -> still",
            ]
        );
    }

    #[test]
    fn a_pulse_throbs() {
        let e = Effect::celebrate(1000);
        let quiet = e.at(0.0).0;
        let loud = e.at(1.0 / 6.0).0; // half a cycle at 3 Hz
        assert!(quiet < 0.01 && loud > 0.45);
    }

    #[test]
    fn motor_levels_scale_to_sdl() {
        assert_eq!(to_motor(0.0), 0);
        assert_eq!(to_motor(1.0), 65535);
        assert_eq!(to_motor(2.0), 65535);
        assert_eq!(to_motor(f64::NAN), 0);
    }
}
