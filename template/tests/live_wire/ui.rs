use hearken::{ChatLevel, Headless, InputEvent, Key, Mods};
use hello_hearken::{HelloGame, Title};
use std::{
    env, thread,
    time::{Duration, Instant},
};

type Game = Headless<HelloGame>;

fn hear(h: &mut Game, text: &str) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if h.spoken().iter().any(|l| l.contains(text)) {
            h.clear();
            return;
        }
        assert!(
            Instant::now() < until,
            "missing {text} on {}. Last lines: {:?}",
            h.app.top_name(),
            h.spoken().iter().rev().take(3).collect::<Vec<_>>()
        );
        h.frame(0.016);
        thread::sleep(Duration::from_millis(8));
    }
}

fn enter(name: &str, variable: &str) -> Game {
    let mut h = Game::new((), Title::new());
    h.app
        .ctx
        .online
        .hold_account(&env::var(variable).unwrap(), name);
    h.press(Key::Down);
    h.press(Key::Down);
    hear(&mut h, "Harbor relay");
    h.press(Key::Return);
    assert_eq!(h.app.top_name(), "harbor");
    hear(&mut h, "Space transfers");
    h
}

fn write(h: &mut Game, key: Key, text: &str) {
    h.press(key);
    for c in text.chars() {
        h.send(InputEvent::typed(c));
    }
    h.press(Key::Return);
    assert_eq!(h.app.top_name(), "harbor");
}

#[test]
#[ignore = "use the two-client test launcher with an empty world"]
fn harbor_keyboard() {
    #[cfg(feature = "lobby")]
    env::set_var("HEARKEN_RULES_ID", env::var("HEARKEN_LOBBY_BUILD").unwrap());
    let endpoint = env::var("HEARKEN_LIVE_TEST_URL").unwrap();
    let base = endpoint
        .strip_suffix("/live/harbor")
        .unwrap()
        .replacen("ws", "http", 1);
    env::set_var("HELLO_HEARKEN_ONLINE_URL", base);
    let mut signed_out = Game::new((), Title::new());
    signed_out.press(Key::Down);
    signed_out.press(Key::Down);
    signed_out.press(Key::Return);
    assert_eq!(signed_out.app.top_name(), "online_account");
    hear(&mut signed_out, "Harbor relay needs a connected account");
    signed_out.press(Key::F1);
    hear(&mut signed_out, "After signing in");
    signed_out.press(Key::Escape);
    assert_eq!(signed_out.app.top_name(), "title");
    let mut a = enter("Ali", "HEARKEN_LIVE_ALI");
    let mut b = enter("Lee", "HEARKEN_LIVE_LEE");
    hear(&mut a, "other player");
    a.press(Key::F1);
    hear(&mut a, "Hold V");
    a.press(Key::Left);
    hear(&mut a, "At the dock");
    a.press(Key::Space);
    hear(&mut a, "One crate aboard");
    for step in 1..=6 {
        a.press(Key::Right);
        hear(&mut a, if step == 6 { "Clinic." } else { "Road." });
    }
    a.press(Key::Return);
    hear(&mut a, "Clinic deliveries 1");
    hear(&mut b, "Clinic deliveries 1");
    b.press(Key::R);
    hear(&mut b, "Delivered 1");
    b.press(Key::Down);
    hear(&mut b, "Ali");
    b.press(Key::B);
    hear(&mut b, "Block Ali");
    b.press(Key::R);
    b.press(Key::B);
    hear(&mut b, "Block Ali");
    b.press(Key::B);
    hear(&mut b, "Ali blocked");
    b.press(Key::B);
    hear(&mut b, "Ali restored");
    b.press(Key::M);
    hear(&mut b, "Ali muted");
    b.press(Key::M);
    hear(&mut b, "Ali restored");
    a.press(Key::Down);
    hear(&mut a, "Lee");
    a.press(Key::D);
    hear(&mut a, "Private with Lee");
    b.press(Key::D);
    hear(&mut b, "Private with Ali");
    write(&mut a, Key::T, "Private delivery");
    hear(&mut b, "Private. Ali: Private delivery");
    b.press(Key::Home);
    hear(&mut b, "Public channel");
    hear(&mut a, "Private conversation ended. Microphone off");
    a.press(Key::T);
    hear(&mut a, "Choose a channel first");
    a.press(Key::Home);
    hear(&mut a, "Public channel");
    a.press(Key::A);
    hear(&mut a, "background speech");
    // Lose focus before confirming. This must never open a microphone.
    a.send(InputEvent::WindowFocusLost);
    a.send(InputEvent::WindowFocusGained);
    a.press(Key::A);
    hear(&mut a, "background speech");
    a.press(Key::R);
    hear(&mut a, "Voice off");
    a.press(Key::Minus);
    hear(&mut a, "Voice volume 70 percent");
    assert_eq!(a.app.ctx.settings.online.voice_volume(), 70);
    a.press(Key::A);
    hear(&mut a, "background speech");
    a.press(Key::N);
    hear(&mut a, "Nearby, within one step");
    a.press(Key::A);
    hear(&mut a, "background speech");
    a.press(Key::R);
    hear(&mut a, "Voice off");
    for h in [&mut a, &mut b] {
        write(h, Key::C, "9");
        hear(h, "Radio channel 9");
    }
    write(&mut a, Key::T, "Delivered");
    hear(&mut b, "Ali: Delivered");
    b.send(InputEvent::key_mods(Key::T, Mods::SHIFT));
    hear(&mut b, "Ali: Delivered");
    b.app.ctx.settings.online.chat = ChatLevel::Off;
    write(&mut a, Key::T, "Silent");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !b.app.top_lines().iter().any(|l| l.contains("Silent")) {
        assert!(Instant::now() < deadline);
        b.frame(0.016);
        thread::sleep(Duration::from_millis(8));
    }
    assert!(!b.spoken().iter().any(|l| l.contains("Silent")));
    b.press(Key::H);
    hear(&mut b, "Ali: Silent");
    assert!(!a
        .app
        .ctx
        .transcript
        .iter()
        .chain(&b.app.ctx.transcript)
        .any(|s| s.contains("Silent")
            || s.contains("Ali: Delivered")
            || s.contains("Private delivery")));
    a.press(Key::Escape);
    assert_eq!(a.app.top_name(), "title");
    hear(&mut a, "Left Harbor relay");
    #[cfg(feature = "lobby")]
    lobby(&mut a, &mut b);
    #[cfg(not(feature = "lobby"))]
    {
        b.app.ctx.online.disconnect();
        b.frame(0.016);
        hear(&mut b, "Account changed");
        assert_eq!(b.app.top_name(), "title");
    }
}

