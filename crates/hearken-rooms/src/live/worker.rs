//! Only this module runs on the connection thread. Dropping the game's
//! event receiver cancels DNS, handshake, socket I/O and reconnect delays.

use std::{net::IpAddr, time::Duration};

use futures_util::{SinkExt, StreamExt};
use http::{header::AUTHORIZATION, HeaderValue, Uri};
use tokio::{
    net::TcpStream,
    runtime::Builder,
    sync::mpsc,
    time::{interval_at, sleep, timeout, Instant},
};
use tokio_websockets::{
    upgrade, ClientBuilder, CloseCode, Error, Limits, MaybeTlsStream, Message, WebSocketStream,
};

use super::{wire::MAX_IN, Delivery, LiveError, LiveEvent, COMMAND_CAPACITY};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Events = mpsc::Sender<Delivery>;

const HANDSHAKE: Duration = Duration::from_secs(10);
const WRITE: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(20);
const MIN_RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(30);

pub(super) fn request(url: &str, token: &str) -> Result<ClientBuilder<'static>, LiveError> {
    let mut uri: Uri = url.parse().map_err(|_| LiveError::InvalidEndpoint)?;
    let host = uri.host().ok_or(LiveError::InvalidEndpoint)?;
    let authority = uri.authority().ok_or(LiveError::InvalidEndpoint)?.as_str();
    if host.is_empty()
        || url.contains('#')
        || uri.query().is_some()
        || authority.contains('@')
        || (host != authority && uri.port_u16().is_none_or(|port| port == 0))
    {
        return Err(LiveError::InvalidEndpoint);
    }
    match uri.scheme_str() {
        Some("wss") => {}
        Some("ws") if host.eq_ignore_ascii_case("localhost") => {
            // Never rely on DNS to choose a plaintext destination.
            uri = Uri::builder()
                .scheme("ws")
                .authority(format!("127.0.0.1:{}", uri.port_u16().unwrap_or(80)))
                .path_and_query(uri.path())
                .build()
                .map_err(|_| LiveError::InvalidEndpoint)?;
        }
        Some("ws")
            if host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()) => {}
        _ => return Err(LiveError::InvalidEndpoint),
    }
    if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(LiveError::InvalidToken);
    }
    let mut bearer =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| LiveError::InvalidToken)?;
    bearer.set_sensitive(true);
    ClientBuilder::from_uri(uri)
        .limits(Limits::default().max_payload_len(Some(MAX_IN)))
        .add_header(AUTHORIZATION, bearer)
        .map_err(|_| LiveError::InvalidToken)
}

pub(super) fn run(request: ClientBuilder<'static>, events: Events) {
    let Ok(runtime) = Builder::new_current_thread().enable_all().build() else {
        return; // poll detects a dropped sender as a worker failure.
    };
    runtime.block_on(reconnect(request, events));
    // A system resolver may still be finishing a cancelled lookup.
    runtime.shutdown_background();
}

async fn reconnect(request: ClientBuilder<'static>, events: Events) {
    let mut retry = MIN_RETRY;
    loop {
        // Don't open another socket until there's room for its Welcome.
        let Ok(slot) = events.reserve().await else {
            return;
        };
        let started = Instant::now();
        let connection = tokio::select! {
            _ = events.closed() => return,
            result = timeout(HANDSHAKE, request.connect()) =>
                result.map_err(|_| LiveError::Timeout).and_then(|result| result.map_err(classify)),
        };
        let error = match connection {
            Ok((mut socket, _)) => {
                tokio::select! {
                    biased;
                    _ = events.closed() => {
                        let close = Message::close(Some(CloseCode::NORMAL_CLOSURE), "");
                        let _ = timeout(Duration::from_millis(500), socket.send(close)).await;
                        return;
                    }
                    result = session(&mut socket, &events, slot) => result,
                }
            }
            Err(error) => {
                drop(slot);
                error
            }
        };
        let retrying = matches!(
            error,
            LiveError::Network | LiveError::Timeout | LiveError::QueueFull | LiveError::Busy
        );
        let notice = LiveEvent::Disconnected { error, retrying };
        if events.send(notice.into()).await.is_err() || !retrying {
            return;
        }
        // A successful upgrade followed by an immediate drop should still
        // back off. Reset the delay only after a stable connection.
        if started.elapsed() >= PING {
            retry = MIN_RETRY;
        }
        tokio::select! {
            _ = events.closed() => return,
            _ = sleep(retry) => {}
        }
        retry = (retry * 2).min(MAX_RETRY);
    }
}

