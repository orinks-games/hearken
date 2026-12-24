//! The SDL window: a focus target for the keyboard. Its title is the
//! game's and never changes, since a screen reader can announce a title
//! change.

use std::time::{Duration, Instant};

use sdl2::controller::{Axis, Button};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod};
use sdl2::pixels::Color;
use sdl2::render::WindowCanvas;
use sdl2::EventPump;

use crate::controller::sdl::sdl_factory;
use crate::controller::PadSubsystemFactory;
use crate::input::{ControllerAxis, ControllerButton, InputEvent, Key, Mods};
use crate::shell::{Shell, FRAME_SECONDS};

pub struct SdlShell {
    sdl: sdl2::Sdl,
    canvas: WindowCanvas,
    pump: EventPump,
    last: Instant,
    redraw: bool,
    video: sdl2::VideoSubsystem,
    timer: Option<sdl2::TimerSubsystem>,
    /// Reads gestures from SDL's finger events, on any platform with a
    /// touch screen.
    touch: crate::touch::Recognizer,
    /// Whether the on-screen keyboard is up (phones only).
    text_input: bool,
    #[cfg(target_os = "ios")]
    native_text_field: bool,
    #[cfg(target_os = "ios")]
    native_ready_lines: bool,
    #[cfg(target_os = "ios")]
    native_field_closed_at: Option<Instant>,
    /// Whether the app is in the background, so each change is reported
    /// once however many ways the system says it.
    paused: bool,
    #[cfg(feature = "visuals")]
    display: crate::visuals::Renderer,
    #[cfg(feature = "visuals")]
    atlas: Option<sdl2::render::Texture>,
}

impl SdlShell {
    /// Brings SDL's game controller subsystem up when the controller
    /// manager asks for it.
    pub fn controller_factory(&self) -> PadSubsystemFactory {
        sdl_factory(self.sdl.clone())
    }

    pub fn new(title: &str) -> Result<Self, String> {
        crate::controller::sdl::enable_playstation_rumble();
        if crate::platform::MOBILE {
            // The accelerometer is not a controller, fingers are fingers
            // and never a mouse, Android's back gesture reaches the game
            // (as Escape) instead of closing it, and the screen turns with
            // the device however the window was shaped.
            sdl2::hint::set("SDL_ACCELEROMETER_AS_JOYSTICK", "0");
            sdl2::hint::set("SDL_TOUCH_MOUSE_EVENTS", "0");
            sdl2::hint::set("SDL_ANDROID_TRAP_BACK_BUTTON", "1");
            if sdl2::hint::get("SDL_IOS_ORIENTATIONS").is_none() {
                sdl2::hint::set(
                    "SDL_IOS_ORIENTATIONS",
                    "Portrait PortraitUpsideDown LandscapeLeft LandscapeRight",
                );
            }
        }
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let mut window = video
            .window(title, 1280, 800)
            .resizable()
            .allow_highdpi()
            .position_centered()
            .build()
            .map_err(|e| e.to_string())?;
        window
            .set_minimum_size(960, 640)
            .map_err(|e| e.to_string())?;
        let builder = window.into_canvas();
        let builder = if video.current_video_driver() == "dummy" {
            builder.software()
        } else {
            builder
        };
        let canvas = builder.build().map_err(|e| e.to_string())?;
        #[cfg(feature = "visuals")]
        let atlas = make_atlas(&canvas);
        // Typed characters arrive as text input. On a phone starting it
        // raises the on-screen keyboard, so there it waits for a text field
        // (`set_text_input`); a hardware keyboard's keys arrive regardless.
        if crate::platform::MOBILE {
            video.text_input().stop();
        } else {
            video.text_input().start();
        }
        crate::platform::install(title);
        let timer = sdl.timer().ok();
        let pump = sdl.event_pump()?;
        Ok(SdlShell {
            sdl,
            canvas,
            pump,
            last: Instant::now(),
            redraw: true,
            video,
            timer,
            touch: crate::touch::Recognizer::new(),
            text_input: false,
            #[cfg(target_os = "ios")]
            native_text_field: false,
            #[cfg(target_os = "ios")]
            native_ready_lines: false,
            #[cfg(target_os = "ios")]
            native_field_closed_at: None,
            paused: false,
            #[cfg(feature = "visuals")]
            display: crate::visuals::Renderer::default(),
            #[cfg(feature = "visuals")]
            atlas,
        })
    }
}

