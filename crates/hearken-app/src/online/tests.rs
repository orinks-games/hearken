use super::activation::{host_of, same_site};
use super::*;
use std::sync::Mutex;

/// Answers each request from a script, and remembers what was sent.
#[derive(Default)]
pub struct Scripted {
    pub sent: Mutex<Vec<(String, Option<String>)>>,
    pub replies: Mutex<VecDeque<Result<Reply, String>>>,
}

impl Scripted {
    pub fn answering(replies: Vec<Result<Reply, String>>) -> Arc<Scripted> {
        Arc::new(Scripted {
            sent: Mutex::default(),
            replies: Mutex::new(replies.into()),
        })
    }
}

impl Transport for Scripted {
    fn post(&self, url: &str, token: Option<&str>, _body: Body) -> Result<Reply, String> {
        self.sent
            .lock()
            .unwrap()
            .push((url.to_string(), token.map(String::from)));
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("no more replies".into()))
    }

    fn get(&self, url: &str, token: Option<&str>) -> Result<Reply, String> {
        self.post(url, token, Body::Json(Value::Null))
    }
}

pub fn reply(status: u16, body: Value) -> Result<Reply, String> {
    Ok(Reply { status, body })
}

fn config() -> Option<OnlineConfig> {
    Some(OnlineConfig::new(
        "https://example.test/api/games/g",
        "example.test",
    ))
}

fn connected() -> OnlineSettings {
    OnlineSettings {
        token: Some(Secret("t".repeat(32))),
        name: Some("Ada".into()),
        guest: false,
        ..OnlineSettings::default()
    }
}

#[cfg(feature = "live")]
#[test]
fn live_world_uses_a_single_path_component_and_needs_an_account() {
    use hearken_rooms::live::LiveError;

    let offline = Online::new(config(), &OnlineSettings::default());
    assert!(matches!(
        offline.join_world("dock-2"),
        Err(LiveError::Unauthorized)
    ));
    let online = Online::new(config(), &connected());
    for world in [
        "",
        "a/b",
        "../a",
        "a?query",
        "a#",
        "https://host",
        "a%2fb",
        &"a".repeat(65),
    ] {
        assert!(matches!(
            online.join_world(world),
            Err(LiveError::InvalidEndpoint)
        ));
    }
}

fn run() -> Run {
    Run {
        build: hearken_replay::BuildId([1; 32]),
        rules: "coin-dash".into(),
        seed: 1,
        context: "null".into(),
        ticks: 1,
        inputs: Vec::new(),
    }
}

