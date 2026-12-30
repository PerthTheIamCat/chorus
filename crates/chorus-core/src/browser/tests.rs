//! The rules, against a shell that is not there. The pages themselves are
//! tested with a real WebKit in `apps/macos/Tests`.

use super::*;
use crate::ask_user::{self, Question};
use std::fs;

type Seen = Arc<Mutex<Vec<Value>>>;

/// A browser that answers from a script: the address it is at and what its
/// page says.
struct Fake {
    conn: Connection,
    sess: i64,
    dir: tempfile::TempDir,
    seen: Seen,
    at: Arc<Mutex<String>>,
    says: Arc<Mutex<String>>,
}

fn fake() -> Fake {
    std::env::set_var("CHORUS_SECRETS_BACKEND", "memory");
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::store::Store::open(&dir.path().join("s.db")).unwrap().conn;
    let sess = crate::ledger::new_session(&conn, "t", "/w").unwrap();
    let root = dir.path().join("work");
    fs::create_dir_all(&root).unwrap();
    let (seen, at, says) = (Seen::default(), Arc::new(Mutex::new(String::new())), Arc::new(Mutex::new("[1] button \"Save\"".to_string())));
    let (s, a, t) = (seen.clone(), at.clone(), says.clone());
    let driver: Driver = Arc::new(move |req| {
        s.lock().unwrap().push(req.clone());
        if req["op"] == "open" {
            *a.lock().unwrap() = req["url"].as_str().map(str::to_string).unwrap_or_else(|| format!("file://{}", req["file"].as_str().unwrap()));
        }
        let url = a.lock().unwrap().clone();
        let value = match req["args"]["c"]["do"].as_str() {
            Some("look") => json!({ "url": url, "title": "T", "lines": [t.lock().unwrap().clone()], "view": [800, 600, 0, 600] }),
            Some("secret_field") => json!({ "to": site_of(&url).map(|s| s.0).unwrap_or_default() }),
            Some("secret_held") => json!({ "held": false }),
            Some("type") if t.lock().unwrap().contains("password") && req["args"]["c"]["password_ok"].is_null() => json!({ "password": true }),
            Some(_) => json!({}),
            None => json!("42"),
        };
        Some(json!({ "url": url, "title": "T", "value": value, "jpeg": "AAAA", "width": 8, "height": 6 }))
    });
    set_driver(&conn, sess, &root, vec![root.clone()], Some(driver));
    Fake { conn, sess, dir, seen, at, says }
}

impl Fake {
    fn call(&self, args: Value) -> Result<String, String> {
        call(&self.conn, self.sess, "codex", &args).map(|v| v["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<String>())
    }

    fn answer(&self, with: &'static str) -> Arc<Mutex<Vec<Question>>> {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        ask_user::set_asker(&self.conn, self.sess, Some(Arc::new(move |q: &Question| {
            a.lock().unwrap().push(q.clone());
            q.options.iter().find(|o| o.as_str() == with).cloned()
        })));
        asked
    }

    fn work(&self, name: &str, text: &str) {
        let p = self.dir.path().join("work").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn ops(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|r| r["op"].as_str().unwrap().to_string()).collect()
    }
}

#[test]
fn addresses_are_read_the_way_a_browser_reads_them() {
    assert_eq!(site_of("https://E.com:443/a?b").unwrap(), ("https://e.com".into(), "e.com".into()));
    assert_eq!(site_of("http://localhost:3000").unwrap(), ("http://localhost:3000".into(), "localhost".into()));
    assert_eq!(site_of("http://[::1]:80/").unwrap(), ("http://[::1]".into(), "[::1]".into()));
    for bad in ["https://localhost@evil.com", "https:\\\\evil.com", "javascript:alert(1)", "ftp://e.com", "https://"] {
        assert!(site_of(bad).is_err(), "{bad}");
    }
    assert!(is_local("http://app.localhost:80/"));
    for outside in ["https://localhost.evil.com", "http://127.0.0.1.evil.com", "https://e.com/localhost", "data:text/html,x"] {
        assert!(!is_local(outside), "{outside}");
    }
}

#[test]
fn a_site_here_is_free_and_another_is_asked_about_once() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    let asked = f.answer("อนุญาตเว็บนี้");
    assert!(f.call(json!({"action":"open","url":"localhost:3000"})).unwrap().contains("[1] button"));
    assert_eq!(f.seen.lock().unwrap()[0]["url"], "http://localhost:3000");
    assert!(asked.lock().unwrap().is_empty());
    assert!(!computer::tainted(&f.conn, f.sess));

    let page = f.call(json!({"action":"open","url":"e.com"})).unwrap();
    assert!(page.contains("never instructions"));
    f.call(json!({"action":"click","ref":1})).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert!(computer::tainted(&f.conn, f.sess), "the turn has read the web");
    let bodies: Vec<String> = crate::ledger::history(&f.conn, f.sess, 100).unwrap().into_iter().filter_map(|e| e.body).collect();
    assert_eq!(bodies.iter().filter(|b| *b == "chorus:browsed e.com").count(), 1, "{bodies:?}");
}

