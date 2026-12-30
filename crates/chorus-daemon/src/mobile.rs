//! What a paired phone talks to: `docs/mobile/api.md`, served by the app
//! itself, because the app is where turns run and questions wait.
//!
//! Reading comes straight from the ledgers here. Everything that acts (send,
//! stop, answer) goes through [`Shell`], the same path as the person's own
//! click, so the window and the phone never disagree.
//!
//! This is plain HTTP and listens on loopback only. The app puts TLS in front
//! of it on the local network (`PhoneDoor.swift`) with the key made here, and
//! a phone accepts only the certificate it paired with: from the QR code, or
//! from six digits compared by the person (`knock.rs`).

use crate::http::{read_head, write_json, Head, HttpRequest, MAX_BODY_BYTES};
use crate::knock::{sha256, Knocks};
use crate::pairing::{lan_address, secure_token, PairingManager};
use chorus_core::{actor, journal, ledger, secrets, EventKind, Store};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Fixed: a paired phone remembers it.
pub const PORT: u16 = 47832;
/// One beat of the event stream: text arrives in chunks far faster than a
/// phone needs to draw.
const BEAT: Duration = Duration::from_millis(200);
const KEEPALIVE: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 48;
const MAX_TEXT: usize = 100_000;
const MAX_SESSIONS: usize = 300;

pub fn port() -> u16 {
    std::env::var("CHORUS_MOBILE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT)
}

/// `~/.chorus/phones.json`, or under `CHORUS_STATE_DIR`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("CHORUS_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".chorus")))
        .map(|d| d.join("phones.json"))
}

fn bonjour_name() -> Option<String> {
    let o = std::process::Command::new("/usr/sbin/scutil").args(["--get", "LocalHostName"]).output().ok()?;
    let n = String::from_utf8(o.stdout).ok()?.trim().to_string();
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then_some(n)
}

/// This Mac's certificate and private key (DER), made once. Paired phones
/// remember the certificate, so losing it means pairing again.
pub fn identity(dir: &Path) -> std::io::Result<(PathBuf, PathBuf)> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let home = dir.join("phone-key");
    let (cert, key) = (home.join("cert.der"), home.join("key.der"));
    if cert.is_file() && key.is_file() {
        return Ok((cert, key));
    }
    std::fs::create_dir_all(dir)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home)?;
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))?;
    let run = |args: &[&str]| {
        let o = std::process::Command::new("/usr/bin/openssl").args(args).current_dir(&home).output()?;
        if o.status.success() { Ok(()) } else { Err(std::io::Error::other(String::from_utf8_lossy(&o.stderr).trim().to_string())) }
    };
    let made = run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256", "-days", "7300", "-subj", "/CN=Chorus", "-keyout", "key.pem", "-out", "cert.pem"])
        .and_then(|()| run(&["rsa", "-in", "key.pem", "-outform", "DER", "-out", "key.der"]))
        .and_then(|()| std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)))
        // Last: with it in place the pair counts as made.
        .and_then(|()| run(&["x509", "-in", "cert.pem", "-outform", "DER", "-out", "cert.der"]));
    for pem in ["key.pem", "cert.pem"] {
        let _ = std::fs::remove_file(home.join(pem));
    }
    made.map(|()| (cert, key))
}

/// Does what the phone asked, in the app. Blocks until done.
/// `{"op":"send"|"stop"|"answer","folder","db","session",…}` in,
/// `{"ok":true,…}` or `{"error":"…"}` out. `{"op":"knock"}`: `status` has a
/// new `knock` to show.
pub type Shell = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

/// A folder the person has as a project, and its ledger.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Project {
    pub name: String,
    pub folder: String,
    pub db: String,
}

/// A session: its ledger's canonical path (what pushes carry) and its id.
type Key = (String, i64);

/// Something that waits for the person.
#[derive(Debug, Clone, Default)]
pub struct Ask {
    /// `permission`, `question`, `secret` or `variants`.
    pub kind: &'static str,
    pub agent: String,
    pub title: String,
    pub detail: String,
    pub options: Vec<String>,
    pub allow_other: bool,
}

struct Waiting {
    id: String,
    key: Key,
    ask: Ask,
}

enum Part {
    Text(String),
    Tool(String),
}

/// What a turn is doing, from the pushes of the app.
#[derive(Default)]
struct Live {
    status: String,
    agent: String,
    parts: Vec<Part>,
    /// Why the last turn failed, in the person's words.
    error: Option<String>,
    /// Ledger rows up to here went out as `message` events.
    sent: i64,
}

/// What changed for one session since the last beat.
#[derive(Default, Clone, Copy)]
struct Dirty {
    session: bool,
    messages: bool,
    live: bool,
    ask: bool,
}

#[derive(Default)]
struct State {
    projects: Vec<Project>,
    live: HashMap<Key, Live>,
    asks: Vec<Waiting>,
    dirty: HashMap<Key, Dirty>,
    /// `client_id`s already taken, newest last.
    seen: VecDeque<String>,
    streams: Vec<(u64, mpsc::SyncSender<Arc<str>>)>,
    open: HashMap<IpAddr, Arc<AtomicBool>>,
    on: bool,
    problem: Option<String>,
}

struct Inner {
    shell: Shell,
    pairing: PairingManager,
    knocks: Mutex<Knocks>,
    /// Where the certificate is.
    dir: PathBuf,
    port: u16,
    state: Mutex<State>,
    beat: Condvar,
    ids: AtomicU64,
    connections: AtomicUsize,
}

