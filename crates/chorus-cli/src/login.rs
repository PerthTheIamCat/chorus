//! Logging in from the app: the provider's own CLI does it, Chorus runs it.
//!
//! The CLI starts a login, the browser opens on the provider's page, the
//! provider calls back to the CLI, and the CLI stores its own token where it
//! always does. Chorus sees the page's address and whether it worked, never
//! the token.
//!
//! Codex goes through `codex app-server` rather than `codex login`: the
//! latter deletes the login that is already there before the new one exists,
//! so closing the browser would log the user out (measured 29 Dec 2026,
//! codex-cli 0.180). `claude auth login` keeps the old one until it is done.

use crate::accounts;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Long enough to find a password and a second factor.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The CLI is starting; no page yet.
    Starting,
    /// The page is open and the provider is waiting for the user.
    Waiting,
    Done,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Status {
    pub phase: Phase,
    /// The provider's login page, to open again or in another browser.
    pub url: Option<String>,
    /// The page may show a code instead of returning by itself.
    pub wants_code: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Dialect {
    /// JSON lines with `codex app-server`.
    AppServer,
    /// A CLI that prints an address, opens it, and exits 0 when done.
    Text,
}

struct Flow {
    status: Mutex<Status>,
    /// How it ended, when something other than the CLI's exit code says so.
    verdict: Mutex<Option<Result<(), String>>>,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
}

static FLOWS: Mutex<BTreeMap<String, Arc<Flow>>> = Mutex::new(BTreeMap::new());

fn name_of(agent: &str, account: Option<&str>) -> String {
    account.map_or_else(|| agent.to_string(), |a| format!("{agent}@{a}"))
}

/// Begin logging `agent` (and its extra `account`) in, replacing an attempt
/// that is still open. Returns at once; follow it with [`status`].
pub fn start(agent: &str, account: Option<&str>) -> anyhow::Result<()> {
    if let Some(a) = account {
        anyhow::ensure!(accounts::valid_name(a), "invalid account name");
        accounts::add(agent, a)?;
    }
    let (argv, dialect): (&[&str], _) = match agent {
        "claude" => (&["claude", "auth", "login", "--claudeai"], Dialect::Text),
        "codex" => (&["codex", "app-server"], Dialect::AppServer),
        "antigravity" => (&["agy", "login"], Dialect::Text),
        _ => anyhow::bail!("Chorus ยัง login {agent} ให้ไม่ได้"),
    };
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    let name = name_of(agent, account);
    let verify = {
        let (agent, account) = (agent.to_string(), account.map(str::to_string));
        move || {
            crate::limits::clear_auth_failure(&name_of(&agent, account.as_deref()));
            crate::limits::is_ready(&agent, account.as_deref())
        }
    };
    run(&name, cmd, dialect, PATIENCE, verify)
}

fn run(
    name: &str,
    mut cmd: Command,
    dialect: Dialect,
    patience: Duration,
    verify: impl FnOnce() -> bool + Send + 'static,
) -> anyhow::Result<()> {
    cancel_named(name);
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.env("PATH", chorus_acp::env::agent_path(None))
        .envs(accounts::env_for(name))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if dialect == Dialect::Text { Stdio::piped() } else { Stdio::null() });
    for var in ["CLAUDECODE", "CLAUDE_CODE_SSE_PORT", "CLAUDE_CODE_ENTRYPOINT"] {
        cmd.env_remove(var);
    }
    if let Some(home) = std::env::var_os("HOME") {
        cmd.current_dir(home);
    }
    chorus_acp::own_group(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("เปิด `{program}` ไม่ได้: {e}"))?;
    let pid = child.id();
    // So that quitting the app takes it along.
    chorus_acp::registry::register(pid, format!("{program} login"), true);
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take();
    let flow = Arc::new(Flow {
        status: Mutex::new(Status { phase: Phase::Starting, url: None, wants_code: false, error: None }),
        verdict: Mutex::new(None),
        stdin: Mutex::new(child.stdin.take()),
        child: Mutex::new(child),
    });
    if let Ok(mut all) = FLOWS.lock() {
        all.insert(name.to_string(), flow.clone());
    }

    let said = Arc::new(Mutex::new(String::new()));
    let mut readers = Vec::new();
    match dialect {
        Dialect::AppServer => {
            for v in [
                json!({"id": 1, "method": "initialize", "params": {
                    "clientInfo": {"name": "chorus", "title": "Chorus", "version": env!("CARGO_PKG_VERSION")}}}),
                json!({"method": "initialized"}),
                json!({"id": 2, "method": "account/login/start", "params": {"type": "chatgpt"}}),
            ] {
                let _ = flow.send(&v.to_string());
            }
            let flow = flow.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if serde_json::from_str(&line).is_ok_and(|v| flow.heard(&v)) {
                        break;
                    }
                }
            }));
        }
        Dialect::Text => {
            let streams: [Option<Box<dyn Read + Send>>; 2] =
                [Some(Box::new(stdout)), stderr.map(|e| Box::new(e) as Box<dyn Read + Send>)];
            for mut stream in streams.into_iter().flatten() {
                let (flow, said) = (flow.clone(), said.clone());
                readers.push(std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    // By chunk, not by line: the prompt for a code has no newline.
                    while let Ok(n @ 1..) = stream.read(&mut buf) {
                        let Ok(mut said) = said.lock() else { return };
                        said.push_str(&String::from_utf8_lossy(&buf[..n]));
                        flow.waiting(address(&said), said.contains("Paste code"));
                    }
                }));
            }
        }
    }

    let name = name.to_string();
    std::thread::spawn(move || {
        let deadline = Instant::now() + patience;
        let ended = loop {
            if let Some(v) = flow.verdict.lock().ok().and_then(|v| v.clone()) {
                break v;
            }
            if let Ok(Some(exit)) = flow.child.lock().expect("login child").try_wait() {
                // Its last line may still be on the way.
                break if exit.success() && dialect == Dialect::Text { Ok(()) } else { Err(String::new()) };
            }
            if Instant::now() > deadline {
                break Err("หมดเวลารอ login ลองใหม่อีกครั้ง".into());
            }
            std::thread::sleep(Duration::from_millis(150));
        };
        flow.kill();
        chorus_acp::registry::unregister(pid);
        for r in readers {
            let _ = r.join();
        }
        let result = ended.and_then(|()| {
            // Whatever was started on the old login must not answer the next turn.
            crate::live::forget_agent(&name);
            chorus_acp::codex::warm::clear();
            if verify() {
                let (agent, account) = accounts::split(&name);
                // A new login may be a different account: forget the old address.
                let mut m = accounts::meta(agent, account);
                if m.email.take().is_some() {
                    let _ = accounts::set_meta_with_email(agent, account, m);
                }
                accounts::refresh_email(agent, account);
                Ok(())
            } else {
                Err(format!("`{program}` บอกว่าเสร็จแล้ว แต่ยังไม่พบ login ลองใหม่อีกครั้ง"))
            }
        });
        let Ok(mut s) = flow.status.lock() else { return };
        s.wants_code = false;
        s.url = None;
        match result {
            Ok(()) => {
                s.phase = Phase::Done;
                s.error = None;
            }
            Err(why) => {
                let said = said.lock().map(|s| last_words(&s)).unwrap_or_default();
                s.phase = Phase::Failed;
                s.error = Some([why, said, "login ไม่สำเร็จ".into()].into_iter().find(|t| !t.is_empty()).unwrap_or_default());
            }
        }
    });
    Ok(())
}