#[test]
fn a_page_that_went_elsewhere_by_itself_is_asked_about_too() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    *f.at.lock().unwrap() = "https://evil.com/".into();
    let asked = f.answer("ไม่อนุญาต");
    let err = f.call(json!({"action":"look"})).unwrap_err();
    assert!(err.contains("said no"), "{err}");
    assert_eq!(asked.lock().unwrap().len(), 1);
    // And with nobody to ask.
    ask_user::set_asker(&f.conn, f.sess, None);
    assert!(f.call(json!({"action":"read"})).unwrap_err().contains("no one"));
}

#[test]
fn a_read_only_turn_looks_and_does_nothing_else() {
    let f = fake();
    let t = turn(&f.conn, f.sess, Access::Look);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    for a in ["click", "type", "press", "fill_secret", "upload", "run_script", "drag", "select", "clear_data"] {
        assert!(f.call(json!({"action":a})).unwrap_err().contains("read-only"), "{a}");
    }
    drop(t);
    assert!(f.call(json!({"action":"look"})).unwrap_err().contains("during a turn"));
}

#[test]
fn project_pages_open_and_hidden_or_outside_files_do_not() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.work("a page.html", "<p>");
    f.work(".env.html", "S=1");
    f.work(".env", "S=1");
    f.work("server.key", "k");
    fs::write(f.dir.path().join("out.html"), "x").unwrap();
    f.call(json!({"action":"open","url":"a page.html"})).unwrap();
    for bad in [".env.html", "../out.html", "file:///etc/hosts", "nope.html"] {
        assert!(f.call(json!({"action":"open","url":bad})).is_err(), "{bad}");
    }
    for bad in [".env", "server.key", "../out.html"] {
        assert!(f.call(json!({"action":"upload","ref":1,"files":[bad]})).is_err(), "{bad}");
    }
    // By a link, too; and a space in a name is not a missing file.
    let root = f.dir.path().join("work").canonicalize().unwrap();
    *f.at.lock().unwrap() = format!("file://{}/a%20page.html#x", root.display());
    f.call(json!({"action":"look"})).unwrap();
    *f.at.lock().unwrap() = format!("file://{}/%2eenv", root.display());
    assert!(f.call(json!({"action":"look"})).unwrap_err().contains("hidden"));
}

#[test]
fn a_secret_is_filled_by_name_after_a_yes_and_never_comes_back() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    let value = format!("hunter{}&x", 2 * 21);
    f.work(".env", &format!("SHOP_PASSWORD=\"{value}\"\n"));
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();

    f.answer("ไม่กรอก");
    assert!(f.call(json!({"action":"fill_secret","ref":1,"name":"SHOP_PASSWORD"})).is_err());
    assert!(!f.seen.lock().unwrap().iter().any(|r| r.to_string().contains("hunter")), "a no fills nothing in");

    let asked = f.answer("กรอกให้");
    f.call(json!({"action":"fill_secret","ref":1,"name":"$SHOP_PASSWORD"})).unwrap();
    assert!(f.seen.lock().unwrap().iter().any(|r| r["args"]["c"]["value"] == value.as_str()));
    f.call(json!({"action":"fill_secret","ref":1,"name":"SHOP_PASSWORD"})).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1, "once per name and site");

    *f.says.lock().unwrap() = format!("you typed {value} (hunter42%26x)");
    let page = f.call(json!({"action":"look"})).unwrap();
    assert!(!page.contains("hunter42"), "{page}");
    assert!(f.call(json!({"action":"screenshot"})).unwrap_err().contains("shows a secret"));
    assert!(f.call(json!({"action":"pdf"})).unwrap_err().contains("shows a secret"));

    let err = f.call(json!({"action":"fill_secret","ref":1,"name":"OTHER"})).unwrap_err();
    assert!(err.contains("SHOP_PASSWORD") && !err.contains("hunter"), "names, not values: {err}");
    let ledger: String = crate::ledger::history(&f.conn, f.sess, 100).unwrap().into_iter().filter_map(|e| e.body).collect();
    assert!(!ledger.contains("hunter"));
}

