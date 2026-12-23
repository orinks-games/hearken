//! Run through node server/test/live-wire.js. No microphone or speaker needed.
#![cfg(feature = "live")]

#[path = "live_wire/ui.rs"]
mod harbor_flow;

use hearken::comms::{Frame, TransmitMode, Voice, SAMPLES};
use hearken::rooms::live::{FloorStatus, LiveClient, LiveCommand, LiveError, LiveEvent};
use serde_json::json;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

fn wait(client: &mut LiveClient, want: impl Fn(&LiveEvent) -> bool) -> LiveEvent {
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(event) = client.poll() {
            if want(&event) {
                return event;
            }
            match event {
                LiveEvent::Disconnected { error, .. } => panic!("lost connection: {error}"),
                LiveEvent::Error { code, .. } => panic!("world refused command: {code}"),
                _ => {}
            }
        } else {
            assert!(Instant::now() < until, "live event timed out");
            thread::sleep(Duration::from_millis(3));
        }
    }
}

fn source() -> Vec<i16> {
    if let Ok(path) = env::var("HEARKEN_TEST_PCM") {
        return fs::read(path)
            .unwrap()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| i16::from_le_bytes([x[0], x[1]]))
            .collect();
    }
    (0..SAMPLES * 24)
        .map(|i| ((i as f32 * 0.04).sin() * 8000.0) as i16)
        .collect()
}