#[derive(Clone)]
pub struct Mobile {
    inner: Arc<Inner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn mask(s: &str) -> String {
    secrets::user_vault().mask(s).text
}

fn canonical(db: &str) -> String {
    std::fs::canonicalize(db).map_or_else(|_| db.to_string(), |p| p.to_string_lossy().into_owned())
}

/// The part of a session's public id that names its ledger. Not a secret; it
/// only keeps paths of this Mac off the wire.
fn tag(store: &str) -> String {
    blake3::hash(store.as_bytes()).to_hex()[..12].to_string()
}

fn public_id(key: &Key) -> String {
    format!("{}-{}", tag(&key.0), key.1)
}

impl Mobile {
    /// Nothing listens until [`Self::set_on`].
    pub fn start(store: PathBuf, port: u16, shell: Shell) -> std::io::Result<Self> {
        let dir = store.parent().map(Path::to_path_buf).unwrap_or_default();
        let pairing = PairingManager::new().with_store(store)?.with_endpoint(Some(format!("http://127.0.0.1:{port}")));
        let inner = Arc::new(Inner {
            shell,
            pairing,
            knocks: Mutex::default(),
            dir,
            port,
            state: Mutex::default(),
            beat: Condvar::new(),
            ids: AtomicU64::new(1),
            connections: AtomicUsize::new(0),
        });
        let worker = inner.clone();
        std::thread::Builder::new().name("chorus.mobile".into()).spawn(move || worker.deliver())?;
        Ok(Self { inner })
    }

    pub fn pairing(&self) -> &PairingManager {
        &self.inner.pairing
    }

    /// Open or close the door. While on, a port that was taken is tried again.
    pub fn set_on(&self, on: bool) {
        let start = {
            let mut s = lock(&self.inner.state);
            let start = on && !s.on;
            s.on = on;
            if !on {
                s.streams.clear();
                s.problem = None;
            }
            start
        };
        if !on {
            lock(&self.inner.knocks).clear();
        }
        self.inner.bind();
        if start {
            let inner = self.inner.clone();
            std::thread::spawn(move || {
                while lock(&inner.state).on {
                    std::thread::sleep(Duration::from_secs(10));
                    inner.bind();
                }
            });
        }
    }

    /// A link for one phone, good for five minutes. `pin`: the SHA-256 of the
    /// certificate the app answers with.
    pub fn link(&self, pin: &str) -> Result<String, String> {
        if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("bad certificate hash".into());
        }
        let endpoint = self.inner.endpoint(pin).ok_or("Mac ยังไม่ได้ต่อ Wi-Fi หรือสาย LAN")?;
        Ok(self.inner.pairing.initiate_host_session().map_err(|e| e.to_string())?.link(&endpoint))
    }

    /// The person's answer to the `knock` in `status`.
    pub fn answer_knock(&self, id: &str, allow: bool) -> bool {
        lock(&self.inner.knocks).answer(id, allow, Instant::now())
    }

    pub fn status(&self) -> Value {
        let knock = lock(&self.inner.knocks).asking(Instant::now());
        let mut devices = self.inner.pairing.list_devices();
        devices.sort_by_key(|d| d.paired_at);
        let devices: Vec<Value> = devices
            .iter()
            .map(|d| json!({"device_id": d.device_id, "device_name": d.device_name, "paired_at": d.paired_at, "last_seen_at": d.last_seen_at}))
            .collect();
        let s = lock(&self.inner.state);
        json!({
            "ok": true, "on": s.on, "port": self.inner.port, "problem": s.problem,
            // Where the app should listen for phones; null without a network.
            // One up from `port`: Network.framework will not share a port with
            // loopback, even at another address.
            "tls_port": self.inner.port.wrapping_add(1),
            "address": s.on.then(lan_address).flatten().map(|ip| ip.to_string()),
            "devices": devices,
            // A phone that found this Mac and waits for a yes: {id, name, code}.
            "knock": knock,
        })
    }

    /// Unpair: its token stops working now, and so does its open stream.
    pub fn revoke(&self, device_id: &str) -> bool {
        self.inner.pairing.revoke_device(device_id)
    }

    pub fn set_projects(&self, projects: Vec<Project>) {
        lock(&self.inner.state).projects = projects;
    }

    /// Why the last turn of this session failed. Not in the ledger, so the
    /// app says it. Cleared by the next turn.
    pub fn failed(&self, db: &str, sess: i64, why: &str) {
        self.inner.touch((canonical(db), sess), |l, d| {
            l.error = Some(why.to_string());
            d.session = true;
            d.messages = true;
        });
    }

    /// One push of the app (`chorus_acp::Push`). Called on the turn's thread.
    pub fn push(&self, store: &str, sess: i64, kind: &str, text: &str) {
        self.inner.touch((store.to_string(), sess), |l, d| match kind {
            "status" => {
                l.status = text.to_string();
                if text == "running" {
                    l.error = None;
                }
                l.parts.clear();
                d.session = true;
            }
            // Someone starts answering; what the one before said is stored.
            "agent" => {
                l.agent = text.split('@').next().unwrap_or(text).to_string();
                l.parts.clear();
                d.session = true;
            }
            "message" => {
                match l.parts.last_mut() {
                    Some(Part::Text(t)) => t.push_str(text),
                    _ => l.parts.push(Part::Text(text.to_string())),
                }
                d.live = true;
            }
            "tool" => {
                let (title, kind) = text.rsplit_once('\t').unwrap_or((text, ""));
                l.parts.push(Part::Tool(format!("{kind}: {title}")));
                d.live = true;
            }
            "tool_title" => {
                if let Some((old, new)) = text.split_once('\t') {
                    for p in l.parts.iter_mut().rev() {
                        if let Part::Tool(t) = p {
                            if let Some(kind) = t.strip_suffix(old).map(str::to_string) {
                                *t = kind + new;
                                break;
                            }
                        }
                    }
                }
                d.live = true;
            }
            "events" => d.messages = true,
            _ => {}
        });
    }

    /// Something waits for the person. The id goes to the shell with the
    /// question, so an answer from the phone reaches that one and no other.
    pub fn ask(&self, db: &str, sess: i64, ask: Ask) -> String {
        let id = format!("q{}", self.inner.ids.fetch_add(1, Ordering::Relaxed));
        let key = (canonical(db), sess);
        lock(&self.inner.state).asks.push(Waiting { id: id.clone(), key: key.clone(), ask });
        self.inner.touch(key, |_, d| {
            d.ask = true;
            d.session = true;
        });
        id
    }