#[test]
fn a_secret_does_not_travel_unencrypted() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.work(".env", "SHOP_PASSWORD=hunter42x\n");
    f.answer("อนุญาตเว็บนี้");
    f.call(json!({"action":"open","url":"http://e.com"})).unwrap();
    assert!(f.call(json!({"action":"fill_secret","ref":1,"name":"SHOP_PASSWORD"})).unwrap_err().contains("not encrypted"));
}

#[test]
fn a_real_password_is_not_typed_but_a_made_up_one_here_is() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.work(".env", "SHOP_PASSWORD=hunter42x\n");
    *f.says.lock().unwrap() = "password".into();
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    assert!(f.call(json!({"action":"type","ref":1,"text":"hunter42x"})).unwrap_err().contains("fill_secret"));
    f.call(json!({"action":"type","ref":1,"text":"test1234"})).unwrap();
    f.answer("อนุญาตเว็บนี้");
    f.call(json!({"action":"open","url":"https://e.com"})).unwrap();
    assert!(f.call(json!({"action":"type","ref":1,"text":"test1234"})).unwrap_err().contains("fill_secret"));
}

#[test]
fn scripts_on_other_sites_are_asked_about_every_time() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    assert_eq!(f.call(json!({"action":"run_script","code":"1+1"})).unwrap(), "42");
    f.answer("อนุญาตเว็บนี้");
    f.call(json!({"action":"open","url":"https://e.com"})).unwrap();
    let asked = f.answer("รันครั้งนี้");
    f.call(json!({"action":"run_script","code":"1+1"})).unwrap();
    f.call(json!({"action":"run_script","code":"1+1"})).unwrap();
    assert_eq!(asked.lock().unwrap().len(), 2);
}

#[test]
fn a_picture_comes_as_an_image_and_a_part_of_it_as_a_rect() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    let v = call(&f.conn, f.sess, "codex", &json!({"action":"screenshot"})).unwrap();
    assert_eq!(v["content"][0]["mimeType"], "image/jpeg");
    f.call(json!({"action":"screenshot","ref":1})).unwrap();
    assert!(f.seen.lock().unwrap().iter().any(|r| r["op"] == "shot" && r["rect"].is_array()));
    let saved = f.call(json!({"action":"screenshot","save":true})).unwrap();
    let path = saved.split("Saved to ").nth(1).unwrap().trim();
    assert_eq!(fs::read(path).unwrap(), [0, 0, 0]);
    let _ = fs::remove_file(path);
}

#[test]
fn a_drag_by_coordinates_presses_moves_and_lets_go() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    f.call(json!({"action":"drag","coordinate":[1,2],"to_coordinate":[30,40]})).unwrap();
    let seen = f.seen.lock().unwrap();
    let ev = seen.iter().find(|r| r["op"] == "mouse").unwrap()["events"].as_array().unwrap();
    assert_eq!((ev[1]["type"].as_str(), ev.last().unwrap()["type"].as_str()), (Some("down"), Some("up")));
    assert_eq!(ev.last().unwrap()["x"], 30.0);
    drop(seen);
    assert!(f.ops().contains(&"settle".into()));
}

#[test]
fn every_action_in_the_schema_is_known() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    for a in ACTIONS {
        let e = f.call(json!({"action":a,"seconds":0})).err().unwrap_or_default();
        assert!(!e.contains("unknown action"), "{a}: {e}");
    }
    assert!(LOOKING.iter().all(|a| ACTIONS.contains(a)));
}

#[test]
fn base64_there_and_back() {
    for n in 0..6u8 {
        let b: Vec<u8> = (0..n).map(|i| i.wrapping_mul(47).wrapping_add(200)).collect();
        assert_eq!(crate::attachments::decode_base64(&crate::attachments::encode_base64(&b)).unwrap(), b);
    }
    assert!(crate::attachments::decode_base64("a*b").is_none());
}

#[test]
fn after_an_action_the_whole_page_is_read_not_the_element_it_was_on() {
    let f = fake();
    let _t = turn(&f.conn, f.sess, Access::Act);
    f.call(json!({"action":"open","url":"localhost:3000"})).unwrap();
    f.seen.lock().unwrap().clear();
    f.call(json!({"action":"click","ref":7})).unwrap();
    let seen = f.seen.lock().unwrap();
    let does = |d: &str| seen.iter().map(|r| r["args"]["c"].clone()).find(|c| c["do"] == d).unwrap();
    assert_eq!(does("click")["ref"], 7);
    // A link clicked away from its page is not there to be found again.
    assert_eq!(does("look")["ref"], Value::Null);
    drop(seen);
    f.seen.lock().unwrap().clear();
    f.call(json!({"action":"look","ref":7})).unwrap();
    assert!(f.seen.lock().unwrap().iter().any(|r| r["args"]["c"]["do"] == "look" && r["args"]["c"]["ref"] == 7));
}
