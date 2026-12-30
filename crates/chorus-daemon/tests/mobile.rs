//! The phone API against real ledgers over a real socket. The shell is a
//! recorder; the app's own is covered in `apps/macos/Tests`.

use chorus_core::types::NewEvent;
use chorus_core::{actor, ledger, EventKind, Store};
use chorus_daemon::mobile::{Ask, Mobile, Project, Shell};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct Fixture {
    tmp: TempDir,
    port: u16,
    mobile: Mobile,
    asked: Arc<Mutex<Vec<Value>>>,
    reply: Arc<Mutex<Value>>,
    db: String,
    sess: i64,
}

fn say(st: &Store, sess: i64, kind: EventKind, who: &str, body: &str) -> i64 {
    let a = actor::intern(st.conn(), who, if who == "user" { "human" } else { "agent" }).unwrap();
    ledger::append(st.conn(), &NewEvent::new(sess, kind, a, body)).unwrap()
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn fixture() -> Fixture {
    std::env::set_var("CHORUS_SECRETS_BACKEND", "memory");
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("store.db");
    let st = Store::open(&db).unwrap();
    let sess = ledger::new_session(st.conn(), "แก้หน้า order", &tmp.path().to_string_lossy()).unwrap();
    say(&st, sess, EventKind::Msg, "user", "แก้ให้เร็วขึ้น");
    say(&st, sess, EventKind::ToolCall, "codex", "execute: npm test");
    say(&st, sess, EventKind::ToolResult, "codex", "npm test → completed\n[exit 1]\nboom");
    say(&st, sess, EventKind::Msg, "codex@work", "เสร็จแล้ว");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let reply = Arc::new(Mutex::new(json!({"ok": true, "queued": false})));
    let (a, r) = (asked.clone(), reply.clone());
    let shell: Shell = Arc::new(move |v: &Value| {
        a.lock().unwrap().push(v.clone());
        r.lock().unwrap().clone()
    });
    let port = free_port();
    let mobile = Mobile::start(tmp.path().join("phones.json"), port, shell).unwrap();
    let db = db.to_string_lossy().into_owned();
    mobile.set_projects(vec![Project { name: "shop".into(), folder: tmp.path().to_string_lossy().into(), db: db.clone() }]);
    mobile.set_on(true);
    Fixture { tmp, port, mobile, asked, reply, db, sess }
}

impl Fixture {
    fn raw(&self, head: &str, body: &str) -> (u16, Value) {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let code = out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        (code, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    fn call(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let body = if method == "GET" { String::new() } else { body.to_string() };
        self.raw(&format!("{method} {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}"), &body)
    }

    fn pair(&self) -> (String, String) {
        let link = self.mobile.pairing().initiate_host_session().unwrap().link("https://x");
        let code = link.split("token=").nth(1).unwrap().split('&').next().unwrap().to_string();
        let (status, d) = self.raw("POST /api/pairing/complete HTTP/1.1\r\nHost: x", &json!({"pairing_token": code, "device_name": "Pixel"}).to_string());
        assert_eq!(status, 200, "{d}");
        (d["auth_token"].as_str().unwrap().into(), d["device_id"].as_str().unwrap().into())
    }

    fn id(&self, token: &str) -> String {
        let (_, v) = self.call(token, "GET", "/api/mobile/v1/sessions", Value::Null);
        v["sessions"][0]["id"].as_str().unwrap().to_string()
    }

    fn store(&self) -> String {
        std::fs::canonicalize(&self.db).unwrap().to_string_lossy().into_owned()
    }

    fn events(&self, token: &str) -> Events {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(12))).unwrap();
        write!(s, "GET /api/mobile/v1/events HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n").unwrap();
        let mut e = Events(BufReader::new(s));
        while e.line().is_some_and(|l| l != ": hello") {}
        e
    }
}

struct Events(BufReader<TcpStream>);
impl Events {
    fn line(&mut self) -> Option<String> {
        let mut l = String::new();
        match self.0.read_line(&mut l) {
            Ok(n) if n > 0 => Some(l.trim_end().to_string()),
            _ => None,
        }
    }
    /// The next event of this name.
    fn next(&mut self, name: &str) -> Value {
        loop {
            let l = self.line().unwrap_or_else(|| panic!("stream ended before {name}"));
            if l == format!("event: {name}") {
                return serde_json::from_str(self.line().unwrap().strip_prefix("data: ").unwrap()).unwrap();
            }
        }
    }
}

#[test]
fn only_a_paired_phone_reads_anything() {
    let f = fixture();
    for path in ["/api/mobile/v1/sessions", "/api/mobile/v1/events", "/nope"] {
        assert_eq!(f.raw(&format!("GET {path} HTTP/1.1\r\nHost: x"), "").0, 401, "{path}");
        assert_eq!(f.call("wrong", "GET", path, Value::Null).0, 401, "{path}");
    }
    let (token, id) = f.pair();
    assert_eq!(f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null).0, 200);
    // A web page is refused even with a good token.
    let (code, _) = f.raw(&format!("GET /api/mobile/v1/sessions HTTP/1.1\r\nHost: x\r\nOrigin: http://a\r\nAuthorization: Bearer {token}"), "");
    assert_eq!(code, 403);
    // The code worked once.
    let (code, v) = f.raw("POST /api/pairing/complete HTTP/1.1\r\nHost: x", r#"{"pairing_token":"used","device_name":"x"}"#);
    assert_eq!(code, 400, "{v}");
    assert!(f.mobile.revoke(&id));
    assert_eq!(f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null).0, 401);
}

