//! iPhone and iPad's side of [`crate::platform`]: the calls into the UIKit
//! shim in `crates/hearken-app/ios` (compiled by the build script).

use std::ffi::{c_char, c_int, CString};

use super::NativeEvent;
use crate::touch::{Direction, Haptic};

extern "C" {
    fn hk_touch_install(label: *const c_char) -> i32;
    fn hk_touch_set_text_entry(active: i32);
    fn hk_touch_set_field(
        label: *const u8,
        label_len: usize,
        text: *const u8,
        len: usize,
        cursor: usize,
        ready_lines: i32,
    ) -> i32;
    fn hk_touch_take_field_edit(len: *mut usize, cursor: *mut usize) -> *const u8;
    fn hk_touch_next() -> i32;
    fn hk_touch_haptic(kind: i32);
    fn hk_keyboard_connected() -> i32;
    fn hk_voiceover_running() -> i32;
    fn hk_lifecycle_install();
    #[cfg(feature = "report")]
    fn hk_lifecycle_observe_session(foreground_changed: extern "C" fn(i32));
    fn hk_refresh_orientations();
    fn hk_lifecycle_wake_audio() -> i32;
    #[cfg(any(feature = "online", feature = "report"))]
    fn hk_open_url(address: *const c_char) -> i32;
    fn SDL_UIKitRunApp(
        argc: c_int,
        argv: *mut *mut c_char,
        main: extern "C" fn(c_int, *mut *mut c_char) -> c_int,
    ) -> c_int;
}

pub(super) fn hardware_keyboard() -> bool {
    // SAFETY: reads GCKeyboard's current keyboard; no arguments, any thread.
    unsafe { hk_keyboard_connected() != 0 }
}

pub(super) fn touch_screen_reader() -> bool {
    // SAFETY: UIAccessibilityIsVoiceOverRunning, callable from any thread.
    unsafe { hk_voiceover_running() != 0 }
}

pub(super) fn haptic(kind: Haptic) {
    let code = match kind {
        Haptic::Step => 0,
        Haptic::Hold => 1,
        Haptic::Success => 2,
        Haptic::Warning => 3,
        Haptic::Failure => 4,
    };
    // SAFETY: the shim takes a plain number; the game loop is on the main
    // thread, where UIKit's feedback generators must be used.
    unsafe { hk_touch_haptic(code) };
}

pub(super) fn install(title: &str) {
    let label = CString::new(title).unwrap_or_default();
    // SAFETY: `label` is a NUL-terminated string that outlives the call
    // (the shim copies it), and this runs on the main thread after SDL has
    // made its window, which is what the shim looks up.
    let installed = unsafe {
        hk_lifecycle_install();
        hk_touch_install(label.as_ptr())
    };
    if installed == 0 {
        log::warn!("touch: no UIKit window to lay the touch area over; VoiceOver gestures are off");
    }
}

pub(super) fn set_text_entry(active: bool) {
    // SAFETY: called by the SDL shell on the main thread, with no pointers.
    unsafe { hk_touch_set_text_entry(i32::from(active)) };
}

pub(crate) fn set_native_text_field(field: Option<&crate::shell::NativeTextField>) -> bool {
    // SAFETY: called on the SDL app thread; UIKit copies the strings during this call.
    unsafe {
        match field {
            Some(field) => {
                hk_touch_set_field(
                    field.label.as_ptr(),
                    field.label.len(),
                    field.text.as_ptr(),
                    field.text.len(),
                    field.cursor,
                    i32::from(field.ready_lines),
                ) != 0
            }
            None => hk_touch_set_field(std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) != 0,
        }
    }
}

pub(crate) fn take_native_text_edit() -> Option<(String, usize)> {
    let (mut len, mut cursor) = (0, 0);
    // SAFETY: UIKit keeps the bytes alive until the next field call on this thread.
    unsafe {
        let bytes = hk_touch_take_field_edit(&mut len, &mut cursor);
        if bytes.is_null() {
            return None;
        }
        let text = std::str::from_utf8(std::slice::from_raw_parts(bytes, len)).ok()?;
        Some((text.to_owned(), cursor))
    }
}

pub(super) fn poll() -> Vec<NativeEvent> {
    let mut out = Vec::new();
    loop {
        // SAFETY: pops one number from the shim's locked queue.
        let code = unsafe { hk_touch_next() };
        out.push(match code {
            1 => NativeEvent::Activate,
            2 => NativeEvent::Escape,
            3 => NativeEvent::MagicTap,
            4 => NativeEvent::Increment,
            5 => NativeEvent::Decrement,
            6 => NativeEvent::Scroll(Direction::Up),
            7 => NativeEvent::Scroll(Direction::Down),
            8 => NativeEvent::Scroll(Direction::Left),
            9 => NativeEvent::Scroll(Direction::Right),
            10 => NativeEvent::Paused,
            11 => NativeEvent::Resumed,
            12 => NativeEvent::KeyboardChanged,
            _ => break,
        });
    }
    out
}