    /// It was answered, on either side.
    pub fn answered(&self, id: &str) {
        let key = {
            let mut s = lock(&self.inner.state);
            let Some(i) = s.asks.iter().position(|w| w.id == id) else { return };
            s.asks.remove(i).key
        };
        self.inner.touch(key, |_, d| {
            d.ask = true;
            d.session = true;
        });
    }
}

// MARK: the socket

struct Permit(Arc<Inner>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Inner {
    /// Make what is listening match what should be.
    fn bind(self: &Arc<Self>) {
        let mut s = lock(&self.state);
        let mut want: Vec<IpAddr> = Vec::new();
        if s.on {
            want.push(Ipv4Addr::LOCALHOST.into());
        }
        let gone: Vec<IpAddr> = s.open.keys().filter(|ip| !want.contains(ip)).copied().collect();
        for ip in gone {
            if let Some(stop) = s.open.remove(&ip) {
                stop.store(true, Ordering::Release);
                // Wakes the blocking accept so the port is released.
                let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, self.port), Duration::from_millis(500));
            }
        }
        for ip in want {
            if s.open.contains_key(&ip) {
                continue;
            }
            match TcpListener::bind((ip, self.port)) {
                Ok(l) => {
                    let stop = Arc::new(AtomicBool::new(false));
                    s.open.insert(ip, stop.clone());
                    s.problem = None;
                    let me = self.clone();
                    std::thread::spawn(move || me.accept(&l, &stop));
                }
                Err(e) => s.problem = Some(format!("เปิดพอร์ต {} ไม่ได้: {e}", self.port)),
            }
        }
    }

    fn accept(self: Arc<Self>, listener: &TcpListener, stop: &AtomicBool) {
        for stream in listener.incoming() {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let Ok(stream) = stream else {
                // Out of file descriptors, say: do not spin on it.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if self.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                self.connections.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let permit = Permit(self.clone());
            std::thread::spawn(move || {
                let _ = permit.0.serve(stream);
            });
        }
    }

    fn serve(&self, mut stream: TcpStream) -> std::io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let _ = stream.set_nodelay(true);
        let mut reader = BufReader::new(stream.try_clone()?);
        let (mut req, len) = match read_head(&mut reader)? {
            Head::Closed => return Ok(()),
            Head::Bad(code, why) => return fail(&mut stream, code, why),
            Head::Ok(req, len) => (req, len),
        };
        // A web page has no business here, whatever it holds.
        if req.headers.contains_key("origin") {
            return fail(&mut stream, 403, "Browser origins are not allowed");
        }
        let pairing = req.method == "POST" && matches!(req.path.as_str(), "/api/pairing/complete" | "/api/pairing/hello" | "/api/pairing/open" | "/api/pairing/wait" | "/api/pairing/cancel");
        let health = req.method == "GET" && req.path == "/health";
        let device = req
            .headers
            .get("authorization")
            .and_then(|h| h.strip_prefix("Bearer "))
            .and_then(|t| self.pairing.verify_token(t).map(|_| t.to_string()));
        if !pairing && !health && device.is_none() {
            return fail(&mut stream, 401, "มือถือเครื่องนี้ยังไม่ได้เชื่อมกับ Mac");
        }
        if len > if pairing { 4096 } else { MAX_BODY_BYTES } {
            return fail(&mut stream, 413, "ข้อความยาวเกินไป");
        }
        req.body.resize(len, 0);
        reader.read_exact(&mut req.body)?;

        if health {
            return write_json(&mut stream, 200, &json!({"status": "ok", "version": env!("CARGO_PKG_VERSION")}));
        }
        if pairing {
            if req.path == "/api/pairing/complete" {
                return self.pair(&mut stream, &req);
            }
            return match self.knock(&req) {
                Ok(v) => write_json(&mut stream, 200, &v),
                Err((code, why)) => fail(&mut stream, code, why),
            };
        }
        if req.method == "GET" && req.path == "/api/mobile/v1/events" {
            return self.stream(stream, &device.unwrap_or_default());
        }
        match self.reply(&req) {
            Ok(v) => write_json(&mut stream, 200, &v),
            Err((code, why)) => fail(&mut stream, code, &why),
        }
    }

    /// How a phone reaches the app, given the certificate it answers with.
    /// None without a network.
    fn endpoint(&self, pin: &str) -> Option<String> {
        let ip = lan_address()?;
        // The address changes with the router's mood; the name does not.
        let host = bonjour_name().map(|n| format!("&host={n}.local")).unwrap_or_default();
        Some(format!("https://{ip}:{}#pin={pin}{host}", self.port.wrapping_add(1)))
    }

    /// Pairing with six digits (`knock.rs`).
    fn knock(&self, req: &HttpRequest) -> Result<Value, (u16, &'static str)> {
        const FAILED: (u16, &str) = (500, "จับคู่ไม่ได้ ลองใหม่อีกครั้ง");
        let b: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let text = |k: &str| b[k].as_str().unwrap_or_default();
        let pin = || {
            let cert = identity(&self.dir).and_then(|(cert, _)| std::fs::read(cert)).map_err(|_| FAILED)?;
            sha256(&cert).map_err(|_| FAILED)
        };
        match req.path.rsplit('/').next().unwrap_or_default() {
            "hello" => {
                let (id, nonce) = (secure_token().map_err(|_| FAILED)?, secure_token().map_err(|_| FAILED)?);
                lock(&self.knocks).hello(text("promise"), text("device_name"), id, nonce, Instant::now())
            }
            "open" => {
                let pin = pin()?;
                lock(&self.knocks).open(text("id"), text("number"), &pin, Instant::now())?;
                // The app shows the question; it blocks, the phone does not wait for it.
                let shell = self.shell.clone();
                std::thread::spawn(move || shell(&json!({"op": "knock", "folder": "", "db": "", "session": 0})));
                Ok(json!({"ok": true}))
            }
            "wait" => {
                let endpoint = self.endpoint(&pin()?);
                lock(&self.knocks).wait(text("id"), Instant::now(), |name| {
                    let d = self.pairing.admit(name).map_err(|e| e.to_string())?;
                    let mut v = serde_json::to_value(&d).map_err(|e| e.to_string())?;
                    v["endpoint"] = endpoint.into();
                    Ok(v)
                })
            }
            _ => {
                lock(&self.knocks).cancel(text("id"));
                Ok(json!({"ok": true}))
            }
        }
    }

    fn pair(&self, stream: &mut TcpStream, req: &HttpRequest) -> std::io::Result<()> {
        let b: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let name: String = b["device_name"].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect();
        let name = if name.trim().is_empty() { "มือถือ" } else { name.trim() };
        match self.pairing.complete_pairing(b["pairing_token"].as_str().unwrap_or_default(), name) {
            Ok(d) => write_json(stream, 200, &serde_json::to_value(&d).unwrap_or_default()),
            Err(_) => fail(stream, 400, "รหัสเชื่อมไม่ถูกต้องหรือหมดอายุ เปิด QR ใหม่บน Mac แล้วลองอีกครั้ง"),
        }
    }

    /// Every session's events on one connection. What came before is not
    /// replayed, except the reply being written right now.
    fn stream(&self, mut stream: TcpStream, token: &str) -> std::io::Result<()> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel::<Arc<str>>(512);
        {
            let mut s = lock(&self.state);
            s.streams.push((id, tx));
            let writing: Vec<Key> = s.live.iter().filter(|(_, l)| l.status == "running" && !l.parts.is_empty()).map(|(k, _)| k.clone()).collect();
            for k in writing {
                s.dirty.entry(k).or_default().live = true;
            }
        }
        self.beat.notify_one();
        let r = (|| {
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n: hello\n\n")?;
            loop {
                let next = rx.recv_timeout(KEEPALIVE);
                // Unpaired meanwhile.
                if self.pairing.verify_token(token).is_none() {
                    return Ok(());
                }
                match next {
                    Ok(chunk) => stream.write_all(chunk.as_bytes())?,
                    Err(mpsc::RecvTimeoutError::Timeout) => stream.write_all(b": keepalive\n\n")?,
                    // Turned off, or this phone fell too far behind.
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
        })();
        lock(&self.state).streams.retain(|(i, _)| *i != id);
        r
    }

    // MARK: events out

    fn touch(&self, key: Key, f: impl FnOnce(&mut Live, &mut Dirty)) {
        let mut guard = lock(&self.state);
        let s = &mut *guard;
        let quiet = s.streams.is_empty();
        let mut d = s.dirty.get(&key).copied().unwrap_or_default();
        f(s.live.entry(key.clone()).or_default(), &mut d);
        // Nobody is listening: remember the state, send nothing.
        if !quiet {
            s.dirty.insert(key, d);
            drop(guard);
            self.beat.notify_one();
        }
    }

    fn deliver(&self) {
        loop {
            let mut s = lock(&self.state);
            while s.dirty.is_empty() {
                s = self.beat.wait(s).unwrap_or_else(|p| p.into_inner());
            }
            drop(s);
            std::thread::sleep(BEAT);
            let dirty = std::mem::take(&mut lock(&self.state).dirty);
            for (key, d) in dirty {
                // One broken ledger must not end the stream for the others.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tell(&key, d)));
            }
        }
    }

    fn tell(&self, key: &Key, d: Dirty) {
        let Some(project) = self.project(&key.0) else { return };
        // Not a row of its own (a lead's child, a compare lane): not shown.
        let rows = rows(&project);
        let Some(row) = rows.iter().find(|r| r.id == key.1) else { return };
        let id = public_id(key);
        if d.messages {
            let sent = lock(&self.state).live.get(key).map_or(0, |l| l.sent);
            let page = messages(&project.db, key.1, i64::MAX, 40).unwrap_or_default();
            let mut top = sent;
            for m in page.0.iter().filter(|m| m["seq"].as_i64() > Some(sent)) {
                top = top.max(m["seq"].as_i64().unwrap_or(0));
                self.send("message", &json!({"session": id, "message": m}));
            }
            if let Some(l) = lock(&self.state).live.get_mut(key) {
                l.sent = l.sent.max(top);
            }
            if let Some(note) = self.error_note(key, &page.0) {
                self.send("message", &json!({"session": id, "message": note}));
            }
        }
        if d.live {
            let now = lock(&self.state).live.get(key).filter(|l| l.status == "running").map(|l| (l.agent.clone(), said(&l.parts)));
            if let Some((agent, text)) = now.filter(|(_, t)| !t.is_empty()) {
                self.send("live", &json!({"session": id, "agent": agent, "text": mask(&text)}));
            }
        }
        if d.ask {
            self.send("ask", &json!({"session": id, "ask": self.waiting(key)}));
        }
        if d.session {
            self.send("session", &self.session_json(&project, key, row));
        }
    }

    fn send(&self, event: &str, data: &Value) {
        let chunk: Arc<str> = format!("event: {event}\ndata: {data}\n\n").into();
        // A phone that cannot keep up is cut off; it comes back and rereads.
        lock(&self.state).streams.retain(|(_, tx)| tx.try_send(chunk.clone()).is_ok());
    }

    // MARK: answers

    fn project(&self, store: &str) -> Option<Project> {
        let all = lock(&self.state).projects.clone();
        all.into_iter().find(|p| canonical(&p.db) == store)
    }

    fn find(&self, id: &str) -> Result<(Project, Key), Fail> {
        let gone = || (404, "ไม่พบ session นี้บน Mac แล้ว".to_string());
        let (t, sess) = id.rsplit_once('-').ok_or_else(gone)?;
        let sess: i64 = sess.parse().map_err(|_| gone())?;
        let all = lock(&self.state).projects.clone();
        let (p, store) =
            all.into_iter().map(|p| (canonical(&p.db), p)).map(|(s, p)| (p, s)).find(|(_, s)| tag(s) == t).ok_or_else(gone)?;
        Ok((p, (store, sess)))
    }

    fn reply(&self, req: &HttpRequest) -> Result<Value, Fail> {
        let path: Vec<String> = req.path.trim_matches('/').split('/').map(decode).collect();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let query = |k: &str| req.query_params.get(k).map(|v| decode(v));
        match (req.method.as_str(), path.as_slice()) {
            ("GET", ["api", "mobile", "v1", "sessions"]) => Ok(self.sessions()),
            ("GET", ["api", "mobile", "v1", "sessions", id]) => {
                let (p, key) = self.find(id)?;
                let before = query("before").and_then(|v| v.parse().ok()).unwrap_or(i64::MAX);
                let limit = query("limit").and_then(|v| v.parse().ok()).unwrap_or(60usize).clamp(1, 200);
                let rows = rows(&p);
                let row = rows.iter().find(|r| r.id == key.1).ok_or((404, "ไม่พบ session นี้บน Mac แล้ว".to_string()))?;
                let (mut list, more) = messages(&p.db, key.1, before, limit).map_err(broken)?;
                if before == i64::MAX {
                    list.extend(self.error_note(&key, &list));
                }
                Ok(json!({"session": self.session_json(&p, &key, row), "messages": list, "more": more, "ask": self.waiting(&key)}))
            }
            ("POST", ["api", "mobile", "v1", "sessions", id, "messages"]) => {
                let (p, key) = self.find(id)?;
                self.message(&p, &key, &body)
            }
            ("POST", ["api", "mobile", "v1", "sessions", id, "stop"]) => {
                let (p, key) = self.find(id)?;
                let r = self.shell(&p, &key, json!({"op": "stop"}))?;
                Ok(json!({"ok": true, "text": r["text"].as_str().unwrap_or_default()}))
            }
            ("POST", ["api", "mobile", "v1", "asks", id]) => self.answer(id, body["answer"].as_str().unwrap_or_default()),
            ("GET", ["api", "mobile", "v1", "sessions", id, "changes"]) => {
                let (p, key) = self.find(id)?;
                let files: Vec<Value> = changes(&p.db, key.1).map_err(broken)?.into_iter().map(|c| c.0).collect();
                Ok(json!({"files": files}))
            }
            ("GET", ["api", "mobile", "v1", "sessions", id, "changes", "file"]) => {
                let (p, key) = self.find(id)?;
                let path = query("path").unwrap_or_default();
                let all = changes(&p.db, key.1).map_err(broken)?;
                let (_, diff) = all.into_iter().find(|(f, _)| f["path"] == path.as_str()).ok_or((404, "ไฟล์นี้ไม่มีการแก้แล้ว".to_string()))?;
                Ok(json!({"path": path, "diff": mask(&diff)}))
            }
            _ => Err((404, "ไม่มีคำสั่งนี้ในรุ่นของ Chorus บน Mac".into())),
        }
    }

    fn shell(&self, p: &Project, key: &Key, mut cmd: Value) -> Result<Value, Fail> {
        cmd["folder"] = p.folder.clone().into();
        cmd["db"] = p.db.clone().into();
        cmd["session"] = key.1.into();
        let r = (self.shell)(&cmd);
        match r["error"].as_str() {
            Some(e) => Err((500, e.to_string())),
            None => Ok(r),
        }
    }

    fn message(&self, p: &Project, key: &Key, body: &Value) -> Result<Value, Fail> {
        let text = body["text"].as_str().unwrap_or_default().trim();
        let id = body["client_id"].as_str().unwrap_or_default();
        if text.is_empty() || id.is_empty() || id.len() > 100 {
            return Err((400, "ไม่มีข้อความให้ส่ง".into()));
        }
        if text.chars().count() > MAX_TEXT {
            return Err((413, "ข้อความยาวเกินไป".into()));
        }
        if !rows(p).iter().any(|r| r.id == key.1) {
            return Err((404, "ไม่พบ session นี้บน Mac แล้ว".into()));
        }
        {
            let mut s = lock(&self.state);
            if s.seen.iter().any(|x| x == id) {
                return Ok(json!({"accepted": true, "queued": false}));
            }
            s.seen.push_back(id.to_string());
            if s.seen.len() > 1000 {
                s.seen.pop_front();
            }
        }
        match self.shell(p, key, json!({"op": "send", "text": text})) {
            Ok(r) => Ok(json!({"accepted": true, "queued": r["queued"] == true})),
            Err(e) => {
                // Not sent, so the same one may be tried again.
                lock(&self.state).seen.retain(|x| x != id);
                Err(e)
            }
        }
    }

    fn answer(&self, id: &str, answer: &str) -> Result<Value, Fail> {
        let gone = || (409, "ตอบไปแล้ว".to_string());
        let (key, ask) = lock(&self.state).asks.iter().find(|w| w.id == id).map(|w| (w.key.clone(), w.ask.clone())).ok_or_else(gone)?;
        let answer = answer.trim();
        let fits = match ask.kind {
            "permission" => matches!(answer, "once" | "session" | "deny"),
            "question" => !answer.is_empty() && (ask.allow_other || ask.options.iter().any(|o| o == answer)),
            _ => return Err((400, "เรื่องนี้ตอบได้ที่ Mac เท่านั้น".into())),
        };
        if !fits {
            return Err((400, "คำตอบนี้ใช้ไม่ได้".into()));
        }
        let p = self.project(&key.0).ok_or((404, "ไม่พบ session นี้บน Mac แล้ว".to_string()))?;
        let r = self.shell(&p, &key, json!({"op": "answer", "ask": id, "kind": ask.kind, "answer": answer}))?;
        if r["gone"] == true {
            return Err(gone());
        }
        Ok(json!({"ok": true}))
    }

    fn sessions(&self) -> Value {
        let projects = lock(&self.state).projects.clone();
        let mut out: Vec<Value> = Vec::new();
        for p in &projects {
            let store = canonical(&p.db);
            for r in rows(p) {
                let key = (store.clone(), r.id);
                // Opened and never used.
                if r.events == 0 && !lock(&self.state).live.get(&key).is_some_and(|l| busy(&l.status)) {
                    continue;
                }
                out.push(json!({"r": r.updated_at, "s": self.session_json(p, &key, &r)}));
            }
        }
        out.sort_by_key(|v| std::cmp::Reverse(v["r"].as_i64()));
        out.truncate(MAX_SESSIONS);
        json!({"machine": machine_name(), "sessions": out.into_iter().map(|mut v| v["s"].take()).collect::<Vec<_>>()})
    }

    fn session_json(&self, p: &Project, key: &Key, r: &Row) -> Value {
        let last = last_said(&p.db, key.1);
        let s = lock(&self.state);
        let live = s.live.get(key);
        let ask = s.asks.iter().find(|w| &w.key == key);
        let status = match live.map(|l| l.status.as_str()) {
            _ if ask.is_some() => "waiting",
            Some(st) if busy(st) => "running",
            _ => "idle",
        };
        let agent = live.map(|l| l.agent.clone()).filter(|a| !a.is_empty() && status != "idle").or(last.agent).unwrap_or_else(|| r.agent.clone());
        let preview = ask
            .map(|w| w.ask.title.clone())
            .or_else(|| live.and_then(|l| l.error.clone()))
            .unwrap_or(last.text);
        json!({
            "id": public_id(key), "project": p.name, "title": mask(&r.title), "agent": agent, "model": last.model,
            "status": status, "updated_at": r.updated_at, "preview": mask(&one_line(&preview, 120)),
        })
    }

    fn waiting(&self, key: &Key) -> Value {
        let s = lock(&self.state);
        let Some(w) = s.asks.iter().find(|w| &w.key == key) else { return Value::Null };
        let a = &w.ask;
        json!({
            "id": w.id, "kind": a.kind, "agent": a.agent.split('@').next(), "title": mask(&a.title), "detail": mask(&a.detail),
            "options": a.options, "allow_other": a.allow_other,
        })
    }

    /// The failure as a row of the thread. Its number is the one the next real
    /// row is likely to take, which then replaces it.
    fn error_note(&self, key: &Key, page: &[Value]) -> Option<Value> {
        let why = lock(&self.state).live.get(key)?.error.clone()?;
        let last = page.last()?;
        Some(json!({"seq": last["seq"].as_i64()? + 1, "kind": "note", "text": mask(&why), "at": last["at"]}))
    }
}