#[test]
fn a_pairing_survives_a_restart_without_the_token_on_disk() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let (token, id) = f.pair();
    let file = f.tmp.path().join("phones.json");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains(&id) && !text.contains(&token), "{text}");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!f.mobile.status().to_string().contains(&token));

    let again = Mobile::start(file, free_port(), Arc::new(|_: &Value| Value::Null)).unwrap();
    assert!(again.pairing().verify_token(&token).is_some());
    assert_eq!(again.status()["devices"][0]["device_name"], "Pixel");
}

#[test]
fn nothing_listens_when_off_and_it_opens_again() {
    let f = fixture();
    let (token, _) = f.pair();
    let mut live = f.events(&token);
    f.mobile.set_on(false);
    assert!(live.line().is_none_or(|l| l.is_empty()) && live.line().is_none(), "open streams end too");
    std::thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(("127.0.0.1", f.port)).is_err());
    f.mobile.set_on(true);
    assert_eq!(f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null).0, 200);
}

#[test]
fn a_thread_reads_like_the_window() {
    let f = fixture();
    let (token, _) = f.pair();
    let (_, all) = f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null);
    let s = &all["sessions"][0];
    assert_eq!((&s["project"], &s["title"], &s["agent"], &s["status"]), (&json!("shop"), &json!("แก้หน้า order"), &json!("codex"), &json!("idle")));
    assert_eq!(s["preview"], "เสร็จแล้ว");
    assert!(!s["id"].as_str().unwrap().contains('/'), "no path of this Mac on the wire");

    // Chorus's own line is a note, and not who answers here.
    let id = f.id(&token);
    let st = Store::open(Path::new(&f.db)).unwrap();
    say(&st, f.sess, EventKind::Msg, "chorus", "คุณหยุดเทิร์นนี้");
    let (_, p) = f.call(&token, "GET", &format!("/api/mobile/v1/sessions/{id}?limit=1"), Value::Null);
    assert_eq!((&p["messages"][0]["kind"], &p["session"]["agent"]), (&json!("note"), &json!("codex")));

    let (_, p) = f.call(&token, "GET", &format!("/api/mobile/v1/sessions/{id}?limit=3"), Value::Null);
    assert_eq!(p["more"], true);
    let kinds: Vec<&str> = p["messages"].as_array().unwrap().iter().map(|m| m["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["tool", "agent", "note"]);
    assert_eq!(p["messages"][0]["text"], "รัน npm test");
    // It ran to the end and failed.
    assert_eq!(p["messages"][0]["status"], "failed");
    let before = p["messages"][0]["seq"].as_i64().unwrap();
    let (_, older) = f.call(&token, "GET", &format!("/api/mobile/v1/sessions/{id}?before={before}"), Value::Null);
    assert_eq!((older["more"].clone(), older["messages"][0]["text"].clone()), (json!(false), json!("แก้ให้เร็วขึ้น")));

    assert_eq!(f.call(&token, "GET", "/api/mobile/v1/sessions/ffffffffffff-1", Value::Null).0, 404);
    assert_eq!(f.call(&token, "GET", "/api/mobile/v1/sessions/ก-ข", Value::Null).0, 404);
}

#[test]
fn a_message_is_sent_once_even_when_the_phone_repeats_it() {
    let f = fixture();
    let (token, _) = f.pair();
    let path = format!("/api/mobile/v1/sessions/{}/messages", f.id(&token));
    let m = json!({"text": " ทำต่อ ", "client_id": "a1"});
    *f.reply.lock().unwrap() = json!({"error": "เปิดไม่ได้"});
    assert_eq!(f.call(&token, "POST", &path, m.clone()), (500, json!({"error": "เปิดไม่ได้"})));
    // It never went, so the same one may go now; a third is a repeat.
    *f.reply.lock().unwrap() = json!({"ok": true, "queued": true});
    assert_eq!(f.call(&token, "POST", &path, m.clone()), (200, json!({"accepted": true, "queued": true})));
    assert_eq!(f.call(&token, "POST", &path, m).0, 200);
    let asked = f.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!((&asked[1]["op"], &asked[1]["text"], &asked[1]["session"], &asked[1]["db"]), (&json!("send"), &json!("ทำต่อ"), &json!(f.sess), &json!(f.db)));
    assert_eq!(f.call(&token, "POST", &path, json!({"text": " ", "client_id": "b"})).0, 400);
}

#[test]
fn a_question_is_answered_once_and_a_secret_never() {
    let f = fixture();
    let (token, _) = f.pair();
    let q = f.mobile.ask(&f.db, f.sess, Ask { kind: "question", agent: "codex@work".into(), title: "สีไหน".into(), options: vec!["แดง".into(), "เขียว".into()], ..Default::default() });
    let (_, all) = f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null);
    assert_eq!((&all["sessions"][0]["status"], &all["sessions"][0]["preview"]), (&json!("waiting"), &json!("สีไหน")));
    let to = |id: &str| format!("/api/mobile/v1/asks/{id}");
    assert_eq!(f.call(&token, "POST", &to(&q), json!({"answer": "ฟ้า"})).0, 400, "not one of the choices");
    assert_eq!(f.call(&token, "POST", &to(&q), json!({"answer": "เขียว"})).0, 200);
    f.mobile.answered(&q);
    assert_eq!(f.call(&token, "POST", &to(&q), json!({"answer": "แดง"})).0, 409);

    // Answered on the Mac in the same moment: the window knows, Rust not yet.
    let p = f.mobile.ask(&f.db, f.sess, Ask { kind: "permission", title: "git push".into(), ..Default::default() });
    *f.reply.lock().unwrap() = json!({"gone": true});
    assert_eq!(f.call(&token, "POST", &to(&p), json!({"answer": "once"})).0, 409);
    assert_eq!(f.call(&token, "POST", &to(&p), json!({"answer": "yes"})).0, 400);
    f.mobile.answered(&p);

    let s = f.mobile.ask(&f.db, f.sess, Ask { kind: "secret", title: "STRIPE_KEY".into(), ..Default::default() });
    let sent = f.asked.lock().unwrap().len();
    assert_eq!(f.call(&token, "POST", &to(&s), json!({"answer": "sk"})).0, 400);
    assert_eq!(f.asked.lock().unwrap().len(), sent, "the value goes nowhere");
}