impl Shell for SdlShell {
    fn poll(&mut self) -> Vec<InputEvent> {
        #[allow(unused_mut)]
        let mut events: Vec<_> = self.pump.poll_iter().collect();
        #[cfg(feature = "visuals")]
        events.retain(|event| {
            if let Event::KeyDown {
                keycode: Some(key),
                keymod,
                ..
            } = event
            {
                if keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD)
                    && matches!(*key, Keycode::PageUp | Keycode::PageDown)
                {
                    self.display.scroll(
                        if *key == Keycode::PageUp { -3 } else { 3 },
                        keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
                    );
                    self.redraw = true;
                    return false;
                }
            }
            true
        });
        self.redraw |= events.iter().any(|e| {
            matches!(
                e,
                Event::Window {
                    win_event: WindowEvent::Exposed
                        | WindowEvent::Restored
                        | WindowEvent::Shown
                        | WindowEvent::SizeChanged(_, _),
                    ..
                } | Event::RenderTargetsReset { .. }
                    | Event::RenderDeviceReset { .. }
            )
        });
        #[cfg(feature = "visuals")]
        if events.iter().any(|e| {
            matches!(
                e,
                Event::RenderDeviceReset { .. } | Event::RenderTargetsReset { .. }
            )
        }) {
            if events
                .iter()
                .any(|e| matches!(e, Event::RenderDeviceReset { .. }))
            {
                self.atlas = make_atlas(&self.canvas);
            }
            // SDL invalidates texture contents on a reset; resend all glyphs.
            self.display.text.atlas.mark_all();
        }
        let fingers = self.read_fingers(&events);
        let mut out = translate_events(events);
        #[cfg(target_os = "ios")]
        if self.native_text_field {
            out.retain(|event| native_field_keeps_event(event, self.native_ready_lines));
        }
        out.extend(fingers);
        out.extend(
            crate::platform::poll()
                .into_iter()
                .filter_map(|event| event.input()),
        );
        #[cfg(target_os = "ios")]
        if self.native_text_field {
            dedup_native_field_exit(&mut out);
        } else if let Some(closed_at) = self.native_field_closed_at {
            if closed_at.elapsed() < NATIVE_FIELD_CLOSE_GRACE {
                drop_trailing_native_field_exit(&mut out);
            } else {
                self.native_field_closed_at = None;
            }
        }
        self.note_pauses(&mut out);
        out
    }

    fn set_text_input(&mut self, on: bool) {
        if !crate::platform::MOBILE || on == self.text_input {
            return;
        }
        self.text_input = on;
        if on {
            crate::platform::set_text_entry(true);
            self.video.text_input().start();
        } else {
            self.video.text_input().stop();
            crate::platform::set_text_entry(false);
        }
    }

    #[cfg(target_os = "ios")]
    fn wants_native_text_field(&self) -> bool {
        crate::platform::touch_screen_reader()
    }

    #[cfg(target_os = "ios")]
    fn set_native_text_field(&mut self, field: Option<crate::shell::NativeTextField>) -> bool {
        if field.is_none() && !self.native_text_field {
            return false;
        }
        if field.is_some() && self.text_input {
            self.set_text_input(false);
        }
        let was_open = self.native_text_field;
        self.native_text_field = crate::platform::ios::set_native_text_field(field.as_ref());
        if was_open && !self.native_text_field {
            self.native_field_closed_at = Some(Instant::now());
        } else if self.native_text_field {
            self.native_field_closed_at = None;
        }
        self.native_ready_lines = self.native_text_field
            && field.is_some_and(|field| field.ready_lines && field.text.is_empty());
        self.native_text_field
    }

    #[cfg(target_os = "ios")]
    fn take_native_text_edit(&mut self) -> Option<(String, usize)> {
        if !self.native_text_field {
            return None;
        }
        crate::platform::ios::take_native_text_edit()
    }

    fn render(&mut self, lines: &[String]) {
        self.render_scene(&crate::visuals::Scene::from_lines(lines.to_vec()));
    }

    fn render_scene(&mut self, _scene: &crate::visuals::Scene) {
        #[cfg(feature = "visuals")]
        {
            if self.canvas.window().is_minimized() {
                self.redraw = true;
                return;
            }
            let size = self.canvas.output_size().unwrap_or((1280, 800));
            if self.atlas.is_none() {
                return;
            }
            if !self
                .display
                .build(_scene, size, std::mem::take(&mut self.redraw))
            {
                return;
            }
            if let Err(error) = self.display.draw(
                &mut self.canvas,
                self.atlas.as_mut().expect("atlas checked"),
            ) {
                log::warn!("visual display: {error}");
                self.atlas = None;
            } else {
                self.canvas.present();
                return;
            }
        }
        self.canvas.set_draw_color(Color::RGB(12, 24, 16));
        self.canvas.clear();
        self.canvas.present();
    }

    fn frame(&mut self) -> f64 {
        let target = Duration::from_secs_f64(FRAME_SECONDS);
        let spent = self.last.elapsed();
        if spent < target {
            wait_out_frame(target - spent);
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        dt.min(0.25)
    }
}