impl Flow {
    fn end(&self, how: Result<(), String>) {
        if let Ok(mut v) = self.verdict.lock() {
            v.get_or_insert(how);
        }
    }

    fn kill(&self) {
        let Ok(mut child) = self.child.lock() else { return };
        if matches!(child.try_wait(), Ok(None)) {
            chorus_acp::end_group(child.id());
            let _ = child.wait();
        }
    }

    fn send(&self, line: &str) -> std::io::Result<()> {
        let mut stdin = self.stdin.lock().map_err(|_| std::io::ErrorKind::Other)?;
        let w = stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
        writeln!(w, "{line}")?;
        w.flush()
    }

    fn waiting(&self, url: Option<&str>, wants_code: bool) {
        if let Ok(mut s) = self.status.lock() {
            if s.url.is_none() && url.is_some() {
                s.url = url.map(str::to_string);
                s.phase = Phase::Waiting;
            }
            s.wants_code |= wants_code;
        }
    }

    /// One message from `codex app-server`; true once the login has ended.
    fn heard(&self, v: &Value) -> bool {
        let text = |v: &Value| v.as_str().unwrap_or("login ไม่สำเร็จ").to_string();
        if let Some(e) = v.get("error").filter(|_| v.get("id").is_some()) {
            self.end(Err(text(&e["message"])));
            return true;
        }
        if v["id"] == 2 {
            match v["result"]["authUrl"].as_str().filter(|u| u.starts_with("https://")) {
                Some(url) => {
                    self.waiting(Some(url), false);
                    // The app-server leaves the opening to its client.
                    let _ = Command::new("open").arg(url).stdin(Stdio::null()).status();
                }
                None => {
                    self.end(Err("Codex ไม่ได้ส่งหน้า login มา ลองอัปเดต codex".into()));
                    return true;
                }
            }
        }
        if v["method"] == "account/login/completed" {
            let p = &v["params"];
            self.end(if p["success"] == true { Ok(()) } else { Err(text(&p["error"])) });
            return true;
        }
        false
    }
}

/// The address a CLI printed, once all of it has arrived.
fn address(said: &str) -> Option<&str> {
    let from = &said[said.find("https://")?..];
    Some(&from[..from.find(char::is_whitespace)?])
}

/// Its last line that is not the address or a prompt: why it gave up.
fn last_words(said: &str) -> String {
    // The answer to a prompt starts on the prompt's own line.
    let line = said.lines().rev().map(|l| l.rsplit_once("prompted > ").map_or(l, |(_, l)| l).trim()).find(|l| !l.is_empty() && !l.contains("://") && !l.ends_with('>'));
    line.unwrap_or_default().chars().take(300).collect()
}