#[test]
fn a_turn_streams_as_it_happens() {
    let f = fixture();
    let (token, dev) = f.pair();
    let (store, sess) = (f.store(), f.sess);
    let mut e = f.events(&token);
    let push = |kind: &str, text: &str| f.mobile.push(&store, sess, kind, text);
    push("status", "running");
    assert_eq!(e.next("session")["status"], "running");
    push("agent", "claude");
    push("message", "กำลัง");
    push("tool", "Bash\texecute");
    push("tool_title", "Bash\tls -la");
    push("message", "ดู");
    let live = e.next("live");
    assert_eq!((&live["agent"], &live["text"]), (&json!("claude"), &json!("กำลัง\n\n- รัน ls -la\n\nดู")));

    let q = f.mobile.ask(&f.db, sess, Ask { kind: "permission", title: "rm".into(), ..Default::default() });
    assert_eq!(e.next("ask")["ask"]["id"], json!(q));
    f.mobile.answered(&q);
    assert_eq!(e.next("ask")["ask"], Value::Null);

    say(&Store::open(Path::new(&f.db)).unwrap(), sess, EventKind::Msg, "claude", "จบ");
    push("events", "");
    push("status", "idle");
    let mut last = e.next("message");
    while last["message"]["text"] != "จบ" {
        last = e.next("message");
    }
    f.mobile.failed(&f.db, sess, "โควตาหมด");
    assert_eq!(e.next("message")["message"]["text"], "โควตาหมด");

    // Unpaired: the open stream ends too, at its next beat.
    f.mobile.revoke(&dev);
    push("status", "running");
    let t = Instant::now();
    while e.line().is_some() {}
    assert!(t.elapsed() < Duration::from_secs(11));
}