fn classify(error: Error) -> LiveError {
    match error {
        Error::PayloadTooLong { .. } => LiveError::TooLarge,
        Error::Upgrade(upgrade::Error::DidNotSwitchProtocols(401 | 403)) => LiveError::Unauthorized,
        Error::Upgrade(upgrade::Error::DidNotSwitchProtocols(409)) => LiveError::Superseded,
        Error::Upgrade(upgrade::Error::DidNotSwitchProtocols(429)) => LiveError::Busy,
        Error::Upgrade(upgrade::Error::DidNotSwitchProtocols(500..=599)) => LiveError::Network,
        Error::Protocol(_) | Error::Upgrade(_) => LiveError::Protocol,
        _ => LiveError::Network,
    }
}

async fn read(socket: &mut Socket) -> Result<LiveEvent, LiveError> {
    loop {
        let frame = socket
            .next()
            .await
            .ok_or(LiveError::Network)?
            .map_err(classify)?;
        if let Some((code, _)) = frame.as_close() {
            return Err(match u16::from(code) {
                4001 => LiveError::Unauthorized,
                4002 => LiveError::Protocol,
                4008 => LiveError::Busy,
                4009 => LiveError::Superseded,
                _ => LiveError::Network,
            });
        }
        if frame.is_ping() || frame.is_pong() {
            // WebSocket control frames are handled by the transport.
            continue;
        }
        return LiveEvent::parse(frame.as_text().ok_or(LiveError::Protocol)?);
    }
}

async fn write(socket: &mut Socket, message: Message) -> Result<(), LiveError> {
    timeout(WRITE, socket.send(message))
        .await
        .map_err(|_| LiveError::Timeout)?
        .map_err(classify)
}

async fn session(
    socket: &mut Socket,
    events: &Events,
    slot: mpsc::Permit<'_, Delivery>,
) -> LiveError {
    let welcome = match timeout(HANDSHAKE, read(socket)).await {
        Ok(Ok(event @ LiveEvent::Welcome { .. })) => event,
        Ok(Ok(_)) => return LiveError::Protocol,
        Ok(Err(error)) => return error,
        Err(_) => return LiveError::Timeout,
    };
    let (tx, mut commands) = mpsc::channel(COMMAND_CAPACITY);
    slot.send(Delivery {
        event: welcome,
        commands: Some(tx),
    });
    let mut heartbeat = interval_at(Instant::now() + PING, PING);
    let mut awaiting_pong = false;
    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if awaiting_pong { return LiveError::Timeout; }
                if let Err(error) = write(socket, Message::text(r#"{"type":"ping"}"#)).await {
                    return error;
                }
                awaiting_pong = true;
            }
            Some(text) = commands.recv() => {
                if let Err(error) = write(socket, Message::text(text)).await {
                    return error;
                }
            }
            result = read(socket) => {
                let event = match result {
                    Err(error) => return error,
                    Ok(event) => event,
                };
                match event {
                    LiveEvent::Welcome { .. } => return LiveError::Protocol,
                    LiveEvent::Pong => awaiting_pong = false,
                    // Reserve space for control and world events.
                    LiveEvent::Voice { .. } if events.capacity() <= 8 => continue,
                    _ => {}
                }
                if events.try_send(event.into()).is_err() {
                    return LiveError::QueueFull;
                }
            }
        }
    }
}