#[cfg(any(target_os = "ios", test))]
const NATIVE_FIELD_CLOSE_GRACE: Duration = Duration::from_millis(150);

#[cfg(any(target_os = "ios", test))]
fn is_native_field_exit_key(key: Key) -> bool {
    matches!(key, Key::Escape | Key::Return | Key::KpEnter)
}

/// Keeps at most one Escape and one Return/KpEnter per frame while a native
/// iOS text field is open, so duplicate UIKit/VoiceOver exit events cannot
/// pop both the editor and the screen underneath.
#[cfg(any(target_os = "ios", test))]
fn dedup_native_field_exit(events: &mut Vec<InputEvent>) {
    let mut saw_escape = false;
    let mut saw_return = false;
    events.retain(|event| match event {
        InputEvent::KeyDown {
            key: Key::Escape, ..
        } => {
            let keep = !saw_escape;
            saw_escape = true;
            keep
        }
        InputEvent::KeyDown {
            key: Key::Return | Key::KpEnter,
            ..
        } => {
            let keep = !saw_return;
            saw_return = true;
            keep
        }
        _ => true,
    });
}

/// Drops trailing Escape/Return/KpEnter key-downs arriving right after a
/// native iOS text field closes (e.g. an asynchronous GCKeyboard/SDL key-down
/// for the same press that UIKit's keyCommand or textFieldShouldReturn already
/// handled).
#[cfg(any(target_os = "ios", test))]
fn drop_trailing_native_field_exit(events: &mut Vec<InputEvent>) {
    events.retain(|event| {
        !matches!(
            event,
            InputEvent::KeyDown { key, .. } if is_native_field_exit_key(*key)
        )
    });
}

#[cfg(any(target_os = "ios", test))]
fn native_field_keeps_event(event: &InputEvent, ready_lines: bool) -> bool {
    match event {
        InputEvent::KeyDown { key, .. } => {
            matches!(key, Key::F1 | Key::F2)
                || event.is_voice_switch()
                || (ready_lines && matches!(key, Key::Up | Key::Down))
        }
        _ => true,
    }
}

/// The rest of the frame, asleep.
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
fn wait_out_frame(rest: Duration) {
    std::thread::sleep(rest);
}