fn wait(online: &mut Online, ticket: Ticket) -> Result<Value, OnlineError> {
    for _ in 0..500 {
        online.update();
        if let Some(answer) = online.result(ticket) {
            return answer;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no answer");
}

#[test]
fn a_read_gets_the_path_with_the_token() {
    let script = Scripted::answering(vec![reply(200, json!({ "entries": [] }))]);
    let mut online = Online::new(config(), &connected());
    online.set_transport(script.clone());
    let ticket = online.read("safecracker-daily/top").unwrap();
    assert_eq!(wait(&mut online, ticket), Ok(json!({ "entries": [] })));
    let sent = script.sent.lock().unwrap();
    assert_eq!(
        sent[0].0,
        "https://example.test/api/games/g/safecracker-daily/top"
    );
    assert_eq!(sent[0].1.as_deref(), Some("t".repeat(32).as_str()));
    drop(sent);
    assert_eq!(online.read("Bad Kind/top"), Err(OnlineError::BadKind));
    assert_eq!(online.read("ok/../x"), Err(OnlineError::BadKind));
}

#[test]
fn only_https_or_this_computer() {
    for ok in [
        "https://orinks.net/api/games/wickets",
        "http://localhost:8787",
        "http://127.0.0.1",
    ] {
        assert!(OnlineConfig::new(ok, "x").url_allowed(), "{ok}");
    }
    for bad in [
        "http://orinks.net",
        "http://localhost.evil.test",
        "https://",
        "https://a.test/?x=1",
        "https://user@a.test",
        "ftp://a.test",
    ] {
        assert!(!OnlineConfig::new(bad, "x").url_allowed(), "{bad}");
    }
}

#[test]
fn a_run_goes_with_the_token_and_comes_back_as_the_handlers_result() {
    let transport = Scripted::answering(vec![reply(
        200,
        json!({ "ok": true, "result": { "rank": 14, "of": 230 } }),
    )]);
    let mut online = Online::new(config(), &connected());
    online.set_transport(transport.clone());
    let ticket = online.submit("daily-challenge", &run()).unwrap();
    assert!(online.is_pending(ticket));
    assert_eq!(
        wait(&mut online, ticket),
        Ok(json!({ "rank": 14, "of": 230 }))
    );
    assert!(!online.is_pending(ticket));
    let sent = transport.sent.lock().unwrap();
    assert_eq!(
        sent[0],
        (
            "https://example.test/api/games/g/runs?kind=daily-challenge".to_string(),
            Some("t".repeat(32))
        )
    );
}

#[test]
fn nothing_is_sent_without_an_account_or_a_release() {
    let mut online = Online::new(config(), &OnlineSettings::default());
    assert_eq!(
        online.submit("daily", &run()),
        Err(OnlineError::NotConnected)
    );
    let mut online = Online::new(config(), &connected());
    let mut dev = run();
    dev.build = hearken_replay::BuildId::NONE;
    assert_eq!(
        online.submit("daily", &dev),
        Err(OnlineError::NotOnlineBuild)
    );
    assert_eq!(online.submit("Daily", &run()), Err(OnlineError::BadKind));
    assert_eq!(online.submit("a&b=c", &run()), Err(OnlineError::BadKind));
    let mut none = Online::new(None, &connected());
    assert_eq!(none.submit("daily", &run()), Err(OnlineError::NotOffered));
    let insecure = Some(OnlineConfig::new("http://orinks.net", "orinks.net"));
    assert!(!Online::new(insecure, &connected()).is_offered());
}

#[test]
fn a_signed_out_answer_disconnects_the_account() {
    let transport = Scripted::answering(vec![reply(401, json!({ "error": "signed-out" }))]);
    let mut online = Online::new(config(), &connected());
    online.set_transport(transport);
    let ticket = online.submit("daily", &run()).unwrap();
    assert_eq!(wait(&mut online, ticket), Err(OnlineError::SignedOut));
    assert!(!online.is_connected());
    assert_eq!(online.saved(), OnlineSettings::default());
}

#[test]
fn refusals_carry_the_servers_words() {
    let transport = Scripted::answering(vec![
        reply(
            422,
            json!({ "error": "event-over", "message": "The festival has ended" }),
        ),
        reply(429, json!({ "error": "rate-limited" })),
        reply(503, Value::Null),
        Err("timed out".into()),
    ]);
    let mut online = Online::new(config(), &connected());
    online.set_transport(transport);
    let refusal = OnlineError::Refused {
        code: "event-over".into(),
        message: Some("The festival has ended".into()),
    };
    let refused = Err(refusal.clone());
    let mut answers = Vec::new();
    for _ in 0..4 {
        let ticket = online.submit("event", &run()).unwrap();
        answers.push(wait(&mut online, ticket));
    }
    assert_eq!(
        answers,
        [
            refused.clone(),
            Err(OnlineError::RateLimited),
            Err(OnlineError::Unavailable),
            Err(OnlineError::Offline)
        ]
    );
    assert_eq!(refusal.spoken("example.test"), "The festival has ended.");
}

#[test]
fn connecting_keeps_the_token_once_the_code_is_entered() {
    let transport = Scripted::answering(vec![
        reply(
            200,
            json!({ "device_code": "d".repeat(64), "user_code": "ABCD-EF34",
                    "verify_url": "https://example.test/activate", "interval": 2 }),
        ),
        reply(200, json!({ "status": "pending" })),
        reply(
            200,
            json!({ "status": "ready", "token": "n".repeat(40), "name": "Bo\u{7}" }),
        ),
    ]);
    let mut online = Online::new(config(), &OnlineSettings::default());
    online.set_transport(transport);
    online.connect();
    let mut saw_code = false;
    for _ in 0..1000 {
        let changed = online.update();
        if let Connect::Waiting { code, url, .. } = online.connect_state() {
            assert_eq!(
                (code.as_str(), url.as_str()),
                ("ABCD-EF34", "https://example.test/activate")
            );
            saw_code = true;
        }
        if changed {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(saw_code);
    assert_eq!(
        online.connect_state(),
        &Connect::Connected { name: "Bo".into() }
    );
    assert_eq!(online.saved().token, Some(Secret("n".repeat(40))));
    assert!(!format!("{:?}", online.saved()).contains(&"n".repeat(40)));
}

#[test]
fn a_start_hands_back_the_seed_to_play() {
    let transport = Scripted::answering(vec![reply(
        200,
        json!({ "ok": true, "seed": "18446744073709551615", "context": { "seconds": 60 } }),
    )]);
    let mut online = Online::new(config(), &connected());
    online.set_transport(transport.clone());
    let ticket = online.start("daily").unwrap();
    let plan = Plan::from_answer(&wait(&mut online, ticket).unwrap()).unwrap();
    assert_eq!(plan.seed, u64::MAX);
    assert_eq!(plan.context, json!({ "seconds": 60 }));
    assert_eq!(
        transport.sent.lock().unwrap()[0].0,
        "https://example.test/api/games/g/start?kind=daily"
    );
    assert_eq!(Plan::from_answer(&json!({ "seed": 5 })), None);
    assert_eq!(
        Plan::from_answer(&json!({ "seed": "99999999999999999999" })),
        None
    );
}

#[test]
fn server_text_is_cleaned_before_it_is_spoken() {
    assert_eq!(
        clean_text("Mallory\u{202E}\u{200B}gnp.exe\nINFO fake log line", 64),
        "Mallorygnp.exe INFO fake log line"
    );
    assert_eq!(clean_text("  a\u{2028}b  ", 10), "a b");
    assert_eq!(
        host_of("https://Orinks.net:443/activate"),
        Some("orinks.net".into())
    );
    assert_eq!(host_of("https://evil.test@orinks.net/"), None);
    assert_eq!(host_of("javascript:alert(1)"), None);
}

#[test]
fn a_code_page_elsewhere_is_not_spoken() {
    let transport = Scripted::answering(vec![reply(
        200,
        json!({ "device_code": "d".repeat(64), "user_code": "ABCD-EF34",
                "verify_url": "https://evil.test/activate" }),
    )]);
    let mut online = Online::new(config(), &OnlineSettings::default());
    online.set_transport(transport);
    online.connect();
    for _ in 0..200 {
        online.update();
        if let Connect::Waiting { url, .. } = online.connect_state() {
            assert_eq!(url, "");
            online.cancel_connect();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no code");
}

#[test]
fn the_filled_in_page_opens_in_the_browser() {
    let transport = Scripted::answering(vec![reply(
        200,
        json!({ "device_code": "d".repeat(64), "user_code": "ABCD-EF34",
                "verify_url": "https://www.example.test/activate",
                "verify_url_complete": "https://www.example.test/activate?code=ABCD-EF34" }),
    )]);
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut online = Online::new(config(), &OnlineSettings::default());
    online.set_transport(transport);
    let seen = opened.clone();
    online.set_opener(Box::new(move |url| {
        seen.lock().unwrap().push(url.to_string());
        true
    }));
    online.connect();
    for _ in 0..200 {
        online.update();
        if let Connect::Waiting {
            url,
            opened: was_opened,
            ..
        } = online.connect_state()
        {
            assert_eq!(url, "https://www.example.test/activate");
            assert!(was_opened);
            assert_eq!(
                *opened.lock().unwrap(),
                vec!["https://www.example.test/activate?code=ABCD-EF34".to_string()]
            );
            online.cancel_connect();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no code");
}

#[test]
fn a_page_elsewhere_never_opens() {
    let transport = Scripted::answering(vec![reply(
        200,
        json!({ "device_code": "d".repeat(64), "user_code": "ABCD-EF34",
                "verify_url": "https://example.test/activate",
                "verify_url_complete": "https://evil.test/activate?code=ABCD-EF34" }),
    )]);
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut online = Online::new(config(), &OnlineSettings::default());
    online.set_transport(transport);
    let seen = opened.clone();
    online.set_opener(Box::new(move |url| {
        seen.lock().unwrap().push(url.to_string());
        true
    }));
    online.connect();
    for _ in 0..200 {
        online.update();
        if let Connect::Waiting { .. } = online.connect_state() {
            assert_eq!(
                *opened.lock().unwrap(),
                vec!["https://example.test/activate".to_string()]
            );
            online.cancel_connect();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no code");
}

#[test]
fn www_is_the_same_site() {
    assert!(same_site(
        "https://www.orinks.net/x",
        "https://orinks.net/api"
    ));
    assert!(same_site(
        "https://orinks.net/x",
        "https://www.orinks.net/api"
    ));
    assert!(!same_site("https://evil.net/x", "https://orinks.net/api"));
    assert!(!same_site(
        "https://wwwx.orinks.net/x",
        "https://orinks.net/api"
    ));
    assert!(!same_site("javascript:alert(1)", "https://orinks.net/api"));
}

#[test]
fn codes_are_spelled_out() {
    assert_eq!(spell_code("ABCD-EF34"), "A, B, C, D, then E, F, 3, 4");
}