#[test]
fn children_and_lanes_are_not_sessions_of_their_own() {
    let f = fixture();
    let (token, _) = f.pair();
    let st = Store::open(Path::new(&f.db)).unwrap();
    let child = ledger::new_session(st.conn(), "child", "/tmp").unwrap();
    say(&st, child, EventKind::Msg, "codex", "งานลูก");
    st.conn().execute("INSERT INTO subagent(parent_sess, child_sess, role, task, status, created_ms, updated_ms) VALUES (?1, ?2, 'r', 't', 'running', 0, 0)", [f.sess, child]).unwrap();
    let lane = ledger::fork(st.conn(), f.sess, 1, "lane").unwrap();
    say(&st, lane, EventKind::Msg, "codex", "เลน");
    let (_, all) = f.call(&token, "GET", "/api/mobile/v1/sessions", Value::Null);
    assert_eq!(all["sessions"].as_array().unwrap().len(), 1, "{all}");
}

#[test]
fn a_value_that_looks_like_a_secret_stays_on_the_mac() {
    let f = fixture();
    let (token, _) = f.pair();
    // Built here so no key-shaped literal sits in the repository.
    let key = format!("ghp_{}", "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5");
    f.mobile.ask(&f.db, f.sess, Ask { kind: "permission", title: format!("curl -H {key}"), ..Default::default() });
    let (_, p) = f.call(&token, "GET", &format!("/api/mobile/v1/sessions/{}", f.id(&token)), Value::Null);
    assert!(p["ask"]["title"].as_str().unwrap().starts_with("curl"));
    assert!(!p.to_string().contains(&key), "{p}");
}

#[test]
fn stopping_gives_back_what_was_queued() {
    let f = fixture();
    let (token, _) = f.pair();
    let id = f.id(&token);
    let path = format!("/api/mobile/v1/sessions/{id}/stop");
    assert_eq!(f.call(&token, "POST", &path, json!({})), (200, json!({"ok": true, "text": ""})));
    *f.reply.lock().unwrap() = json!({"ok": true, "text": "ต่อด้วยข้อสอง"});
    assert_eq!(f.call(&token, "POST", &path, json!({})).1["text"], "ต่อด้วยข้อสอง");
}

