use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hearken_rooms::transport::{reply, Scripted};
use hearken_rooms::{
    Reply, Rooms, RoomsConfig, RoomsError, Ticket, Transport, ZoneAnswer, ZoneDirection, ZoneError,
};
use serde_json::{json, Value};

const BASE: &str = "https://example.test/api/games/demo";
const FIRST: &str = "497670c1-747b-4755-aaed-2005a3ba77b4";
const SECOND: &str = "a3ddd4ef-c496-42fd-b405-cf12080ce650";

fn client() -> Rooms {
    let mut rooms = Rooms::new(Some(RoomsConfig::new(format!("{BASE}/"), "example.test")));
    rooms.set_token(Some("first bearer".into()));
    rooms
}

fn snapshot(session: &str, seq: u32, x: u32) -> Result<Reply, String> {
    reply(
        200,
        json!({
            "session": session, "seq": seq, "zone": "home", "x": x, "y": 4,
            "nearby": [{"name": "Ada", "handle": "017ec97aadac8a31", "x": 5, "y": 5}],
            "more": true,
        }),
    )
}

fn finish(rooms: &mut Rooms, ticket: Ticket) -> Result<ZoneAnswer, ZoneError> {
    let start = Instant::now();
    loop {
        rooms.update();
        if let Some(answer) = rooms.zone_result(ticket) {
            assert!(!rooms.is_pending(ticket));
            return answer;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn enter_move_look_leave_and_restore_use_the_authoritative_position() {
    let mut rooms = client();
    let script = Scripted::new();
    rooms.set_transport(script.clone());
    assert_eq!(rooms.zone_look(), Err(ZoneError::NotInZone));
    script.push(snapshot(FIRST, 0, 3));

    let enter = rooms.zone_enter().unwrap();
    assert!(rooms.is_pending(enter));
    assert_eq!(rooms.zone_enter(), Err(ZoneError::Rooms(RoomsError::Busy)));
    let ZoneAnswer::Snapshot(entered) = finish(&mut rooms, enter).unwrap() else {
        panic!("enter should return a snapshot");
    };
    assert_eq!(rooms.zone_snapshot(), Some(&entered));
    assert_eq!(
        (entered.zone.as_str(), entered.x, entered.y),
        ("home", 3, 4)
    );
    assert!(entered.more);
    assert_eq!(entered.nearby[0].name, "Ada");
    assert!(!format!("{entered:?}").contains(FIRST));

    script.push(snapshot(FIRST, 1, 4));
    let movement = rooms.zone_move(ZoneDirection::East).unwrap();
    assert_eq!(rooms.zone_snapshot().unwrap().x, 3);
    finish(&mut rooms, movement).unwrap();

    script.push(snapshot(FIRST, 1, 4));
    let look = rooms.zone_look().unwrap();
    finish(&mut rooms, look).unwrap();
    assert_eq!(rooms.zone_snapshot().unwrap().seq, 1);

    script.push(reply(200, json!({"ok": true})));
    let leave = rooms.zone_leave().unwrap();
    assert_eq!(finish(&mut rooms, leave), Ok(ZoneAnswer::Left));
    assert!(rooms.zone_snapshot().is_none());

    script.push(snapshot(SECOND, 0, 4));
    let reenter = rooms.zone_enter().unwrap();
    finish(&mut rooms, reenter).unwrap();
    let restored = rooms.zone_snapshot().unwrap();
    assert_eq!((restored.seq, restored.x), (0, 4));
    assert_eq!(
        script.paths(),
        [
            "POST games/demo/zones/enter",
            "POST games/demo/zones/move",
            "POST games/demo/zones/look",
            "POST games/demo/zones/leave",
            "POST games/demo/zones/enter",
        ]
    );
    assert_eq!(
        script.bodies(),
        [
            json!({}),
            json!({"session": FIRST, "seq": 1, "dx": 1, "dy": 0}),
            json!({"session": FIRST}),
            json!({"session": FIRST}),
            json!({}),
        ]
    );
}

#[test]
fn retry_reuses_the_sequence_and_recovery_follows_the_server() {
    let mut rooms = client();
    let script = Scripted::new();
    rooms.set_transport(script.clone());
    script.push(snapshot(FIRST, 0, 3));
    let enter = rooms.zone_enter().unwrap();
    finish(&mut rooms, enter).unwrap();

    script.push(Err("reply lost".into()));
    let first_try = rooms.zone_move(ZoneDirection::East).unwrap();
    assert_eq!(
        finish(&mut rooms, first_try),
        Err(ZoneError::Rooms(RoomsError::Offline))
    );
    assert_eq!(rooms.zone_snapshot().unwrap().seq, 0);
    assert_eq!(
        rooms.zone_move(ZoneDirection::West),
        Err(ZoneError::UnconfirmedMove)
    );

    script.push(reply(429, json!({"error": "too-fast"})));
    let throttled = rooms.zone_move(ZoneDirection::East).unwrap();
    assert_eq!(
        finish(&mut rooms, throttled),
        Err(ZoneError::Rooms(RoomsError::TooFast))
    );
    assert_eq!(
        rooms.zone_move(ZoneDirection::West),
        Err(ZoneError::UnconfirmedMove)
    );

    script.push(snapshot(FIRST, 1, 4));
    let retry = rooms.zone_move(ZoneDirection::East).unwrap();
    finish(&mut rooms, retry).unwrap();
    assert_eq!(script.bodies()[1], script.bodies()[2]);
    assert_eq!(script.bodies()[2], script.bodies()[3]);
    assert_eq!(rooms.zone_snapshot().unwrap().x, 4);

    script.push(reply(409, json!({"error": "stale-sequence"})));
    let stale = rooms.zone_move(ZoneDirection::East).unwrap();
    assert_eq!(finish(&mut rooms, stale), Err(ZoneError::StaleSequence));
    assert_eq!(
        rooms.zone_move(ZoneDirection::East),
        Err(ZoneError::LookRequired)
    );

    script.push(snapshot(FIRST, 2, 5));
    let look = rooms.zone_look().unwrap();
    finish(&mut rooms, look).unwrap();
    for (code, error) in [
        ("blocked", ZoneError::Blocked),
        ("zone-full", ZoneError::ZoneFull),
    ] {
        script.push(reply(409, json!({"error": code})));
        let blocked = rooms.zone_move(ZoneDirection::East).unwrap();
        assert_eq!(finish(&mut rooms, blocked), Err(error));
        assert_eq!(rooms.zone_snapshot().unwrap().x, 5);
        assert_eq!(script.bodies().last().unwrap()["seq"], 3);
    }

    script.push(reply(409, json!({"error": "stale-session"})));
    let expired = rooms.zone_look().unwrap();
    assert_eq!(finish(&mut rooms, expired), Err(ZoneError::StaleSession));
    assert!(rooms.zone_snapshot().is_none());
    assert_eq!(
        rooms.zone_move(ZoneDirection::East),
        Err(ZoneError::NotInZone)
    );

    script.push(snapshot(SECOND, 0, 5));
    let reconnect = rooms.zone_enter().unwrap();
    finish(&mut rooms, reconnect).unwrap();
    assert_eq!(rooms.zone_snapshot().unwrap().seq, 0);
    assert_eq!(rooms.zone_snapshot().unwrap().x, 5);
}

#[test]
fn a_mismatched_session_reply_cannot_overwrite_position_and_look_reconciles() {
    let mut rooms = client();
    let script = Scripted::new();
    rooms.set_transport(script.clone());
    script.push(snapshot(FIRST, 0, 3));
    let enter = rooms.zone_enter().unwrap();
    finish(&mut rooms, enter).unwrap();

    script.push(snapshot(SECOND, 1, 17));
    let movement = rooms.zone_move(ZoneDirection::East).unwrap();
    assert_eq!(
        finish(&mut rooms, movement),
        Err(ZoneError::Rooms(RoomsError::Unavailable))
    );
    assert_eq!(rooms.zone_snapshot().unwrap().x, 3);
    assert_eq!(
        rooms.zone_move(ZoneDirection::West),
        Err(ZoneError::UnconfirmedMove)
    );

    script.push(snapshot(FIRST, 1, 4));
    let look = rooms.zone_look().unwrap();
    finish(&mut rooms, look).unwrap();
    script.push(snapshot(FIRST, 2, 3));
    let next = rooms.zone_move(ZoneDirection::West).unwrap();
    finish(&mut rooms, next).unwrap();
    assert_eq!(
        script.bodies().last(),
        Some(&json!({"session": FIRST, "seq": 2, "dx": -1, "dy": 0}))
    );
    assert_eq!(rooms.zone_snapshot().unwrap().x, 3);
}

struct Request {
    url: String,
    token: String,
    answer: Sender<Reply>,
}

struct HeldReplies(Sender<Request>);

impl Transport for HeldReplies {
    fn post(&self, url: &str, token: Option<&str>, _body: &Value) -> Result<Reply, String> {
        let (answer, receive) = mpsc::channel();
        self.0
            .send(Request {
                url: url.into(),
                token: token.unwrap().into(),
                answer,
            })
            .unwrap();
        receive.recv().map_err(|error| error.to_string())
    }

    fn get(&self, _url: &str, _token: Option<&str>) -> Result<Reply, String> {
        unreachable!("zones only use POST")
    }
}

#[test]
fn old_replies_cannot_restore_a_zone_or_sign_out_a_new_token() {
    let mut rooms = client();
    let (send, receive) = mpsc::channel();
    let wire = Arc::new(HeldReplies(send));
    rooms.set_transport(wire.clone());
    let timeout = Duration::from_secs(5);

    let entered = rooms.zone_enter().unwrap();
    let request = receive.recv_timeout(timeout).unwrap();
    assert_eq!(request.url, format!("{BASE}/zones/enter"));
    assert_eq!(request.token, "first bearer");
    request.answer.send(snapshot(FIRST, 0, 3).unwrap()).unwrap();
    finish(&mut rooms, entered).unwrap();
    let stale_ticket = rooms.zone_look().unwrap();
    let old_look = receive.recv_timeout(timeout).unwrap();

    rooms.set_token(Some("second bearer".into()));
    assert!(rooms.zone_snapshot().is_none());
    assert!(!rooms.is_pending(stale_ticket));
    let fresh_ticket = rooms.zone_enter().unwrap();
    let fresh = receive.recv_timeout(timeout).unwrap();
    assert_eq!(fresh.token, "second bearer");
    fresh.answer.send(snapshot(SECOND, 0, 15).unwrap()).unwrap();
    finish(&mut rooms, fresh_ticket).unwrap();

    old_look
        .answer
        .send(Reply {
            status: 401,
            body: json!({"error": "signed-out"}),
        })
        .unwrap();
    // The transport clone stays with each worker until it has sent its reply.
    let start = Instant::now();
    while Arc::strong_count(&wire) > 2 {
        assert!(start.elapsed() < timeout);
        std::thread::sleep(Duration::from_millis(1));
    }
    rooms.update();
    assert!(!rooms.was_signed_out());
    assert!(rooms.zone_result(stale_ticket).is_none());
    assert_eq!(rooms.zone_snapshot().unwrap().x, 15);
}