/// The rest of the frame, inside the main run loop rather than asleep.
///
/// With VoiceOver on, iOS asks the app about its touch surface on every
/// touch and waits for the answer, which UIKit gives only while the main
/// run loop runs. Sleeping made each of those questions wait for the next
/// event pump, and a swipe's beep and line came about a quarter of a
/// second late. Speech handed to the main thread waits on it the same way.
///
/// A Mac is the same: AppKit answers VoiceOver's accessibility questions
/// only while the main run loop runs, one per question. Asleep, each
/// waited up to a frame, so the game sat deaf to the keyboard for seconds
/// after switching back to it. Off the main thread (tests) the run loop
/// has nothing to run, and this falls back to sleeping.
#[cfg(any(target_os = "ios", target_os = "macos"))]
fn wait_out_frame(rest: Duration) {
    use std::ffi::c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: u8) -> i32;
    }
    /// `kCFRunLoopRunFinished`: the mode has nothing in it to wait on.
    const RUN_FINISHED: i32 = 1;

    let until = Instant::now() + rest;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        // SAFETY: the game loop runs on the main thread, whose run loop
        // this is, and the mode is CoreFoundation's own constant. Events
        // handled here queue up for the next `SdlShell::poll`, as they
        // would in SDL's own pump.
        let result = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, left.as_secs_f64(), 0) };
        if result == RUN_FINISHED {
            std::thread::sleep(left);
            return;
        }
    }
}

impl SdlShell {
    /// This frame's gestures: SDL's finger events through the recognizer,
    /// then the time that passed. SDL reports a finger as a fraction of the
    /// window; the recognizer's thresholds are in points.
    fn read_fingers(&mut self, events: &[Event]) -> Vec<InputEvent> {
        let mut out = Vec::new();
        let (w, h) = self.canvas.window().size();
        let dpi = self
            .video
            .display_dpi(self.canvas.window().display_index().unwrap_or(0))
            .ok()
            .map(|(diagonal, _, _)| diagonal);
        let scale = crate::platform::pixels_per_point(dpi);
        let (w, h) = (w as f32 / scale, h as f32 / scale);
        let seconds = |timestamp: u32| f64::from(timestamp) / 1000.0;
        for event in events {
            match *event {
                Event::FingerDown {
                    timestamp,
                    finger_id,
                    x,
                    y,
                    ..
                } => self
                    .touch
                    .finger_down(finger_id, x * w, y * h, seconds(timestamp), &mut out),
                Event::FingerMotion {
                    timestamp,
                    finger_id,
                    x,
                    y,
                    ..
                } => self
                    .touch
                    .finger_move(finger_id, x * w, y * h, seconds(timestamp), &mut out),
                Event::FingerUp {
                    timestamp,
                    finger_id,
                    x,
                    y,
                    ..
                } => self
                    .touch
                    .finger_up(finger_id, x * w, y * h, seconds(timestamp), &mut out),
                // The app left the screen with fingers on it.
                Event::AppWillEnterBackground { .. } => self.touch.cancel(&mut out),
                _ => {}
            }
        }
        if let Some(timer) = &self.timer {
            self.touch.tick(seconds(timer.ticks()), &mut out);
        }
        out
    }

    /// Reports the app leaving and coming back once each, however many
    /// ways the system said so (SDL's own events, the sound session).
    fn note_pauses(&mut self, events: &mut Vec<InputEvent>) {
        events.retain(|event| match event {
            InputEvent::AppPaused => !std::mem::replace(&mut self.paused, true),
            InputEvent::AppResumed => {
                let was = std::mem::replace(&mut self.paused, false);
                if was {
                    crate::platform::wake_audio();
                }
                was
            }
            _ => true,
        });
    }
}

