# Touch gestures

A Hearken game plays on a touch screen with the same code that reads its
keys. The engine recognizes gestures from the fingers SDL reports, on iPhone
and iPad today and on Android through the same code, and hands them to the
game as actions.

## The gestures

A gesture works anywhere on the screen. A flick is one step; a swipe that
stays down is a hold, which lasts until the fingers lift.

| Gesture | Constant | Agent id |
| --- | --- | --- |
| Tap, double tap, triple tap | `Gesture::TAP`, `DOUBLE_TAP`, `TRIPLE_TAP` | `tap`, `double_tap`, `triple_tap` |
| Flick up, down, left, right | `Gesture::FLICK_UP` ... | `flick_up` ... |
| Swipe and hold | `Gesture::HOLD_UP` ... | `hold_up` ... |
| Touch and hold | `Gesture::TOUCH_AND_HOLD` | `hold` |
| The same with two or three fingers | `Gesture::TWO_FINGER_TAP`, `THREE_FINGER_FLICK_LEFT`, `Gesture::taps(fingers, taps)`, `Gesture::flick_with(fingers, direction)`, `Gesture::hold_with(fingers, direction)` | `2_tap`, `3_flick_left`, `2_hold_up` |

`Gesture::spoken()` names one inside a sentence ("two-finger flick down")
and `Gesture::instruction()` starts a sentence with it ("Flick down with two
fingers").

## Menus

Every `Menu`, and so Settings, Help and the pause menu, takes these with
nothing declared:

| Gesture | Does | Key it presses |
| --- | --- | --- |
| Flick right, flick left | Next row, previous row | Down, Up |
| Double tap | Choose | Enter |
| Flick up, flick down | Change a setting | Right, Left |
| Two-finger flick down | Back | Escape |
| Two-finger flick up | Help for this screen | F1 |
| Two-finger tap | Stop speech | F2 |
| Tap | Read the row again | |
| Three-finger flick up, down | First row, last row | Home, End |
| Three-finger flick left, right | Ten rows back, ten on | Page Up, Page Down |

A swipe and hold repeats its flick, so holding a swipe right runs down a
long list.

## A game's own gestures

An action declares its gestures beside its keys and buttons:

```rust
impl Action for MyAction {
    // all, id, label, default_keys, default_pad ...
    fn default_gestures(self) -> &'static [Gesture] {
        match self {
            MyAction::Fire => &[Gesture::DOUBLE_TAP],
            MyAction::Left => &[Gesture::FLICK_LEFT],
            MyAction::Throttle => &[Gesture::HOLD_UP],
            MyAction::Map => &[Gesture::THREE_FINGER_TAP],
        }
    }
}
```

The default is no gesture, so a game that declares none builds and plays as
before. A screen that plays rather than lists says so, and its gestures then
go to the game instead of the menu table:

```rust
impl State<MyGame> for Round {
    fn touch_mode(&self) -> TouchMode {
        TouchMode::Play
    }

    fn handle_input(&mut self, ctx: &mut Ctx<MyGame>, event: &InputEvent) {
        match ctx.action_for(event) {
            Some(MyAction::Fire) => self.fire(ctx),
            Some(MyAction::Left) => self.step_left(ctx),
            _ => {}
        }
        if event.pressed() == Some(Key::Escape) {
            ctx.push(PauseScreen::<MyGame>::new(HELP, to_title).with_touch_help(HELP_TOUCH));
        }
    }

    fn update(&mut self, ctx: &mut Ctx<MyGame>, dt: f64) {
        // True from the swipe until the finger lifts, like a held key.
        self.revving = ctx.action_held(MyAction::Throttle);
    }
}
```

- `ctx.action_for(event)` answers for a key, a button and a gesture alike.
  A hold arrives once, then again with `event.is_repeat()` true while it
  lasts. `ctx.action_released(event)` answers when the fingers lift.
- An action bound to a flick also answers to the swipe and hold in that
  direction, as repeats, unless another action has the hold.
  `ctx.action_held(action)` is true while that hold lasts and
  `ctx.action_released(event)` answers its lift.
- In play, a two-finger flick down still presses Escape and a two-finger
  flick up still presses F1, unless the game binds those gestures itself. A
  two-finger tap always stops speech and cannot be bound.
- A gesture bound to nothing reaches `handle_input` as
  `InputEvent::Gesture { gesture, repeat }`; `event.as_gesture()` reads it.
- On a phone, tablet, or touch screen, Settings under Controls offers
  Touch gestures (`BindingsScreen::new(BindingDevice::Touch)`) so the player
  can rebind any action with default gestures. A game can keep extra
  gestures for itself with `Action::reserved_gesture`.
- When the app leaves the foreground a `TouchMode::Play` screen is sent
  Escape, so a game that pauses on Escape pauses. Override
  `State::app_paused` and `State::app_resumed` to do something else.

Keep the set small. The action used most gets the simplest gesture, a double
tap or a one-finger flick.

## Naming controls

Write prompts with the engine's names, and they follow the player from the
keyboard to a controller to the touch screen:

```rust
// "Space", "the A button", "double tap"
let name = ctx.control_name(MyAction::Fire);
// "Press Space", "Press the A button", "Double tap"
let prompt = ctx.control_prompt(MyAction::Fire);
// For a control the engine cannot name.
let pause = ctx.keys_or_touch("Escape pauses.", "Flick down with two fingers to pause.");
```

`ctx.uses_touch()` is true when the player touched the screen last, and on a
phone or tablet from the start unless a keyboard is connected. Menu help
written for keys is reworded for touch on its way out (`touch::touch_wording`),
and a game with a help document gives a second one for touch:

```rust
HelpScreen::<MyGame>::new(HELP).with_touch(HELP_TOUCH)
```

`platform::MOBILE` is true on a phone or tablet, for a title menu that
should have no Quit row there.

## Haptics

A phone taps back on each flick and hold. `ctx.haptic(Haptic::Success)`
(or `Step`, `Hold`, `Warning`, `Failure`) marks a moment of the game's own.
Settings has a Haptics row on a phone.

## VoiceOver

When Direct Touch is active, the gestures above reach the game unchanged.
Direct Touch is unavailable while a text field is open or the on-screen
keyboard is visible. It is available again once the field and keyboard close.

With VoiceOver on, editable text fields use the iOS keyboard and text-editing
rotor. Move the cursor with the rotor, confirm with Return on the keyboard,
or cancel with a two-finger scrub. In an empty chat field with ready lines,
use Previous ready line or Next ready line in the Actions rotor, then Return
to send the chosen line.

On the game surface, VoiceOver's gestures use the game's bindings:

| VoiceOver | Arrives as |
| --- | --- |
| Two-finger scrub | Escape |
| Magic tap (two-finger double tap) | `Gesture::TWO_FINGER_DOUBLE_TAP`; the pause menu resumes on it |
| Double tap, with direct touch off in the rotor | `Gesture::DOUBLE_TAP` |
| Swipe up, swipe down on the game, direct touch off | `Gesture::FLICK_LEFT`, `Gesture::FLICK_RIGHT` |
| Three-finger scroll | The three-finger flick that way |

Speech goes through VoiceOver when it is on and a system voice when it is
not.

A hardware keyboard and a game controller work as on a computer.

## Tests

`Headless` feeds gestures without a screen:

```rust
let mut h = Headless::<MyGame>::new((), Title::new());
h.gesture(Gesture::FLICK_RIGHT);
assert_eq!(h.spoken(), ["Settings. 2 of 4."]);
h.gesture(Gesture::HOLD_UP);            // held from here
h.frame(0.5);
h.lift(Gesture::HOLD_UP);               // fingers up
// Through the recognizer itself: fingers, travel in points, seconds, lift.
h.stroke(1, (60.0, 0.0), 0.08, true);
```

`h.app.ctx.set_uses_touch(true)` puts prompts in touch wording without a
gesture. The agent server's `gesture` tool takes the ids in the first table:
`{"gesture": "2_flick_down"}`, and for a hold `{"gesture": "hold_up"}` then
`{"gesture": "hold_up", "lift": true}`.

## Android

The recognizer, the bindings and the names are the same code on Android,
which SDL feeds the same finger events. `platform/android.rs` holds the
slots a port fills in: TalkBack running, vibration, and the events a screen
reader sends. They answer "no" and do nothing for now.