fn flow(agent: &str, account: Option<&str>) -> Option<Arc<Flow>> {
    FLOWS.lock().ok()?.get(&name_of(agent, account)).cloned()
}

/// The latest attempt, or `None` when there was none or it was cancelled.
pub fn status(agent: &str, account: Option<&str>) -> Option<Status> {
    flow(agent, account)?.status.lock().ok().map(|s| s.clone())
}

/// Hand the CLI the code the provider's page showed. It is a credential for
/// the next minute: it goes to the CLI's stdin and nowhere else.
pub fn submit_code(agent: &str, account: Option<&str>, code: &str) -> anyhow::Result<()> {
    let code = code.trim();
    let flow = flow(agent, account).ok_or_else(|| anyhow::anyhow!("ไม่มี login ที่รออยู่"))?;
    let usable = !code.is_empty() && code.len() <= 4096 && !code.contains(|c: char| c.is_control() || c.is_whitespace());
    if let Ok(mut s) = flow.status.lock() {
        // The attempt goes on: a bad paste can be pasted again.
        s.error = (!usable).then(|| "รหัสไม่ถูกต้อง คัดลอกจากหน้า login อีกครั้ง".to_string());
    }
    if !usable {
        return Ok(());
    }
    flow.send(code).map_err(|_| anyhow::anyhow!("login นี้จบไปแล้ว เริ่มใหม่อีกครั้ง"))
}

/// Give up on an attempt. A login that already exists stays as it is.
pub fn cancel(agent: &str, account: Option<&str>) {
    cancel_named(&name_of(agent, account));
}

fn cancel_named(name: &str) {
    let Some(flow) = FLOWS.lock().ok().and_then(|mut all| all.remove(name)) else { return };
    flow.end(Err("ยกเลิกแล้ว".into()));
    flow.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(name: &str, until: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let s = status(name, None).expect("an attempt");
            if until(&s) {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "stuck at {s:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn sh(name: &str, script: &str, dialect: Dialect, ready: bool) {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        run(name, cmd, dialect, Duration::from_secs(15), move || ready).unwrap();
    }

    const ASKS: &str = r#"echo 'visit:'; echo 'https://example.test/login?a=1'
        printf 'Paste code here if prompted > '; read code
        [ "$code" = good ] && exit 0; echo "That code wasn't accepted" >&2; exit 1"#;

    #[test]
    fn a_text_login_shows_its_page_and_takes_a_code() {
        sh("t-code", ASKS, Dialect::Text, true);
        let s = wait("t-code", |s| s.wants_code);
        assert_eq!((s.phase, s.url.as_deref()), (Phase::Waiting, Some("https://example.test/login?a=1")));
        submit_code("t-code", None, "two words").unwrap();
        let s = status("t-code", None).unwrap();
        assert!(s.phase == Phase::Waiting && s.error.is_some());
        submit_code("t-code", None, " good ").unwrap();
        assert_eq!(wait("t-code", |s| s.phase != Phase::Waiting).phase, Phase::Done);
    }

    #[test]
    fn a_refused_code_says_why() {
        sh("t-bad", ASKS, Dialect::Text, true);
        wait("t-bad", |s| s.wants_code);
        submit_code("t-bad", None, "nope").unwrap();
        let s = wait("t-bad", |s| s.phase == Phase::Failed);
        assert_eq!(s.error.as_deref(), Some("That code wasn't accepted"));
        assert!(!s.wants_code && s.url.is_none());
    }

    #[test]
    fn success_without_a_login_on_disk_is_a_failure() {
        sh("t-empty", "exit 0", Dialect::Text, false);
        assert!(wait("t-empty", |s| s.phase == Phase::Failed).error.unwrap().contains("ยังไม่พบ login"));
    }

    #[test]
    fn the_app_server_reports_its_own_end() {
        let done = |ok: &str| {
            format!(r#"read a; echo '{{"id":1,"result":{{}}}}'; echo '{{"method":"account/login/completed","params":{{{ok}}}}}'; sleep 30"#)
        };
        sh("t-app", &done(r#""success":true,"error":null"#), Dialect::AppServer, true);
        assert_eq!(wait("t-app", |s| s.phase != Phase::Starting).phase, Phase::Done);
        sh("t-app-no", &done(r#""success":false,"error":"access denied""#), Dialect::AppServer, true);
        assert_eq!(wait("t-app-no", |s| s.phase == Phase::Failed).error.as_deref(), Some("access denied"));
    }

    #[test]
    fn cancelling_ends_the_process_and_forgets_the_attempt() {
        sh("t-stop", "echo https://example.test/x; sleep 60", Dialect::Text, true);
        wait("t-stop", |s| s.phase == Phase::Waiting);
        let flow = flow("t-stop", None).unwrap();
        cancel("t-stop", None);
        assert!(status("t-stop", None).is_none());
        assert!(flow.child.lock().unwrap().try_wait().unwrap().is_some());
    }

    #[test]
    fn half_an_address_is_not_an_address() {
        assert_eq!(address("go to https://a.test/x?y"), None);
        assert_eq!(address("go to https://a.test/x?y=1\n"), Some("https://a.test/x?y=1"));
    }
}