#[cfg(feature = "visuals")]
fn make_atlas(canvas: &WindowCanvas) -> Option<sdl2::render::Texture> {
    match canvas.texture_creator().create_texture_streaming(
        sdl2::pixels::PixelFormatEnum::RGBA32,
        crate::visuals::text::ATLAS_SIZE,
        crate::visuals::text::ATLAS_SIZE,
    ) {
        Ok(texture) => Some(texture),
        Err(error) => {
            log::warn!("visual display unavailable: {error}");
            None
        }
    }
}

/// SDL events to game events, pairing each `KeyDown` with the `TextInput`
/// that follows it.
pub fn translate_events(raw: Vec<Event>) -> Vec<InputEvent> {
    let mut out = Vec::with_capacity(raw.len());
    let mut pending_text: Option<usize> = None; // index in `out` of the last KeyDown
    for event in raw {
        match event {
            Event::KeyDown {
                keycode,
                keymod,
                repeat,
                ..
            } => {
                let key = keycode.map(key_from_keycode).unwrap_or(Key::Other(0));
                out.push(InputEvent::KeyDown {
                    key,
                    mods: mods_from(keymod),
                    text: None,
                    repeat,
                });
                pending_text = Some(out.len() - 1);
                continue;
            }
            Event::TextInput { text, .. } => {
                if let Some(index) = pending_text.take() {
                    if let Some(InputEvent::KeyDown { text: slot, .. }) = out.get_mut(index) {
                        *slot = text.chars().next();
                    }
                }
                continue;
            }
            Event::KeyUp {
                keycode, keymod, ..
            } => {
                let key = keycode.map(key_from_keycode).unwrap_or(Key::Other(0));
                out.push(InputEvent::KeyUp {
                    key,
                    mods: mods_from(keymod),
                });
                // A phone's keyboard sends the press, the release and then
                // the text, so a release keeps the press waiting for it.
                continue;
            }
            Event::ControllerButtonDown { which, button, .. } => {
                out.push(InputEvent::ControllerButtonDown {
                    button: button_from_sdl(button),
                    instance_id: which,
                    repeat: false,
                });
            }
            Event::ControllerButtonUp { which, button, .. } => {
                out.push(InputEvent::ControllerButtonUp {
                    button: button_from_sdl(button),
                    instance_id: which,
                });
            }
            Event::ControllerAxisMotion {
                which, axis, value, ..
            } => {
                out.push(InputEvent::ControllerAxis {
                    axis: axis_from_sdl(axis),
                    value,
                    instance_id: which,
                });
            }
            Event::ControllerDeviceAdded { which, .. } => {
                out.push(InputEvent::ControllerAdded {
                    device_index: which,
                });
            }
            Event::ControllerDeviceRemoved { which, .. } => {
                out.push(InputEvent::ControllerRemoved { instance_id: which });
            }
            Event::Window {
                win_event: WindowEvent::FocusGained,
                ..
            } => out.push(InputEvent::WindowFocusGained),
            Event::Window {
                win_event: WindowEvent::FocusLost,
                ..
            } => out.push(InputEvent::WindowFocusLost),
            Event::AppWillEnterBackground { .. } => out.push(InputEvent::AppPaused),
            Event::AppDidEnterForeground { .. } => out.push(InputEvent::AppResumed),
            Event::Quit { .. } => out.push(InputEvent::Quit),
            _ => {}
        }
        pending_text = None;
    }
    out
}

/// `event.mod & KMOD_*`.
pub fn mods_from(keymod: Mod) -> Mods {
    Mods {
        shift: keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
        ctrl: keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD),
        alt: keymod.intersects(Mod::LALTMOD | Mod::RALTMOD),
    }
}