#[cfg(feature = "lobby")]
fn lobby(a: &mut Game, b: &mut Game) {
    b.press(Key::Escape);
    hear(b, "Left Harbor relay");
    for player in [&mut *a, &mut *b] {
        player.press(Key::Down);
        hear(player, "Lobby and friends");
        player.press(Key::Return);
        assert_eq!(player.app.top_name(), "play_online");
        player.app.ctx.rooms.pulse_soon();
        let until = Instant::now() + Duration::from_secs(10);
        while player
            .app
            .ctx
            .rooms
            .lobby()
            .is_none_or(|l| l.here.is_empty())
        {
            assert!(Instant::now() < until, "other player absent from lobby");
            player.frame(0.05);
            thread::sleep(Duration::from_millis(10));
        }
    }
    for (player, other) in [(&mut *a, "Lee"), (&mut *b, "Ali")] {
        player.press(Key::Return);
        assert_eq!(player.app.top_name(), "whos_here");
        hear(player, other);
        player.press(Key::Return);
        hear(player, "Invite to Pebbles");
        player.press(Key::Down);
        hear(player, "Add friend");
        player.press(Key::Return);
        hear(player, &format!("{other} added to friends"));
    }
    a.press(Key::Home);
    hear(a, "Invite to Pebbles");
    a.press(Key::Return);
    hear(a, "Invite sent to Lee");
    b.app.ctx.rooms.pulse_soon();
    hear(b, "Ali invites you");
    b.press(Key::F3);
    hear(b, "Go there");
    b.press(Key::Return);
    hear(b, "Pebbles with Ali");
    assert_eq!(b.app.top_name(), "pebbles_match");
    a.app.ctx.rooms.pulse_soon();
    hear(a, "Lee said yes");
    a.press(Key::F3);
    hear(a, "Go there");
    a.press(Key::Return);
    hear(a, "Pebbles with Lee");
    assert_eq!(a.app.top_name(), "pebbles_match");
}
