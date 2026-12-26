//! Rust and JavaScript must agree on paths, authentication and snapshots.
#![cfg(feature = "http")]

use hearken_rooms::{Rooms, RoomsConfig, Ticket, Visibility, ZoneDirection, ZoneError};
use std::time::{Duration, Instant};

fn player(token: &str) -> Rooms {
    let url = std::env::var("HEARKEN_TEST_WORLD").unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let mut rooms = Rooms::new(Some(RoomsConfig::new(url, "test")));
    rooms.set_token(Some(std::env::var(token).unwrap()));
    rooms
}

fn wait(rooms: &mut Rooms, ticket: Ticket) -> Result<(), ZoneError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        rooms.update();
        if let Some(reply) = rooms.zone_result(ticket) {
            return reply.map(|_| ());
        }
        assert!(Instant::now() < deadline, "zone request took too long");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "node server/test/zone-wire.js starts the local test server"]
fn enter_walk_reconnect_cross_a_gate_and_leave() {
    let mut ali = player("HEARKEN_TEST_ALI");
    let mut lee = player("HEARKEN_TEST_LEE");
    for rooms in [&mut ali, &mut lee] {
        let ticket = rooms.zone_enter().unwrap();
        wait(rooms, ticket).unwrap();
    }
    assert_eq!(lee.zone_snapshot().unwrap().nearby[0].name, "Ali");
    ali.set_visibility(Visibility::Nobody);
    let ticket = ali.zone_look().unwrap();
    wait(&mut ali, ticket).unwrap();
    let ticket = lee.zone_look().unwrap();
    wait(&mut lee, ticket).unwrap();
    assert!(lee.zone_snapshot().unwrap().nearby.is_empty());
    ali.set_visibility(Visibility::Everyone);
    let ticket = ali.zone_move(ZoneDirection::West).unwrap();
    assert_eq!(wait(&mut ali, ticket), Err(ZoneError::Blocked));
    let ticket = ali.zone_move(ZoneDirection::East).unwrap();
    wait(&mut ali, ticket).unwrap();
    let ticket = lee.zone_look().unwrap();
    wait(&mut lee, ticket).unwrap();
    assert_eq!(lee.zone_snapshot().unwrap().nearby[0].x, 1);

    let mut back = player("HEARKEN_TEST_ALI");
    let ticket = back.zone_enter().unwrap();
    wait(&mut back, ticket).unwrap();
    assert_eq!(back.zone_snapshot().unwrap().x, 1);
    let ticket = ali.zone_look().unwrap();
    assert_eq!(wait(&mut ali, ticket), Err(ZoneError::StaleSession));
    assert!(ali.zone_snapshot().is_none());

    let ticket = back.zone_move(ZoneDirection::East).unwrap();
    wait(&mut back, ticket).unwrap();
    let view = back.zone_snapshot().unwrap();
    assert_eq!((view.zone.as_str(), view.x, view.y), ("loft", 1, 2));
    let ticket = lee.zone_look().unwrap();
    wait(&mut lee, ticket).unwrap();
    assert!(lee.zone_snapshot().unwrap().nearby.is_empty());
    let ticket = back.zone_leave().unwrap();
    wait(&mut back, ticket).unwrap();
    assert!(back.zone_snapshot().is_none());
}