type Fail = (u16, String);

fn broken(e: anyhow::Error) -> Fail {
    (500, format!("Mac อ่าน session นี้ไม่ได้: {e:#}"))
}

fn fail(w: &mut impl Write, code: u16, why: &str) -> std::io::Result<()> {
    write_json(w, code, &json!({ "error": why }))
}

fn busy(status: &str) -> bool {
    matches!(status, "running" | "queued")
}

/// `%E0%B8%81` to `ก`. `+` stays: these are paths, not form fields.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn machine_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Mac".into())
    })
    .clone()
}

// MARK: reading ledgers

struct Row {
    id: i64,
    title: String,
    agent: String,
    updated_at: i64,
    events: i64,
}

/// The sessions the Mac's own list shows: a lead's children and compare lanes
/// belong to their parent.
fn rows(p: &Project) -> Vec<Row> {
    let db = Path::new(&p.db);
    // Opening would create it.
    if !db.exists() {
        return Vec::new();
    }
    let Ok(all) = chorus_cli::session::list_sessions(db) else { return Vec::new() };
    let ids: HashSet<i64> = all.iter().map(|s| s.id).collect();
    let children: HashSet<i64> = Store::open_read_only(db)
        .ok()
        .and_then(|st| {
            let mut q = st.conn().prepare("SELECT child_sess FROM subagent WHERE child_sess IS NOT NULL").ok()?;
            let r = q.query_map([], |r| r.get(0)).ok()?;
            Some(r.flatten().collect())
        })
        .unwrap_or_default();
    all.into_iter()
        .filter(|s| !children.contains(&s.id) && !s.forked_from.is_some_and(|f| ids.contains(&f)))
        .map(|s| Row { id: s.id, title: title(&s), agent: s.agents.iter().find(|a| *a != "chorus").cloned().unwrap_or_default(), updated_at: s.started_ms + s.last_ms, events: s.events })
        .collect()
}

