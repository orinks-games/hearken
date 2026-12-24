#![cfg(feature = "live")]
//! Exercise the worker over real loopback sockets. No credentials or public
//! servers are needed.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hearken_rooms::live::{LiveClient, LiveCommand, LiveError, LiveEvent};
use serde_json::{json, Value};
use tokio::{
    net::{TcpListener, TcpStream},
    time::{sleep, timeout, Instant},
};
use tokio_websockets::{CloseCode, Message, ServerBuilder, WebSocketStream};

type Socket = WebSocketStream<TcpStream>;
const PLAYER: &str = "0123456789abcdef";
const OTHER: &str = "deadbeefdecafbad";
const DEADLINE: Duration = Duration::from_secs(5);

async fn start() -> (LiveClient, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/live/test", listener.local_addr().unwrap());
    (LiveClient::connect(&url, "test-token").unwrap(), listener)
}

async fn accept(listener: &TcpListener) -> Socket {
    let (tcp, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    let (req, socket) = timeout(DEADLINE, ServerBuilder::new().accept(tcp))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(req.uri().path(), "/live/test");
    assert_eq!(req.headers()["authorization"], "Bearer test-token");
    socket
}

async fn send(socket: &mut Socket, event: Value) {
    socket.send(Message::text(event.to_string())).await.unwrap();
}

async fn receive(socket: &mut Socket) -> Message {
    timeout(DEADLINE, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

async fn command(socket: &mut Socket) -> Value {
    serde_json::from_str(receive(socket).await.as_text().unwrap()).unwrap()
}

async fn next(client: &mut LiveClient) -> LiveEvent {
    timeout(DEADLINE, async {
        loop {
            if let Some(event) = client.poll() {
                return event;
            }
            sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap()
}

fn welcome() -> Value {
    json!({"type":"welcome","revision":7,"handle":PLAYER,"state":{"score":3},
        "players":[{"handle":OTHER,"name":"Rin"}],"channel":"public"})
}

async fn join(client: &mut LiveClient, listener: &TcpListener) -> Socket {
    let mut socket = accept(listener).await;
    send(&mut socket, welcome()).await;
    assert!(matches!(next(client).await,
        LiveEvent::Welcome { revision: 7, state, players, handle, channel }
        if state["score"] == 3 && players[0].handle == OTHER && handle == PLAYER && channel == "public"));
    assert!(client.is_connected());
    socket
}

fn tune(channel: &str) -> LiveCommand {
    LiveCommand::Tune {
        channel: channel.into(),
    }
}

fn voice() -> LiveCommand {
    LiveCommand::Voice {
        seq: u32::MAX,
        opus: vec![0, 255],
    }
}

fn chat() -> LiveCommand {
    LiveCommand::Chat {
        text: "Ready?".into(),
    }
}

#[test]
fn endpoints_and_tokens_are_checked_before_spawning() {
    for url in [
        "https://example.org/live/test",
        "ws://example.org/live/test",
        "ws://127.0.0.1.example.org/live/test",
        "ws://localhost:no/live/test",
        "wss://example.org:70000/live/test",
        "ws://[::2]/live/test",
        "wss://user:secret@example.org/live/test",
        "wss://example.org/live/test?token=x",
        "wss://example.org/live/test#x",
        "bad",
    ] {
        assert!(matches!(
            LiveClient::connect(url, "test"),
            Err(LiveError::InvalidEndpoint)
        ));
    }
    for token in ["", "test\r\nBad: header", "two tokens", "é"] {
        assert!(matches!(
            LiveClient::connect("wss://example.org/live/test", token),
            Err(LiveError::InvalidToken)
        ));
    }
}

#[tokio::test]
async fn welcome_actions_moderation_and_graceful_exit() {
    let (mut client, listener) = start().await;
    assert_eq!(client.send(chat()), Err(LiveError::NotConnected));
    assert!(!client.is_connected());
    let mut socket = join(&mut client, &listener).await;
    client
        .send(LiveCommand::Act {
            id: "job-1".into(),
            revision: 7,
            action: json!({"step":1}),
        })
        .unwrap();
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"act","id":"job-1","revision":7,"action":{"step":1}})
    );
    send(&mut socket, json!({"type":"ack","id":"job-1","revision":8})).await;
    send(
        &mut socket,
        json!({"type":"snapshot","revision":8,"state":{"score":4},"players":[]}),
    )
    .await;
    assert!(matches!(next(&mut client).await, LiveEvent::Ack { revision: 8, id } if id == "job-1"));
    assert!(
        matches!(next(&mut client).await, LiveEvent::Snapshot { revision: 8, state, .. } if state["score"] == 4)
    );
    client
        .send(LiveCommand::Moderate {
            handle: OTHER.into(),
            mode: "block".into(),
        })
        .unwrap();
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"moderate","handle":OTHER,"mode":"block"})
    );
    send(
        &mut socket,
        json!({"type":"moderated","handle":OTHER,"mode":"block"}),
    )
    .await;
    send(
        &mut socket,
        json!({"type":"moderation","entries":[{"handle":OTHER,"name":"Rin","mode":"block"}]}),
    )
    .await;
    assert!(
        matches!(next(&mut client).await, LiveEvent::Moderated { handle, mode } if handle == OTHER && mode == "block")
    );
    assert!(
        matches!(next(&mut client).await, LiveEvent::Moderation { entries } if entries[0].name == "Rin")
    );
    client.disconnect();
    assert_eq!(client.send(voice()), Err(LiveError::NotConnected));
    assert!(client.poll().is_none());
    assert!(receive(&mut socket).await.is_close());
}