/// SDL keycode to the game's key set.
pub fn key_from_keycode(keycode: Keycode) -> Key {
    match keycode {
        Keycode::A => Key::A,
        Keycode::B => Key::B,
        Keycode::C => Key::C,
        Keycode::D => Key::D,
        Keycode::E => Key::E,
        Keycode::F => Key::F,
        Keycode::G => Key::G,
        Keycode::H => Key::H,
        Keycode::I => Key::I,
        Keycode::J => Key::J,
        Keycode::K => Key::K,
        Keycode::L => Key::L,
        Keycode::M => Key::M,
        Keycode::N => Key::N,
        Keycode::O => Key::O,
        Keycode::P => Key::P,
        Keycode::Q => Key::Q,
        Keycode::R => Key::R,
        Keycode::S => Key::S,
        Keycode::T => Key::T,
        Keycode::U => Key::U,
        Keycode::V => Key::V,
        Keycode::W => Key::W,
        Keycode::X => Key::X,
        Keycode::Y => Key::Y,
        Keycode::Z => Key::Z,
        Keycode::NUM_0 => Key::Num0,
        Keycode::NUM_1 => Key::Num1,
        Keycode::NUM_2 => Key::Num2,
        Keycode::NUM_3 => Key::Num3,
        Keycode::NUM_4 => Key::Num4,
        Keycode::NUM_5 => Key::Num5,
        Keycode::NUM_6 => Key::Num6,
        Keycode::NUM_7 => Key::Num7,
        Keycode::NUM_8 => Key::Num8,
        Keycode::NUM_9 => Key::Num9,
        Keycode::KP_0 => Key::Kp0,
        Keycode::KP_1 => Key::Kp1,
        Keycode::KP_2 => Key::Kp2,
        Keycode::KP_3 => Key::Kp3,
        Keycode::KP_4 => Key::Kp4,
        Keycode::KP_5 => Key::Kp5,
        Keycode::KP_6 => Key::Kp6,
        Keycode::KP_7 => Key::Kp7,
        Keycode::KP_8 => Key::Kp8,
        Keycode::KP_9 => Key::Kp9,
        Keycode::KP_ENTER => Key::KpEnter,
        Keycode::KP_PLUS => Key::KpPlus,
        Keycode::KP_MINUS => Key::KpMinus,
        Keycode::F1 => Key::F1,
        Keycode::F2 => Key::F2,
        Keycode::F3 => Key::F3,
        Keycode::F4 => Key::F4,
        Keycode::F5 => Key::F5,
        Keycode::F6 => Key::F6,
        Keycode::F7 => Key::F7,
        Keycode::F8 => Key::F8,
        Keycode::F9 => Key::F9,
        Keycode::F10 => Key::F10,
        Keycode::F11 => Key::F11,
        Keycode::F12 => Key::F12,
        Keycode::RETURN => Key::Return,
        Keycode::ESCAPE => Key::Escape,
        Keycode::SPACE => Key::Space,
        Keycode::TAB => Key::Tab,
        Keycode::BACKSPACE => Key::Backspace,
        Keycode::UP => Key::Up,
        Keycode::DOWN => Key::Down,
        Keycode::LEFT => Key::Left,
        Keycode::RIGHT => Key::Right,
        Keycode::HOME => Key::Home,
        Keycode::END => Key::End,
        Keycode::PAGEUP => Key::PageUp,
        Keycode::PAGEDOWN => Key::PageDown,
        Keycode::INSERT => Key::Insert,
        Keycode::DELETE => Key::Delete,
        Keycode::COMMA => Key::Comma,
        Keycode::PERIOD => Key::Period,
        Keycode::SLASH => Key::Slash,
        Keycode::BACKSLASH => Key::Backslash,
        Keycode::BACKQUOTE => Key::Backquote,
        Keycode::EQUALS => Key::Equals,
        Keycode::PLUS => Key::Plus,
        Keycode::MINUS => Key::Minus,
        Keycode::SEMICOLON => Key::Semicolon,
        Keycode::QUOTE => Key::Quote,
        Keycode::LEFTBRACKET => Key::LeftBracket,
        Keycode::RIGHTBRACKET => Key::RightBracket,
        Keycode::LCTRL => Key::LCtrl,
        Keycode::RCTRL => Key::RCtrl,
        Keycode::LSHIFT => Key::LShift,
        Keycode::RSHIFT => Key::RShift,
        Keycode::LALT => Key::LAlt,
        Keycode::RALT => Key::RAlt,
        other => Key::Other(other.into_i32()),
    }
}