// Drive the real codec at normal packet cadence. Buffer the received packets
// for offline listening so the test never needs hardware or microphone access.
fn relay(a: &mut LiveClient, b: &mut LiveClient, speaker: &str) {
    let mut tx = Voice::default();
    let mut rx = Voice::default();
    tx.set_focused(true);
    tx.set_mode(TransmitMode::PushToTalk);
    tx.set_ptt(true);
    let pcm = source();
    let frames = pcm.len() / SAMPLES;
    assert!((8..=1500).contains(&frames));
    let mut received = 0;
    let mut decoded = Vec::new();
    let mut next = Instant::now();
    let deadline = next + Duration::from_millis(20 * frames as u64) + Duration::from_secs(12);
    for seq in 0..frames {
        let frame: Frame = std::array::from_fn(|j| pcm[seq * SAMPLES + j] as f32 / 32768.0);
        let opus = tx.capture(&frame).unwrap().unwrap();
        a.send(LiveCommand::Voice {
            seq: seq as u32,
            opus,
        })
        .unwrap();
        next += Duration::from_millis(20);
        loop {
            if let Some(event) = b.poll() {
                match event {
                    LiveEvent::Voice {
                        handle,
                        channel,
                        seq,
                        opus,
                    } => {
                        assert_eq!(channel, "radio-9");
                        assert_eq!(handle, speaker);
                        assert_eq!(seq, received);
                        rx.receive(&handle, seq, &opus).unwrap();
                        decoded.extend(rx.render());
                        received += 1;
                    }
                    LiveEvent::Disconnected { error, .. } => panic!("radio disconnected: {error}"),
                    _ => {}
                }
            } else if Instant::now() >= next {
                break;
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
    tx.set_ptt(false);
    assert!(tx.capture(&[0.; SAMPLES]).unwrap().is_none());
    while received < frames as u32 {
        assert!(
            Instant::now() < deadline,
            "received {received}/{frames} radio frames"
        );
        match b.poll() {
            Some(LiveEvent::Voice {
                handle,
                channel,
                seq,
                opus,
            }) => {
                assert_eq!(channel, "radio-9");
                assert_eq!(handle, speaker);
                assert_eq!(seq, received);
                rx.receive(&handle, seq, &opus).unwrap();
                decoded.extend(rx.render());
                received += 1;
            }
            Some(LiveEvent::Disconnected { error, .. }) => panic!("radio disconnected: {error}"),
            _ => thread::sleep(Duration::from_millis(2)),
        }
    }
    decoded.extend(rx.render());
    decoded.extend(rx.render());
    assert!(decoded.iter().all(|v| v.is_finite()));
    assert!(decoded.iter().any(|v| v.abs() > 0.02));
    assert!(rx.take_error().is_none());
    if let Ok(path) = env::var("HEARKEN_RECEIVED_PCM") {
        let bytes: Vec<u8> = decoded
            .iter()
            .flat_map(|v| ((v * 32767.) as i16).to_le_bytes())
            .collect();
        fs::write(path, bytes).unwrap();
    }
    println!("Decoded {received} ordered Opus packets through the live relay.");
}

#[test]
#[ignore = "requires two temporary test accounts from server/test/live-wire.js"]
fn live_harbor() {
    let url = env::var("HEARKEN_LIVE_TEST_URL").unwrap();
    let first = env::var("HEARKEN_LIVE_ALI").unwrap();
    let second = env::var("HEARKEN_LIVE_LEE").unwrap();
    let mut bad = LiveClient::connect(&url, &"0".repeat(64)).unwrap();
    wait(&mut bad, |e| {
        matches!(
            e,
            LiveEvent::Disconnected {
                error: LiveError::Unauthorized,
                retrying: false
            }
        )
    });
    let mut a = LiveClient::connect(&url, &first).unwrap();
    let LiveEvent::Welcome {
        handle,
        revision,
        state,
        ..
    } = wait(&mut a, |e| matches!(e, LiveEvent::Welcome { .. }))
    else {
        unreachable!()
    };
    let mut b = LiveClient::connect(&url, &second).unwrap();
    wait(
        &mut b,
        |e| matches!(e, LiveEvent::Welcome { players, .. } if players.iter().any(|p| p.handle == handle)),
    );
    let kind = if state["x"] == 6 { "west" } else { "east" };
    a.send(LiveCommand::Act {
        id: format!("step-{revision}"),
        revision,
        action: json!({"kind": kind}),
    })
    .unwrap();
    wait(
        &mut a,
        |e| matches!(e, LiveEvent::Ack {revision: r, ..} if *r == revision + 1),
    );
    wait(
        &mut b,
        |e| matches!(e, LiveEvent::Snapshot {revision: r, ..} if *r == revision + 1),
    );
    b.send(LiveCommand::Chat {
        text: "Ready for dispatch".into(),
    })
    .unwrap();
    wait(
        &mut a,
        |e| matches!(e, LiveEvent::Chat { text, .. } if text == "Ready for dispatch"),
    );
    for client in [&mut a, &mut b] {
        client
            .send(LiveCommand::Tune {
                channel: "radio-9".into(),
            })
            .unwrap();
        wait(
            client,
            |e| matches!(e, LiveEvent::Tuned { channel } if channel == "radio-9"),
        );
    }
    a.send(LiveCommand::Claim { key: 1 }).unwrap();
    wait(&mut a, |e| {
        matches!(
            e,
            LiveEvent::Floor {
                key: 1,
                status: FloorStatus::Granted
            }
        )
    });
    b.send(LiveCommand::Claim { key: 2 }).unwrap();
    wait(&mut b, |e| {
        matches!(
            e,
            LiveEvent::Floor {
                key: 2,
                status: FloorStatus::Busy
            }
        )
    });
    relay(&mut a, &mut b, &handle);
    a.send(LiveCommand::Release { key: 1 }).unwrap();
    a.send(LiveCommand::Chat {
        text: "Over".into(),
    })
    .unwrap();
    wait(
        &mut b,
        |e| matches!(e, LiveEvent::Chat {text, ..} if text == "Over"),
    );
    b.send(LiveCommand::Claim { key: 3 }).unwrap();
    wait(&mut b, |e| {
        matches!(
            e,
            LiveEvent::Floor {
                key: 3,
                status: FloorStatus::Granted
            }
        )
    });
    b.send(LiveCommand::Release { key: 3 }).unwrap();
    let mut replacement = LiveClient::connect(&url, &first).unwrap();
    wait(
        &mut replacement,
        |e| matches!(e, LiveEvent::Welcome {state: s, channel, ..} if s["x"] != state["x"] && channel == "public"),
    );
    wait(&mut a, |e| {
        matches!(
            e,
            LiveEvent::Disconnected {
                error: LiveError::Superseded,
                retrying: false
            }
        )
    });
    b.send(LiveCommand::Moderate {
        handle: handle.clone(),
        mode: "block".into(),
    })
    .unwrap();
    wait(
        &mut b,
        |e| matches!(e, LiveEvent::Moderation { entries } if entries.iter().any(|p| p.handle == handle && p.mode == "block")),
    );
    wait(
        &mut replacement,
        |e| matches!(e, LiveEvent::Snapshot {players, ..} if players.is_empty()),
    );
    b.send(LiveCommand::Moderate {
        handle,
        mode: "none".into(),
    })
    .unwrap();
    wait(
        &mut replacement,
        |e| matches!(e, LiveEvent::Snapshot {players, ..} if players.len() == 1),
    );
    if env::var("HEARKEN_TEST_RESTART").as_deref() == Ok("1") {
        println!("Restart the local world now");
        for client in [&mut replacement, &mut b] {
            wait(client, |e| {
                matches!(e, LiveEvent::Disconnected { retrying: true, .. })
            });
            wait(
                client,
                |e| matches!(e, LiveEvent::Welcome {revision: r, channel, ..} if *r > revision && channel == "public"),
            );
            assert_eq!(
                client.send(LiveCommand::Chat {
                    text: "Must not leak".into()
                }),
                Err(LiveError::TuneRequired)
            );
            client
                .send(LiveCommand::Tune {
                    channel: "team".into(),
                })
                .unwrap();
            wait(
                client,
                |e| matches!(e, LiveEvent::Tuned {channel} if channel == "team"),
            );
        }
        replacement
            .send(LiveCommand::Chat {
                text: "Back online".into(),
            })
            .unwrap();
        wait(
            &mut b,
            |e| matches!(e, LiveEvent::Chat {text, ..} if text == "Back online"),
        );
    }
}