pub(super) fn set_orientations(names: &str) {
    sdl2::hint::set("SDL_IOS_ORIENTATIONS", names);
    // SAFETY: asks the game window's view controller to read its
    // orientations again, on the main thread.
    unsafe { hk_refresh_orientations() };
}

#[cfg(any(feature = "online", feature = "report"))]
pub(super) fn open_url(url: &str) -> bool {
    let Ok(url) = CString::new(url) else {
        return false;
    };
    // SAFETY: a NUL-terminated string that outlives the call, on the main
    // thread.
    unsafe { hk_open_url(url.as_ptr()) != 0 }
}

pub(super) fn wake_audio() -> bool {
    // SAFETY: asks AVAudioSession to become active; no arguments.
    unsafe { hk_lifecycle_wake_audio() != 0 }
}

#[cfg(feature = "report")]
pub(crate) fn observe_session(session: std::sync::Weak<std::sync::Mutex<hearken_report::Session>>) {
    use std::sync::{Mutex, Weak};

    static ACTIVE: Mutex<Option<Weak<Mutex<hearken_report::Session>>>> = Mutex::new(None);

    extern "C" fn foreground_changed(foreground: i32) {
        let weak = {
            let slot = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            slot.clone()
        };
        let Some(session) = weak.and_then(|w| w.upgrade()) else {
            return;
        };
        let mut session = session.lock().unwrap_or_else(|e| e.into_inner());
        if foreground == 0 {
            session.pause();
        } else {
            session.resume();
        }
    }

    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
    // SAFETY: UIKit retains the function pointer for the lifetime of this app;
    // `hk_lifecycle_observe_session` registers its observers once via
    // `dispatch_once` and invokes `foreground_changed` synchronously on
    // background, termination, and foreground notifications.
    unsafe { hk_lifecycle_observe_session(foreground_changed) };
}

thread_local! {
    /// The game's main, kept for SDL to call once UIKit has launched: a
    /// pointer to the `Option<F>` on `launch`'s stack, and the function
    /// that knows `F`.
    static MAIN: std::cell::Cell<Option<Main>> = const { std::cell::Cell::new(None) };
}

/// Where the game's main is, and the function that runs it.
type Main = (
    *mut std::ffi::c_void,
    unsafe fn(*mut std::ffi::c_void) -> i32,
);

/// # Safety
/// `slot` must point to a live `Option<F>`.
unsafe fn call<F: FnOnce() -> i32>(slot: *mut std::ffi::c_void) -> i32 {
    // SAFETY: the caller's contract; taking the closure out means a second
    // call finds `None`.
    let main = unsafe { (*slot.cast::<Option<F>>()).take() };
    main.map_or(0, |main| main())
}

extern "C" fn sdl_main(_argc: c_int, _argv: *mut *mut c_char) -> c_int {
    match MAIN.take() {
        // SAFETY: `launch` stored a pointer to an `Option<F>` on its own
        // stack frame with the `call::<F>` for that same `F`, and that
        // frame is still live: `launch` is blocked in `SDL_UIKitRunApp`,
        // which is what called this, on this thread.
        Some((slot, call)) => unsafe { call(slot) },
        None => 0,
    }
}

/// UIKit owns the main thread, so SDL starts the application and calls the
/// game back on that same thread once it has launched. Never returns: iOS
/// ends the process.
pub(super) fn launch<F: FnOnce() -> i32>(main: F) -> i32 {
    let mut slot = Some(main);
    MAIN.set(Some((
        (&raw mut slot).cast::<std::ffi::c_void>(),
        call::<F> as unsafe fn(*mut std::ffi::c_void) -> i32,
    )));
    let args: Vec<CString> = std::env::args_os()
        .filter_map(|arg| CString::new(arg.into_encoded_bytes()).ok())
        .collect();
    let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    let argc = argv.len() as c_int;
    argv.push(std::ptr::null_mut());
    // SAFETY: `argv` is a NULL-terminated array of NUL-terminated strings
    // that `args` keeps alive for the whole call, which does not return
    // until the application ends; `slot` outlives it for the same reason.
    let code = unsafe { SDL_UIKitRunApp(argc, argv.as_mut_ptr(), sdl_main) };
    std::process::exit(code)
}