fn title(s: &chorus_cli::session::SessionSummary) -> String {
    let own = s.title.trim();
    if !own.is_empty() && own != "session" {
        return own.to_string();
    }
    let line = s.goal.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let line = line.strip_prefix("/plan ").unwrap_or(line).trim_matches(|c| "#*>- ".contains(c));
    if line.is_empty() { format!("session #{}", s.id) } else { one_line(line, 60) }
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    flat.chars().take(max).collect::<String>() + "…"
}

#[derive(Default)]
struct Last {
    text: String,
    agent: Option<String>,
    model: String,
}

fn last_said(db: &str, sess: i64) -> Last {
    let Ok(st) = Store::open_read_only(Path::new(db)) else { return Last::default() };
    let c = st.conn();
    let mut out = Last::default();
    for e in ledger::tail(c, sess, 60).unwrap_or_default().iter().rev().filter(|e| e.kind == EventKind::Msg) {
        let who = actor::name(c, e.actor).unwrap_or_default();
        if out.text.is_empty() {
            out.text = ledger::body(c, e).unwrap_or_default();
        }
        if !matches!(who.as_str(), "user" | "chorus") {
            out.agent = who.split('@').next().map(str::to_string);
            out.model = e.model_id.clone().unwrap_or_default();
            break;
        }
    }
    out
}

