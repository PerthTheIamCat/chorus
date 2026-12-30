//! Pairing without a QR code: the phone finds this Mac on the network, both
//! show the same six digits, and the person allows it on the Mac.
//!
//! Anyone on the network can pretend to be this Mac, so the digits come from
//! the certificate the phone saw and from a number each side picked. The phone
//! promises its number (sends the hash) before it learns the Mac's. Someone in
//! the middle therefore has one try in a million at making both screens agree,
//! and every try is a question on the person's screen.

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Between the promise and the number: the phone does it at once.
const REVEAL: Duration = Duration::from_secs(10);
/// A waiting phone asks every second. Silent this long, it is gone.
const SILENT: Duration = Duration::from_secs(15);
const PATIENCE: Duration = Duration::from_secs(120);
/// After a no, so that asking again and again is not a way in.
const QUIET: Duration = Duration::from_secs(20);

pub type Refused = (u16, &'static str);
const GONE: Refused = (410, "คำขอจับคู่หมดเวลาแล้ว ลองใหม่อีกครั้ง");

enum Answer {
    Waiting,
    Allowed(Option<Value>),
    Denied,
}

struct Knock {
    id: String,
    name: String,
    promise: String,
    nonce: String,
    /// Set once the phone kept its promise; the person is asked from then on.
    code: Option<String>,
    answer: Answer,
    since: Instant,
    seen: Instant,
}

/// One phone at a time.
#[derive(Default)]
pub struct Knocks {
    now: Option<Knock>,
    quiet: Option<Instant>,
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Lowercase hex. The same tool that made the certificate.
pub fn sha256(data: &[u8]) -> std::io::Result<String> {
    let mut p = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut i) = p.stdin.take() {
        i.write_all(data)?;
    }
    let out = String::from_utf8_lossy(&p.wait_with_output()?.stdout).trim().to_string();
    let hash = out.rsplit(' ').next().unwrap_or_default().to_string();
    if is_hash(&hash) { Ok(hash) } else { Err(std::io::Error::other("no hash from openssl")) }
}

/// What both screens show. `docs/mobile/api.md` has the same recipe.
pub fn code(pin: &str, phone: &str, mac: &str) -> std::io::Result<String> {
    let h = sha256(format!("chorus-pair-1|{pin}|{phone}|{mac}").as_bytes())?;
    let n = u32::from_str_radix(&h[..8], 16).map_err(std::io::Error::other)?;
    Ok(format!("{:06}", n % 1_000_000))
}

/// The phone names itself, so it is only text, and short.
fn plain(name: &str) -> String {
    let hidden = |c: &char| c.is_control() || matches!(*c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    let s: String = name.chars().filter(|c| !hidden(c)).take(40).collect();
    let s = s.trim();
    if s.is_empty() { "มือถือ".into() } else { s.into() }
}

impl Knocks {
    fn tidy(&mut self, now: Instant) {
        let over = self.now.as_ref().is_some_and(|k| {
            let age = now.saturating_duration_since(k.since);
            age > PATIENCE || (k.code.is_none() && age > REVEAL) || now.saturating_duration_since(k.seen) > SILENT
        });
        if over {
            self.now = None;
        }
    }

    fn known(&mut self, id: &str, now: Instant) -> Result<&mut Knock, Refused> {
        self.tidy(now);
        let k = self.now.as_mut().filter(|k| k.id == id).ok_or(GONE)?;
        k.seen = now;
        Ok(k)
    }

    /// A phone promises its number and gets this Mac's.
    pub fn hello(&mut self, promise: &str, name: &str, id: String, nonce: String, now: Instant) -> Result<Value, Refused> {
        if !is_hash(promise) {
            return Err((400, "คำขอจับคู่ไม่ถูกต้อง"));
        }
        self.tidy(now);
        if self.quiet.is_some_and(|q| now < q) {
            return Err((429, "เพิ่งมีคำขอที่ไม่ได้รับอนุญาต รอสักครู่แล้วลองใหม่"));
        }
        // An answered one is over as soon as someone else asks.
        if self.now.as_ref().is_some_and(|k| matches!(k.answer, Answer::Waiting)) {
            return Err((409, "มีเครื่องอื่นกำลังขอจับคู่อยู่ รอสักครู่แล้วลองใหม่"));
        }
        let reply = json!({"id": id, "nonce": nonce});
        self.now = Some(Knock { id, name: plain(name), promise: promise.into(), nonce, code: None, answer: Answer::Waiting, since: now, seen: now });
        Ok(reply)
    }

    /// The phone's number. From here the person is asked.
    pub fn open(&mut self, id: &str, number: &str, pin: &str, now: Instant) -> Result<(), Refused> {
        const FAILED: Refused = (500, "สร้างเลขจับคู่ไม่ได้ ลองใหม่อีกครั้ง");
        let k = self.known(id, now)?;
        // A second number would be a second guess at the digits.
        let kept = k.code.is_none() && is_hash(number) && sha256(number.as_bytes()).map_err(|_| FAILED)? == k.promise;
        if !kept {
            self.now = None;
            return Err((400, "คำขอจับคู่ไม่ถูกต้อง"));
        }
        k.code = Some(code(pin, number, &k.nonce).map_err(|_| FAILED)?);
        Ok(())
    }

    /// What the phone hears while it waits. `admit` makes it a paired device,
    /// once, when it comes to collect.
    pub fn wait(&mut self, id: &str, now: Instant, admit: impl FnOnce(&str) -> Result<Value, String>) -> Result<Value, Refused> {
        let k = self.known(id, now)?;
        match &mut k.answer {
            Answer::Waiting => Ok(json!({"status": "waiting"})),
            Answer::Denied => {
                self.now = None;
                Err((403, "Mac ไม่อนุญาตให้จับคู่"))
            }
            // Kept: the reply may be lost on the way and asked for again.
            Answer::Allowed(Some(v)) => Ok(v.clone()),
            Answer::Allowed(got) => {
                let mut v = admit(&k.name).map_err(|_| (500, "บันทึกมือถือเครื่องนี้ไม่ได้ ลองใหม่อีกครั้ง"))?;
                v["status"] = "allowed".into();
                *got = Some(v.clone());
                Ok(v)
            }
        }
    }

    /// The phone gave up.
    pub fn cancel(&mut self, id: &str) {
        self.now.take_if(|k| k.id == id);
    }

    pub fn clear(&mut self) {
        self.now = None;
    }

    /// The person's answer. False when that question is over.
    pub fn answer(&mut self, id: &str, allow: bool, now: Instant) -> bool {
        self.tidy(now);
        let Some(k) = self.now.as_mut().filter(|k| k.id == id && k.code.is_some() && matches!(k.answer, Answer::Waiting)) else {
            return false;
        };
        k.answer = if allow { Answer::Allowed(None) } else { Answer::Denied };
        if !allow {
            self.quiet = Some(now + QUIET);
        }
        true
    }

    /// The question for the person: `{id, name, code}`.
    pub fn asking(&mut self, now: Instant) -> Option<Value> {
        self.tidy(now);
        let k = self.now.as_ref().filter(|k| matches!(k.answer, Answer::Waiting))?;
        Some(json!({"id": k.id, "name": k.name, "code": k.code.as_ref()?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = "ab";

    fn number(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn asked(ks: &mut Knocks, t: Instant) {
        ks.hello(&sha256(number('1').as_bytes()).unwrap(), "iPad", "a".into(), number('2'), t).unwrap();
        ks.open("a", &number('1'), PIN, t).unwrap();
    }

    fn paired(name: &str) -> Result<Value, String> {
        Ok(json!({ "auth_token": name }))
    }

    /// The phones compute this too: same vector in their tests.
    #[test]
    fn the_digits_are_the_ones_the_phones_compute() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(code(&number('a'), &number('1'), &number('2')).unwrap(), "541291");
    }

    #[test]
    fn nobody_is_asked_until_the_promise_is_kept_and_a_wrong_number_ends_it() {
        let (mut ks, t) = (Knocks::default(), Instant::now());
        ks.hello(&sha256(number('1').as_bytes()).unwrap(), "iPad", "a".into(), number('2'), t).unwrap();
        assert!(ks.asking(t).is_none() && !ks.answer("a", true, t));
        assert_eq!(ks.open("a", &number('3'), PIN, t).unwrap_err().0, 400);
        assert_eq!(ks.wait("a", t, paired).unwrap_err().0, 410);
        // Nor may the number change once the digits are up.
        asked(&mut ks, t);
        assert_eq!(ks.open("a", &number('1'), PIN, t).unwrap_err().0, 400);
        assert!(ks.asking(t).is_none());
    }

    #[test]
    fn only_a_yes_pairs_and_only_once() {
        let (mut ks, t) = (Knocks::default(), Instant::now());
        asked(&mut ks, t);
        assert_eq!(ks.wait("a", t, |_| panic!("not allowed yet")).unwrap()["status"], "waiting");
        assert!(!ks.answer("b", true, t), "an answer is for the question on screen");
        assert!(ks.answer("a", true, t));
        assert_eq!(ks.wait("a", t, paired).unwrap()["auth_token"], "iPad");
        assert_eq!(ks.wait("a", t, |_| panic!("paired twice")).unwrap()["status"], "allowed");
    }

    #[test]
    fn a_no_is_heard_and_followed_by_quiet() {
        let (mut ks, t) = (Knocks::default(), Instant::now());
        asked(&mut ks, t);
        assert!(ks.answer("a", false, t));
        assert_eq!(ks.wait("a", t, |_| panic!("denied")).unwrap_err().0, 403);
        let again = |ks: &mut Knocks, t| ks.hello(&number('1'), "x", "c".into(), number('2'), t);
        assert_eq!(again(&mut ks, t).unwrap_err().0, 429);
        assert!(again(&mut ks, t + QUIET).is_ok());
    }

    #[test]
    fn one_at_a_time_and_a_phone_that_left_makes_room() {
        let (mut ks, t) = (Knocks::default(), Instant::now());
        asked(&mut ks, t);
        let again = |ks: &mut Knocks, t| ks.hello(&number('1'), "x", "c".into(), number('2'), t);
        assert_eq!(again(&mut ks, t).unwrap_err().0, 409);
        assert!(ks.asking(t + SILENT + Duration::from_secs(1)).is_none());
        asked(&mut ks, t);
        ks.cancel("a");
        assert!(again(&mut ks, t).is_ok());
    }

    #[test]
    fn a_name_is_short_plain_text() {
        assert_eq!(plain("iPad\u{202e}\nของฉัน"), "iPadของฉัน");
        assert_eq!(plain(&"x".repeat(99)).len(), 40);
        assert_eq!(plain(" \u{200b}"), "มือถือ");
    }
}