pub fn button_from_sdl(button: Button) -> ControllerButton {
    match button {
        Button::A => ControllerButton::A,
        Button::B => ControllerButton::B,
        Button::X => ControllerButton::X,
        Button::Y => ControllerButton::Y,
        Button::Back => ControllerButton::Back,
        Button::Guide => ControllerButton::Guide,
        Button::Start => ControllerButton::Start,
        Button::LeftStick => ControllerButton::LeftStick,
        Button::RightStick => ControllerButton::RightStick,
        Button::LeftShoulder => ControllerButton::LeftShoulder,
        Button::RightShoulder => ControllerButton::RightShoulder,
        Button::DPadUp => ControllerButton::DPadUp,
        Button::DPadDown => ControllerButton::DPadDown,
        Button::DPadLeft => ControllerButton::DPadLeft,
        Button::DPadRight => ControllerButton::DPadRight,
        Button::Misc1 => ControllerButton::Misc1,
        Button::Paddle1 => ControllerButton::Paddle1,
        Button::Paddle2 => ControllerButton::Paddle2,
        Button::Paddle3 => ControllerButton::Paddle3,
        Button::Paddle4 => ControllerButton::Paddle4,
        Button::Touchpad => ControllerButton::Touchpad,
    }
}

pub fn axis_from_sdl(axis: Axis) -> ControllerAxis {
    match axis {
        Axis::LeftX => ControllerAxis::LeftX,
        Axis::LeftY => ControllerAxis::LeftY,
        Axis::RightX => ControllerAxis::RightX,
        Axis::RightY => ControllerAxis::RightY,
        Axis::TriggerLeft => ControllerAxis::TriggerLeft,
        Axis::TriggerRight => ControllerAxis::TriggerRight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_field_keeps_game_shortcuts_and_leaves_editing_to_uikit() {
        let voice_switch = InputEvent::key_mods(
            Key::V,
            Mods {
                ctrl: true,
                ..Mods::SHIFT
            },
        );
        assert!(native_field_keeps_event(&voice_switch, false));
        assert!(native_field_keeps_event(&InputEvent::key_up(Key::V), false));
        for key in [Key::Up, Key::Down] {
            assert!(native_field_keeps_event(&InputEvent::key(key), true));
            assert!(!native_field_keeps_event(&InputEvent::key(key), false));
        }
        assert!(!native_field_keeps_event(&InputEvent::typed('v'), true));
        assert!(!native_field_keeps_event(&InputEvent::key(Key::Left), true));
    }

    #[test]
    fn native_field_exit_keys_are_deduped_and_trailing_duplicates_dropped() {
        let mut same_frame = vec![
            InputEvent::key(Key::Escape),
            InputEvent::key(Key::Escape),
            InputEvent::key(Key::Return),
            InputEvent::key(Key::KpEnter),
            InputEvent::key(Key::F1),
        ];
        dedup_native_field_exit(&mut same_frame);
        assert_eq!(
            same_frame,
            vec![
                InputEvent::key(Key::Escape),
                InputEvent::key(Key::Return),
                InputEvent::key(Key::F1),
            ]
        );

        let mut trailing = vec![
            InputEvent::key(Key::Escape),
            InputEvent::key(Key::Return),
            InputEvent::key(Key::KpEnter),
            InputEvent::key(Key::Down),
            InputEvent::key_up(Key::Escape),
        ];
        drop_trailing_native_field_exit(&mut trailing);
        assert_eq!(
            trailing,
            vec![InputEvent::key(Key::Down), InputEvent::key_up(Key::Escape)]
        );
        assert!(NATIVE_FIELD_CLOSE_GRACE >= Duration::from_millis(100));
    }
}
