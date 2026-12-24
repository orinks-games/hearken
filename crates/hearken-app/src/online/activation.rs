//! Activation codes, account replies and sanitising remote text for speech.
use super::{
    AtomicBool, Body, Duration, Instant, Msg, OnlineConfig, OnlineError, Ordering, Reply, Secret,
    Sender, Transport, MAX_CONNECT,
};
use serde_json::json;

/// Whether `c` is spoken or shown as nothing, or as a break: control
/// characters, line and paragraph separators, and the invisible format
/// characters (zero-width spaces and joiners, direction overrides, the
/// byte-order mark) a hostile server could use to disguise text.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

/// Text from the server, made safe to speak and log: hidden characters
/// dropped, runs of whitespace made one space, at most `max` characters.
pub fn clean_text(text: &str, max: usize) -> String {
    let mut out = String::new();
    for word in text
        .chars()
        .filter(|c| !hidden(*c) || c.is_whitespace())
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect::<String>()
        .split(' ')
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.chars().take(max).collect::<String>().trim().to_string()
}

/// The host of an `http(s)://` URL, lowercased, without a port.
pub(super) fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.contains('@') {
        return None;
    }
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Whether two URLs are on the same site: the same host, where
/// `www.example.test` and `example.test` count as one.
pub(super) fn same_site(a: &str, b: &str) -> bool {
    let bare =
        |url: &str| host_of(url).map(|h| h.strip_prefix("www.").map(str::to_string).unwrap_or(h));
    bare(a).is_some() && bare(a) == bare(b)
}

/// A name from the server, cut to something sensible to speak.
pub(super) fn clean_name(name: Option<&str>) -> String {
    let name = clean_text(name.unwrap_or(""), 32);
    if name.is_empty() {
        "your account".to_string()
    } else {
        name.to_string()
    }
}

/// The token and name in a "ready" answer, when the token is sensible.
pub(super) fn read_token(reply: &Reply) -> Option<(String, String)> {
    let token = reply.body["token"]
        .as_str()
        .filter(|t| (16..=512).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()))?;
    Some((token.to_string(), clean_name(reply.body["name"].as_str())))
}

/// The connect flow: a code from `activate/start`, then `activate/poll`
/// until the player has entered it. `Ok(None)` when cancelled.
pub(super) fn activate(
    transport: &dyn Transport,
    config: &OnlineConfig,
    guest: Option<&Secret>,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
    generation: u64,
) -> Result<Option<(String, String)>, OnlineError> {
    let started = transport
        .post(
            &config.endpoint("activate/start"),
            guest.map(|t| t.0.as_str()),
            Body::Json(json!({})),
        )
        .map_err(|_| OnlineError::Offline)?;
    if started.status != 200 {
        return Err(OnlineError::from_reply(&started));
    }
    let body = &started.body;
    let (Some(device), Some(code)) = (body["device_code"].as_str(), body["user_code"].as_str())
    else {
        return Err(OnlineError::Unavailable);
    };
    let code: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(16)
        .collect();
    // The page to enter the code on is spoken only when it is on the game's
    // own server; anything else is a server trying to send the player
    // somewhere, and the site's name is spoken instead.
    let own = |key: &str| {
        let url = clean_text(body[key].as_str().unwrap_or(""), 300);
        if url.contains(' ') || !same_site(&url, &config.url) {
            String::new()
        } else {
            url
        }
    };
    let url = own("verify_url");
    // The page with the code already filled in is what opens in the
    // browser, when the server gives one.
    let open = Some(own("verify_url_complete"))
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| url.clone());
    if code.is_empty() || device.len() > 128 {
        return Err(OnlineError::Unavailable);
    }
    let device = device.to_string();
    let _ = tx.send(Msg::Code(generation, code, url, open));
    let expires = body["expires_in"]
        .as_u64()
        .map_or(MAX_CONNECT, |s| Duration::from_secs(s).min(MAX_CONNECT));
    let mut interval = Duration::from_secs(body["interval"].as_u64().unwrap_or(5).clamp(2, 30));
    let until = Instant::now() + expires;
    while Instant::now() < until {
        // Sleep in small slices, so a cancel is noticed at once.
        let wake = Instant::now() + interval;
        while Instant::now() < wake {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let reply = match transport.post(
            &config.endpoint("activate/poll"),
            None,
            Body::Json(json!({ "device_code": device })),
        ) {
            Ok(reply) => reply,
            // A dropped poll is tried again; the code is still good.
            Err(_) => continue,
        };
        match (reply.status, reply.body["status"].as_str()) {
            (200, Some("ready")) => {
                return read_token(&reply).map(Some).ok_or(OnlineError::Unavailable);
            }
            (200, _) => {}
            (429, _) => interval = (interval * 2).min(Duration::from_secs(30)),
            (410, _) => return Err(OnlineError::CodeExpired),
            (500..=599, _) => {}
            _ => return Err(OnlineError::from_reply(&reply)),
        }
    }
    Err(OnlineError::CodeExpired)
}

/// A code as the player hears it: each character on its own, with a pause
/// at the dash. "A, B, C, 4, then D, E, F, 7".
pub fn spell_code(code: &str) -> String {
    code.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.chars()
                .map(|c| c.to_ascii_uppercase().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect::<Vec<_>>()
        .join(", then ")
}
