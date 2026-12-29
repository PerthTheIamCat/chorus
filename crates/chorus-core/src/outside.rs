//! The `app` tool for agents that run outside Chorus (Claude Code in a
//! terminal, Codex, Cursor): one MCP server on a fixed loopback port, open
//! while Chorus is open, because Chorus holds the macOS permissions and is
//! where the person answers.
//!
//! An agent must be paired first: the person names it in Settings and gets a
//! token to put in that agent's MCP config. Only the token's hash is stored.
//! There are no turns out here, so what the person allows belongs to one MCP
//! session and ends when that session is idle for [`IDLE`], or on Stop.
//! Only `app` is offered; the person's real mouse stays inside Chorus.

use crate::app_control::{self, Apps};
use crate::{computer, mcp, ChorusError, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Fixed, because it is written into other programs' config files.
pub const PORT: u16 = 47831;
/// How long an allowed app stays allowed without being used.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// After Stop every call is refused this long, so an agent that retries does
/// not bring the question straight back.
const STOPPED: Duration = Duration::from_secs(60);

pub fn port() -> u16 {
    std::env::var("CHORUS_OUTSIDE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT)
}

/// `~/.chorus/outside-agents.json`, or under `CHORUS_STATE_DIR`.
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("CHORUS_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".chorus")))
        .map(|d| d.join("outside-agents.json"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Paired {
    pub id: String,
    pub name: String,
    token_hash: String,
    pub created_ms: i64,
}

fn hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

fn load(path: &Path) -> Result<Vec<Paired>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| ChorusError::Invalid(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn save(path: &Path, list: &[Paired]) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&tmp)?
        .write_all(&serde_json::to_vec_pretty(list).map_err(|e| ChorusError::Invalid(e.to_string()))?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// What to paste into each agent, with the token in place.
pub fn setup(port: u16, token: &str) -> Vec<(&'static str, String)> {
    let url = format!("http://127.0.0.1:{port}/mcp");
    let auth = format!("Bearer {token}");
    vec![
        (
            "Claude Code",
            format!("claude mcp add --transport http --scope user chorus-apps {url} --header \"Authorization: {auth}\""),
        ),
        (
            // Chorus asks the person itself; `codex exec` cannot ask at all.
            "Codex",
            format!("[mcp_servers.chorus-apps]\nurl = \"{url}\"\nhttp_headers = {{ Authorization = \"{auth}\" }}\ntool_timeout_sec = 180\ndefault_tools_approval_mode = \"approve\"\n"),
        ),
        (
            "Cursor / JSON",
            serde_json::to_string_pretty(&json!({ "mcpServers": { "chorus-apps": {
                "type": "http", "url": url, "headers": { "Authorization": auth } } } }))
            .unwrap_or_default(),
        ),
    ]
}

/// Asks the person: agent name, what it wants. Blocks; `true` = allow.
pub type Ask = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

struct Live {
    sess: i64,
    last: Instant,
    /// Dropping it takes back what was allowed and removes the overlay.
    _turn: computer::TurnGuard,
}

#[derive(Default)]
struct State {
    paired: Vec<Paired>,
    /// By paired agent and MCP session: two windows of one agent neither
    /// share a permission nor each other's element numbers.
    live: HashMap<(String, String), Live>,
    next: i64,
    stopped: Option<Instant>,
}

struct Inner {
    /// Holds no data: the permission gate is keyed by connection.
    conn: Mutex<Connection>,
    state: Mutex<State>,
    ask: Ask,
    apps: &'static (dyn Apps + Sync),
    path: PathBuf,
    port: u16,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Outside {
    inner: Arc<Inner>,
    stop: Arc<AtomicBool>,
    listening: Mutex<bool>,
}

impl Outside {
    /// Listens only once an agent is paired: nobody paired, no open port.
    pub fn start(path: PathBuf, port: u16, ask: Ask) -> Result<Self> {
        Self::with_apps(path, port, ask, app_control::system())
    }

    fn with_apps(path: PathBuf, port: u16, ask: Ask, apps: &'static (dyn Apps + Sync)) -> Result<Self> {
        let paired = load(&path)?;
        Ok(Self {
            inner: Arc::new(Inner {
                conn: Mutex::new(Connection::open_in_memory()?),
                state: Mutex::new(State { paired, ..State::default() }),
                ask,
                apps,
                path,
                port,
            }),
            stop: Arc::new(AtomicBool::new(false)),
            listening: Mutex::new(false),
        })
    }

    pub fn list(&self) -> Vec<Paired> {
        lock(&self.inner.state).paired.clone()
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// Open the port if an agent is paired and it is not open yet.
    pub fn listen(&self) -> Result<()> {
        let mut on = lock(&self.listening);
        if *on || lock(&self.inner.state).paired.is_empty() {
            return Ok(());
        }
        let listener = TcpListener::bind(("127.0.0.1", self.inner.port))
            .map_err(|e| ChorusError::Invalid(format!("port {} is not available: {e}", self.inner.port)))?;
        let (inner, stop) = (self.inner.clone(), self.stop.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (inner, stop) = (inner.clone(), stop.clone());
                std::thread::spawn(move || {
                    let _ = mcp::serve_conn(stream, &stop, &*inner);
                });
            }
        });
        let (inner, stop) = (self.inner.clone(), self.stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(5));
                inner.expire(IDLE);
            }
        });
        *on = true;
        Ok(())
    }

    /// Pair a new agent. The token is returned here and never again. Call
    /// [`Self::listen`] afterwards: the first pairing is what opens the port.
    pub fn pair(&self, name: &str) -> Result<(Paired, String)> {
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name: String = name.trim().chars().take(40).collect();
        if name.is_empty() {
            return Err(ChorusError::Invalid("name is required".into()));
        }
        let token = mcp::random_secret()?;
        let p = Paired {
            id: mcp::random_secret()?[..12].to_string(),
            name,
            token_hash: hash(&token),
            created_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        };
        {
            let mut s = lock(&self.inner.state);
            let mut next = s.paired.clone();
            next.push(p.clone());
            save(&self.inner.path, &next)?;
            s.paired = next;
        }
        Ok((p, token))
    }

    /// Unpair: its token stops working now, and so does anything it holds.
    pub fn remove(&self, id: &str) -> Result<()> {
        let mut s = lock(&self.inner.state);
        let mut next = s.paired.clone();
        next.retain(|p| p.id != id);
        save(&self.inner.path, &next)?;
        s.paired = next;
        let gone: Vec<Live> = {
            let keys: Vec<_> = s.live.keys().filter(|(a, _)| a == id).cloned().collect();
            keys.iter().filter_map(|k| s.live.remove(k)).collect()
        };
        drop(s);
        drop(gone);
        Ok(())
    }

    /// The person pressed Stop: take back every permission out here and
    /// refuse calls for a while.
    pub fn stop_all(&self) {
        let mut s = lock(&self.inner.state);
        s.stopped = Some(Instant::now());
        let gone = std::mem::take(&mut s.live);
        drop(s);
        drop(gone);
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if *lock(&self.listening) {
            // Wakes the blocking accept so the port is released.
            let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.inner.port));
            let _ = TcpStream::connect_timeout(&addr, Duration::from_secs(1));
        }
    }
}

impl Inner {
    fn expire(&self, idle: Duration) {
        let mut s = lock(&self.state);
        let old: Vec<_> = s.live.iter().filter(|(_, l)| l.last.elapsed() >= idle).map(|(k, _)| k.clone()).collect();
        let gone: Vec<Live> = old.iter().filter_map(|k| s.live.remove(k)).collect();
        drop(s);
        drop(gone);
    }

    fn call(&self, who: &Who, args: &Value) -> std::result::Result<Value, String> {
        let conn = lock(&self.conn);
        self.expire(IDLE);
        let key = (who.agent.id.clone(), who.session.clone());
        let sess = {
            let mut s = lock(&self.state);
            // It may have been unpaired while this call waited its turn.
            if !s.paired.iter().any(|p| p.id == who.agent.id) {
                return Err("this agent is no longer paired with Chorus".into());
            }
            if s.stopped.is_some_and(|t| t.elapsed() < STOPPED) {
                return Err("the person pressed Stop in Chorus. Do not continue or retry; tell them what is left.".into());
            }
            match s.live.get_mut(&key) {
                Some(l) => {
                    l.last = Instant::now();
                    l.sess
                }
                None => {
                    s.next += 1;
                    let sess = s.next;
                    computer::set_enabled(&conn, sess, true);
                    let turn = computer::turn(&conn, sess, computer::Access::Ask);
                    let (ask, name) = (self.ask.clone(), who.agent.name.clone());
                    computer::set_asker(&conn, sess, Some(Arc::new(move |what: &str| ask(&name, what))));
                    s.live.insert(key.clone(), Live { sess, last: Instant::now(), _turn: turn });
                    sess
                }
            }
        };
        let r = app_control::call_from(&conn, sess, &who.agent.name, args, self.apps, true);
        if let Some(l) = lock(&self.state).live.get_mut(&key) {
            l.last = Instant::now();
        }
        r
    }
}

pub(crate) struct Who {
    agent: Paired,
    session: String,
}

impl mcp::Endpoint for Inner {
    type Caller = Who;

    fn authenticate(&self, bearer: Option<&str>, session: Option<&str>) -> Option<Who> {
        let presented = hash(bearer?);
        let mut found = None;
        for p in &lock(&self.state).paired {
            if mcp::ct_eq(p.token_hash.as_bytes(), presented.as_bytes()) {
                found = Some(p.clone());
            }
        }
        // A session id from before Chorus restarted is as good as a new one:
        // it carries no permission.
        let session = match session {
            Some(s) if !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic()) => s.to_string(),
            _ => mcp::random_secret().ok()?[..32].to_string(),
        };
        found.map(|agent| Who { agent, session })
    }

    fn session<'a>(&self, who: &'a Who) -> &'a str {
        &who.session
    }

    fn serve(&self, req: &Value, who: &Who) -> Value {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let result = match req.get("method").and_then(Value::as_str).unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "serverInfo": { "name": "chorus-apps", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} },
                "instructions": "Use apps on this Mac in the background through Chorus. The person allows each app first, in Chorus."
            }),
            m if m.starts_with("notifications/") => return Value::Null,
            "ping" => json!({}),
            "tools/list" => json!({ "tools": [app_control::tool_schema_for(true)] }),
            "tools/call" => {
                let p = req.get("params").unwrap_or(&Value::Null);
                let r = if p.get("name").and_then(Value::as_str) == Some("app") {
                    self.call(who, p.get("arguments").unwrap_or(&Value::Null))
                } else {
                    Err("unknown tool".into())
                };
                r.unwrap_or_else(|e| json!({ "content": [{ "type": "text", "text": e }], "isError": true }))
            }
            _ => return json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "method not found" } }),
        };
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_control::tests::Fake;
    use crate::mcp::Endpoint;

    type Asked = Arc<Mutex<Vec<String>>>;

    fn outside(answer: bool) -> (tempfile::TempDir, Outside, Asked) {
        let dir = tempfile::tempdir().unwrap();
        let asked: Asked = Arc::default();
        let log = asked.clone();
        let ask: Ask = Arc::new(move |agent, what| {
            lock(&log).push(format!("{agent}: {what}"));
            answer
        });
        let apps: &'static (dyn Apps + Sync) = Box::leak(Box::new(Fake::default()));
        // Port 0: never listens on the real one.
        let o = Outside::with_apps(dir.path().join("agents.json"), 0, ask, apps).unwrap();
        (dir, o, asked)
    }

    fn look(o: &Outside, token: &str, session: &str) -> Value {
        let who = o.inner.authenticate(Some(token), Some(session)).unwrap();
        o.inner.serve(
            &json!({"id":1,"method":"tools/call","params":{"name":"app","arguments":{"action":"look","app":"Notes"}}}),
            &who,
        )["result"]
            .clone()
    }

    #[test]
    fn only_a_paired_token_gets_in_and_the_file_never_holds_it() {
        let (dir, o, _) = outside(true);
        assert!(o.inner.authenticate(Some("guess"), None).is_none());
        let (p, token) = o.pair("  Claude\nCode ").unwrap();
        assert_eq!(p.name, "ClaudeCode");
        let text = std::fs::read_to_string(dir.path().join("agents.json")).unwrap();
        assert!(!text.contains(&token));
        assert!(o.inner.authenticate(Some(&token), None).is_some());
        assert!(o.inner.authenticate(None, None).is_none());
        // Hash in hand is not the token.
        assert!(o.inner.authenticate(Some(&hash(&token)), None).is_none());
        // Survives a restart; ends with remove.
        assert_eq!(load(&dir.path().join("agents.json")).unwrap(), o.list());
        o.remove(&p.id).unwrap();
        assert!(o.inner.authenticate(Some(&token), None).is_none());
        assert!(o.pair(" \n").is_err());
    }

    #[test]
    fn an_app_is_allowed_per_session_until_idle_or_stopped() {
        let (_d, o, asked) = outside(true);
        let (_, token) = o.pair("Cursor").unwrap();
        let n = || lock(&asked).len();
        assert!(look(&o, &token, "a")["isError"].is_null());
        look(&o, &token, "a");
        assert_eq!(n(), 1, "allowed once");
        assert!(lock(&asked)[0].starts_with("Cursor: ") && !lock(&asked)[0].contains("เทิร์น"));
        look(&o, &token, "b");
        assert_eq!(n(), 2, "another window asks for itself");
        o.inner.expire(Duration::ZERO);
        look(&o, &token, "a");
        assert_eq!(n(), 3, "idle took it back");
        o.stop_all();
        assert_eq!(look(&o, &token, "a")["isError"], true);
        assert_eq!(n(), 3, "stopped: refused without asking");
    }

    #[test]
    fn a_refusal_is_an_error_the_agent_can_read() {
        let (_d, o, _) = outside(false);
        let (_, token) = o.pair("x").unwrap();
        let r = look(&o, &token, "a");
        assert!(r["content"][0]["text"].as_str().unwrap().contains("declined"));
    }

    #[test]
    fn only_the_app_tool_is_offered() {
        let (_d, o, _) = outside(true);
        let (_, token) = o.pair("x").unwrap();
        let who = o.inner.authenticate(Some(&token), None).unwrap();
        let list = o.inner.serve(&json!({"id":1,"method":"tools/list"}), &who);
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert!(!tools[0]["description"].as_str().unwrap().contains("`computer`"));
        let r = o.inner.serve(&json!({"id":2,"method":"tools/call","params":{"name":"computer","arguments":{}}}), &who);
        assert_eq!(r["result"]["isError"], true);
    }
}