#[tokio::test]
async fn reconnect_abandons_the_old_queue_and_requires_fresh_channel_confirmation() {
    let (mut client, listener) = start().await;
    let mut socket = join(&mut client, &listener).await;
    client.send(tune("radio-40")).unwrap();
    assert_eq!(client.send(voice()), Err(LiveError::TunePending));
    assert_eq!(client.send(chat()), Err(LiveError::TunePending));
    assert_eq!(client.send(tune("public")), Err(LiveError::TunePending));
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"tune","channel":"radio-40"})
    );
    send(&mut socket, json!({"type":"tuned","channel":"radio-40"})).await;
    assert!(matches!(next(&mut client).await, LiveEvent::Tuned { .. }));
    client.send(voice()).unwrap();
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"voice","seq":u32::MAX,"opus":"AP8="})
    );
    send(
        &mut socket,
        json!({"type":"voice","handle":OTHER,"channel":"radio-40","seq":9,"opus":"AP8="}),
    )
    .await;
    assert!(
        matches!(next(&mut client).await, LiveEvent::Voice { seq:9, opus, .. } if opus == [0,255])
    );
    let started = Instant::now();
    drop(socket);
    // Race the transport loss. No accepted items may reach the next socket.
    for _ in 0..32 {
        let _ = client.send(chat());
        let _ = client.send(voice());
    }
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Disconnected { retrying: true, .. }
    ));
    assert_eq!(client.send(chat()), Err(LiveError::NotConnected));
    let mut socket = join(&mut client, &listener).await;
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert_eq!(client.send(voice()), Err(LiveError::TuneRequired));
    assert_eq!(client.send(chat()), Err(LiveError::TuneRequired));
    client.send(tune("team")).unwrap();
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"tune","channel":"team"})
    );
    send(&mut socket, json!({"type":"error","code":"tune-rejected"})).await;
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Error { id: None, .. }
    ));
    assert_eq!(client.send(chat()), Err(LiveError::TuneRequired));
    client.send(tune("nearby")).unwrap();
    assert_eq!(command(&mut socket).await["channel"], "nearby");
    send(&mut socket, json!({"type":"tuned","channel":"nearby"})).await;
    assert!(matches!(next(&mut client).await, LiveEvent::Tuned { .. }));
    client.send(chat()).unwrap();
    assert_eq!(
        command(&mut socket).await,
        json!({"type":"chat","text":"Ready?"})
    );
    drop(client);
    assert!(receive(&mut socket).await.is_close());
}

#[tokio::test]
async fn a_full_world_reports_busy_then_joins_when_a_seat_opens() {
    let (mut client, listener) = start().await;
    let (tcp, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    let response =
        b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    timeout(DEADLINE, async {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut buffer = [0; 1024];
            tcp.readable().await.unwrap();
            let size = tcp.try_read(&mut buffer).unwrap();
            assert!(size > 0 && request.len() < 8192);
            request.extend_from_slice(&buffer[..size]);
        }
        tcp.writable().await.unwrap();
        assert_eq!(tcp.try_write(response).unwrap(), response.len());
    })
    .await
    .unwrap();
    drop(tcp);
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Disconnected {
            error: LiveError::Busy,
            retrying: true
        }
    ));
    let _socket = join(&mut client, &listener).await;
}

#[tokio::test]
async fn authenticated_close_codes_are_terminal_even_before_welcome() {
    for (code, expected) in [
        (4001_u16, LiveError::Unauthorized),
        (4009, LiveError::Superseded),
    ] {
        let (mut client, listener) = start().await;
        let mut socket = accept(&listener).await;
        socket
            .send(Message::close(
                Some(CloseCode::try_from(code).unwrap()),
                "private detail",
            ))
            .await
            .unwrap();
        assert!(matches!(next(&mut client).await,
            LiveEvent::Disconnected { error, retrying: false } if error == expected));
        assert!(client.poll().is_none());
    }
}