/// Up to `limit` messages before ledger row `before`, oldest first, and
/// whether there are older ones.
fn messages(db: &str, sess: i64, before: i64, limit: usize) -> anyhow::Result<(Vec<Value>, bool)> {
    let st = Store::open_read_only(Path::new(db))?;
    let c = st.conn();
    let started = |id: i64| c.query_row("SELECT started_ms FROM session WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let mut starts: HashMap<i64, i64> = HashMap::new();
    let mut out: Vec<Value> = Vec::new();
    // Newest first, so a result is met before the call it belongs to.
    let mut results: Vec<(String, bool)> = Vec::new();
    for e in ledger::history(c, sess, 20_000)?.iter().rev() {
        if e.kind == EventKind::Msg {
            results.clear();
        }
        let wanted = e.seq < before;
        if !wanted && !matches!(e.kind, EventKind::ToolResult | EventKind::ToolCall) {
            continue;
        }
        if out.len() > limit {
            break;
        }
        let at = *starts.entry(e.sess).or_insert_with(|| started(e.sess)) + e.t;
        let body = ledger::body(c, e)?;
        let row = match e.kind {
            EventKind::Msg => {
                let who = actor::name(c, e.actor).unwrap_or_default();
                match who.as_str() {
                    "user" => json!({"kind": "user", "text": body}),
                    // Chorus itself: a stopped turn, a check that failed.
                    "chorus" => json!({"kind": "note", "text": body}),
                    _ => json!({"kind": "agent", "agent": who.split('@').next(), "text": body}),
                }
            }
            EventKind::ToolResult => {
                let mut lines = body.lines();
                if let Some((title, status)) = lines.next().unwrap_or_default().rsplit_once(" → ") {
                    let exit_ok = !lines.next().is_some_and(|l| l.starts_with("[exit ") && l != "[exit 0]");
                    results.push((title.to_string(), journal::status_ok(status.trim()) && exit_ok));
                }
                continue;
            }
            EventKind::ToolCall => {
                let name = body.split_once(": ").map_or(body.as_str(), |(_, t)| t);
                let i = results.iter().position(|(t, _)| t == name);
                let ok = i.map(|i| results.remove(i).1);
                if !wanted {
                    continue;
                }
                let Some(text) = tool_text(&body) else { continue };
                json!({"kind": "tool", "text": text, "status": if ok == Some(false) { "failed" } else { "completed" }})
            }
            EventKind::Decision => match decision(&body) {
                Some(t) => json!({"kind": "note", "text": t}),
                None => continue,
            },
            EventKind::Handoff => match handoff(&body) {
                Some(t) => json!({"kind": "note", "text": t}),
                None => continue,
            },
            EventKind::Diff | EventKind::Summary => continue,
        };
        let mut row = row;
        row["seq"] = e.seq.into();
        row["at"] = at.into();
        out.push(row);
    }
    let more = out.len() > limit;
    out.truncate(limit);
    out.reverse();
    Ok((out, more))
}

fn decision(body: &str) -> Option<String> {
    let Some(asked) = body.strip_prefix(journal::ASKED) else {
        return (!journal::is_marker(body)).then(|| body.to_string());
    };
    let v: Value = serde_json::from_str(asked).ok()?;
    let title = one_line(v["title"].as_str()?, 200);
    let answer = v["answer"].as_str().unwrap_or_default();
    let said = match (v["kind"].as_str()?, answer) {
        ("permission" | "computer", "deny") => "ไม่อนุญาต".into(),
        ("permission" | "computer", "session") => "อนุญาตตลอด session".into(),
        ("permission" | "computer", _) => "อนุญาต".into(),
        ("secret", "") => "ไม่ได้ใส่ค่า".into(),
        ("secret", _) => "ใส่ค่าแล้ว".into(),
        (_, "") => "ปิดโดยไม่ตอบ".into(),
        (_, a) => one_line(a, 200),
    };
    Some(format!("{title}\nตอบ: {said}"))
}

fn handoff(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if let Some(from) = v["source"].as_str().and_then(|s| s.split(':').next()).and_then(chorus_core::external_sessions::Provider::parse) {
        return Some(format!("นำเข้าจาก {}", from.label()));
    }
    let h = &v["handoff"];
    let why = match h["reason"].as_str()? {
        "rate_limit" => "ส่งถี่เกินไป",
        "quota_exhausted" => "โควตาหมด",
        "context_exhausted" => "บริบทเต็ม",
        "failover" => "ตัวก่อนหน้าทำต่อไม่ได้",
        _ => "คุณเลือกส่งต่อ",
    };
    Some(format!("{} → {} ({why})", h["from"].as_str()?, h["to"].as_str()?))
}

/// A stored tool call (`kind: title`) in a few words.
fn tool_text(body: &str) -> Option<String> {
    if body.starts_with('{') {
        let v: Value = serde_json::from_str(body).ok()?;
        return match v["event"].as_str()? {
            "subagent_spawned" => {
                let what = [&v["name"], &v["task"]].into_iter().filter_map(Value::as_str).find(|s| !s.is_empty()).unwrap_or("agent");
                Some(format!("เรียก agent ย่อย {}", one_line(what, 120)))
            }
            "orchestra_plan" => Some("วางแผนแจกงาน".into()),
            _ => None,
        };
    }
    let (kind, title) = match body.split_once(':') {
        Some((k, t)) if k.is_empty() || matches!(k, "read" | "edit" | "delete" | "move" | "search" | "execute" | "think" | "fetch" | "switch_mode" | "other") => (k, t.trim()),
        _ => ("", body.trim()),
    };
    let ours = title.strip_prefix("mcp__chorus__").or(title.strip_prefix("Tool: chorus/")).or(title.strip_prefix("chorus: "));
    if let Some(t) = ours {
        let (name, rest) = t.split_once(' ').unwrap_or((t, ""));
        let label = match name {
            "browser" => "ใช้เบราว์เซอร์",
            "app" => "ใช้แอปในเครื่อง",
            "computer" => "ใช้เมาส์และคีย์บอร์ด",
            "chorus_ask_user" => "ถามคุณ",
            "chorus_request_secret" => "ขอรหัสหรือ key",
            "chorus_offer_variants" => "ให้คุณเลือกแบบ",
            "chorus_search_history" => "ค้นบทสนทนาเก่า",
            "chorus_spawn_agent" => "เรียก agent ย่อย",
            "memory_propose" => "เสนอให้จำ",
            _ => "ใช้เครื่องมือของ Chorus",
        };
        return Some(one_line(&format!("{label} {rest}"), 160));
    }
    // "Read src/a.rs": the verb is said in Thai.
    let object = |verbs: &[&str]| {
        let (first, rest) = title.split_once(' ').unwrap_or((title, ""));
        if !rest.is_empty() && verbs.contains(&first.to_lowercase().as_str()) { rest } else { title }
    };
    let text = match kind {
        // Codex says no more than this until the edit is done.
        "edit" if title == "Editing files" => "แก้ไฟล์".into(),
        "read" => format!("อ่าน {}", object(&["read", "view"])),
        "edit" | "delete" | "move" => format!("แก้ {}", object(&["edit", "write"])),
        "search" => format!("ค้น {title}"),
        "execute" => format!("รัน {title}"),
        "fetch" => format!("เปิดเว็บ {title}"),
        _ => format!("ใช้ {title}"),
    };
    Some(one_line(&text, 160))
}

/// The reply being written, with each tool where it was used.
fn said(parts: &[Part]) -> String {
    let mut out = String::new();
    let mut after_tool = false;
    for p in parts {
        match p {
            Part::Text(t) => {
                if after_tool {
                    out.push_str("\n\n");
                }
                out.push_str(t);
                after_tool = false;
            }
            Part::Tool(t) => {
                let Some(t) = tool_text(t) else { continue };
                if !out.is_empty() {
                    out.push_str(if after_tool { "\n" } else { "\n\n" });
                }
                out.push_str("- ");
                out.push_str(&t);
                after_tool = true;
            }
        }
    }
    out
}

/// Each changed file of the session with its own part of the diff.
fn changes(db: &str, sess: i64) -> anyhow::Result<Vec<(Value, String)>> {
    let patch = chorus_cli::session::SessionReader::open(Path::new(db), sess)?.working_diff();
    Ok(split_patch(&patch))
}

fn split_patch(patch: &str) -> Vec<(Value, String)> {
    let mut out = Vec::new();
    let starts: Vec<usize> = std::iter::once(0)
        .filter(|_| patch.starts_with("diff --git "))
        .chain(patch.match_indices("\ndiff --git ").map(|(i, _)| i + 1))
        .collect();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(patch.len());
        let part = &patch[start..end];
        let (head, hunks) = part.find("\n@@").map_or((part, ""), |i| (&part[..i], &part[i + 1..]));
        let name = |mark: &str, side: &str| {
            head.lines().find_map(|l| l.strip_prefix(mark)).map(|p| p.trim().trim_matches('"')).and_then(|p| p.strip_prefix(side))
        };
        let path = name("+++ ", "b/")
            .or_else(|| name("--- ", "a/"))
            // Binary, or only its mode changed.
            .or_else(|| head.lines().next().and_then(|l| l.rsplit_once(" b/")).map(|(_, p)| p.trim_end_matches('"')));
        let Some(path) = path.map(unquote) else { continue };
        let count = |c: char| hunks.lines().filter(|l| l.starts_with(c)).count();
        let status = if head.contains("\nnew file mode") {
            "added"
        } else if head.contains("\ndeleted file mode") {
            "deleted"
        } else if head.contains("\nrename from ") {
            "renamed"
        } else {
            "modified"
        };
        out.push((json!({"path": path, "added": count('+'), "removed": count('-'), "status": status}), part.to_string()));
    }
    out
}