#[test]
fn the_certificate_is_made_once_and_only_the_owner_can_read_the_key() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (cert, key) = chorus_daemon::mobile::identity(tmp.path()).unwrap();
    let first = std::fs::read(&cert).unwrap();
    assert_eq!(chorus_daemon::mobile::identity(tmp.path()).unwrap(), (cert.clone(), key.clone()));
    assert_eq!(std::fs::read(&cert).unwrap(), first, "a new one would unpair every phone");
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    let dir = key.parent().unwrap();
    assert_eq!(std::fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2, "no plain-text copies left behind");
}

#[test]
fn plain_http_is_never_offered_to_the_network() {
    let f = fixture();
    if let Some(ip) = chorus_daemon::pairing::lan_address() {
        assert!(TcpStream::connect_timeout(&(ip, f.port).into(), Duration::from_secs(1)).is_err());
    }
}

/// Found on the network, no QR code: the phone promises a number, the person
/// sees six digits on the Mac, and only their yes makes a token.
#[test]
fn a_phone_pairs_with_six_digits_only_after_a_yes() {
    let f = fixture();
    let sha = |s: &str| {
        let mut p = std::process::Command::new("/usr/bin/openssl")
            .args(["dgst", "-sha256"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        String::from_utf8(p.wait_with_output().unwrap().stdout).unwrap().trim().rsplit(' ').next().unwrap().to_string()
    };
    let post = |step: &str, body: Value| f.call("", "POST", &format!("/api/pairing/{step}"), body);
    let number = "1".repeat(64);
    let knock = || {
        let (code, r) = post("hello", json!({"promise": sha(&number), "device_name": "iPad"}));
        assert_eq!(code, 200, "{r}");
        assert_eq!(f.mobile.status()["knock"], Value::Null, "asked before the promise was kept");
        let id = r["id"].as_str().unwrap().to_string();
        assert_eq!(post("open", json!({"id": id, "number": number})).0, 200);
        id
    };

    let id = knock();
    assert_eq!(post("wait", json!({"id": id})), (200, json!({"status": "waiting"})));
    let shown = f.mobile.status()["knock"].clone();
    assert_eq!(shown["name"], "iPad");
    assert_eq!(shown["code"].as_str().unwrap().len(), 6);
    assert!(f.mobile.status()["devices"].as_array().unwrap().is_empty());
    for _ in 0..100 {
        if f.asked.lock().unwrap().iter().any(|v| v["op"] == "knock") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(f.asked.lock().unwrap().iter().any(|v| v["op"] == "knock"), "the app was not told");

    assert!(f.mobile.answer_knock(shown["id"].as_str().unwrap(), true));
    let (code, got) = post("wait", json!({"id": id}));
    assert_eq!((code, got["status"].as_str()), (200, Some("allowed")));
    assert_eq!(f.call(got["auth_token"].as_str().unwrap(), "GET", "/api/mobile/v1/sessions", json!({})).0, 200);
    assert_eq!(f.mobile.status()["devices"].as_array().unwrap().len(), 1);
    assert_eq!(f.mobile.status()["knock"], Value::Null);

    // The phone changed its mind: the question goes away.
    let id = knock();
    post("cancel", json!({"id": id}));
    assert_eq!(f.mobile.status()["knock"], Value::Null);
    assert_eq!(post("wait", json!({"id": id})).0, 410);

    let id = knock();
    let shown = f.mobile.status()["knock"]["id"].as_str().unwrap().to_string();
    assert!(f.mobile.answer_knock(&shown, false));
    assert_eq!(post("wait", json!({"id": id})).0, 403);
    assert_eq!(post("hello", json!({"promise": sha(&number)})).0, 429);
    assert_eq!(f.mobile.status()["devices"].as_array().unwrap().len(), 1);
}