#[tokio::test]
async fn malformed_messages_and_limits() {
    for (message, expected) in [
        (Message::text("not-json"), LiveError::Protocol),
        (Message::text(r#"{"type":"pong"}"#), LiveError::Protocol),
        (Message::binary(vec![0, 1]), LiveError::Protocol),
        (Message::text("x".repeat(65537)), LiveError::TooLarge),
    ] {
        let (mut client, listener) = start().await;
        let mut socket = accept(&listener).await;
        socket.send(message).await.unwrap();
        assert!(
            matches!(next(&mut client).await, LiveEvent::Disconnected { error, retrying:false } if error == expected)
        );
    }
    for opus in ["!!!!", "AP8", &"AAAA".repeat(426)] {
        let (mut client, listener) = start().await;
        let mut socket = join(&mut client, &listener).await;
        send(
            &mut socket,
            json!({"type":"voice","handle":OTHER,"channel":"public","seq":1,"opus":opus}),
        )
        .await;
        assert!(matches!(
            next(&mut client).await,
            LiveEvent::Disconnected {
                error: LiveError::Protocol,
                retrying: false
            }
        ));
    }
}

#[tokio::test]
async fn invalid_commands_never_hit_the_wire() {
    let (mut client, listener) = start().await;
    let mut socket = join(&mut client, &listener).await;
    for invalid in [
        tune("radio-41"),
        tune("radio-01"),
        tune("dm-wrong"),
        LiveCommand::Act {
            id: "bad id".into(),
            revision: 0,
            action: json!({}),
        },
        LiveCommand::Act {
            id: "x".into(),
            revision: 0,
            action: json!([]),
        },
        LiveCommand::Chat {
            text: "a".repeat(201),
        },
        LiveCommand::Voice {
            seq: 0,
            opus: vec![0; 1276],
        },
        LiveCommand::Voice {
            seq: 0,
            opus: vec![],
        },
        LiveCommand::Moderate {
            handle: OTHER.into(),
            mode: "admin".into(),
        },
    ] {
        assert_eq!(client.send(invalid), Err(LiveError::InvalidCommand));
    }
    assert_eq!(
        client.send(LiveCommand::Act {
            id: "x".into(),
            revision: 0,
            action: json!({"v":"x".repeat(1024)})
        }),
        Err(LiveError::TooLarge)
    );
    client
        .send(LiveCommand::Voice {
            seq: 9,
            opus: vec![0; 1275],
        })
        .unwrap();
    assert_eq!(
        command(&mut socket).await["opus"].as_str().unwrap().len(),
        1700
    );
}

#[tokio::test]
async fn event_backpressure_preserves_welcome_and_disconnect() {
    let (mut client, listener) = start().await;
    let mut socket = accept(&listener).await;
    send(&mut socket, welcome()).await;
    for _ in 0..128 {
        send(
            &mut socket,
            json!({"type":"snapshot","revision":7,"state":{},"players":[]}),
        )
        .await;
    }
    // Do not poll until the bounded queue has filled and the socket is gone.
    let _ = timeout(DEADLINE, socket.next()).await.unwrap();
    assert!(matches!(next(&mut client).await, LiveEvent::Welcome { .. }));
    assert_eq!(client.send(chat()), Err(LiveError::NotConnected));
    for _ in 0..127 {
        assert!(matches!(
            next(&mut client).await,
            LiveEvent::Snapshot { .. }
        ));
    }
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Disconnected {
            error: LiveError::QueueFull,
            retrying: true
        }
    ));
}

#[tokio::test]
#[ignore = "uses the real 20-second heartbeat interval"]
async fn heartbeat_expires_a_silent_peer() {
    let (mut client, listener) = start().await;
    let mut socket = join(&mut client, &listener).await;
    let ping = timeout(Duration::from_secs(25), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(ping.as_text(), Some(r#"{"type":"ping"}"#));
    sleep(Duration::from_secs(19)).await;
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Disconnected {
            error: LiveError::Timeout,
            retrying: true
        }
    ));
}
#[tokio::test]
async fn disconnect_cancels_an_unfinished_http_upgrade() {
    let (mut client, listener) = start().await;
    let (tcp, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    client.disconnect();
    let mut bytes = [0; 2048];
    timeout(DEADLINE, async {
        loop {
            tcp.readable().await.unwrap();
            match tcp.try_read(&mut bytes) {
                Ok(0) => break,
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => break,
                Err(err) if err.kind() != std::io::ErrorKind::WouldBlock => panic!("{err}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(client.poll().is_none());
}

#[tokio::test]
async fn wrong_tune_reply_never_enables_transmission() {
    let (mut client, listener) = start().await;
    let mut socket = join(&mut client, &listener).await;
    client.send(tune(&format!("dm-{OTHER}"))).unwrap();
    assert_eq!(command(&mut socket).await["type"], "tune");
    send(&mut socket, json!({"type":"tuned","channel":"public"})).await;
    assert!(matches!(
        next(&mut client).await,
        LiveEvent::Disconnected {
            error: LiveError::Protocol,
            retrying: false
        }
    ));
    assert_eq!(client.send(voice()), Err(LiveError::NotConnected));
}