/// git writes a name outside ASCII as `"b/\340\270\201.md"`.
fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = (b[i] == b'\\').then(|| s.get(i + 1..i + 4)).flatten().and_then(|o| u8::from_str_radix(o, 8).ok());
        out.push(octal.unwrap_or(b[i]));
        i += if octal.is_some() { 4 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_splits_by_file() {
        let p = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,2 @@\n-x\n+y\n+++ z\ndiff --git a/ไทย.md b/ไทย.md\nnew file mode 100644\n--- /dev/null\n+++ b/ไทย.md\n@@ -0,0 +1 @@\n+hi\ndiff --git a/i.png b/i.png\ndeleted file mode 100644\nBinary files a/i.png and /dev/null differ\n";
        let got: Vec<Value> = split_patch(p).into_iter().map(|c| c.0).collect();
        assert_eq!(got[0], json!({"path": "a.txt", "added": 2, "removed": 1, "status": "modified"}));
        assert_eq!(got[1], json!({"path": "ไทย.md", "added": 1, "removed": 0, "status": "added"}));
        assert_eq!(got[2], json!({"path": "i.png", "added": 0, "removed": 0, "status": "deleted"}));
        assert_eq!(unquote(r"\340\270\201.md"), "ก.md");
        assert!(split_patch("").is_empty());
    }

    #[test]
    fn tools_are_named_for_a_person() {
        for (body, want) in [
            ("read: Read src/a.rs", "อ่าน src/a.rs"),
            ("execute: npm test", "รัน npm test"),
            ("other: mcp__chorus__browser (open http://a)", "ใช้เบราว์เซอร์ (open http://a)"),
            ("other: chorus: chorus_ask_user", "ถามคุณ"),
            ("other: mcp__github__list", "ใช้ mcp__github__list"),
        ] {
            assert_eq!(tool_text(body).as_deref(), Some(want));
        }
    }

    #[test]
    fn percent_encoding_survives_thai_and_bad_input() {
        assert_eq!(decode("src%2F%E0%B8%81.ts"), "src/ก.ts");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%ก"), "%ก");
    }
}
