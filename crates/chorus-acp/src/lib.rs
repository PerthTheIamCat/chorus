//! A deliberately dumb ACP client: enough JSON-RPC to hold a conversation with
//! an agent process, and no interpretation of what it says.
//!
//! This exists to answer three questions before we design the adapter layer on
//! top of assumptions:
//!
//!   1. Does `session/load` actually give us a session back, and what comes with it?
//!   2. How much of the permission flow do we control from the client side?
//!   3. Do diffs and terminals arrive as structured updates, or as prose?
//!
//! Transport is newline-delimited JSON over the agent's stdin/stdout — one JSON
//! object per line, no Content-Length headers.

pub mod agy;
pub mod bridges;
pub mod codex;
pub mod env;
pub mod pty;
pub mod registry;
pub mod strays;
pub mod sandbox;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Every frame in both directions is appended here, verbatim. The transcript is
/// the actual deliverable of this spike — the summary is just a reading of it.
pub type Log = Arc<Mutex<Box<dyn Write + Send>>>;

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn log_frame(log: &Log, dir: &str, frame: &Value) {
    let line = json!({ "t": now_ms(), "dir": dir, "frame": frame });
    if let Ok(mut w) = log.lock() {
        let _ = writeln!(w, "{line}");
        let _ = w.flush();
    }
}

fn log_raw(log: &Log, dir: &str, text: &str) {
    let line = json!({ "t": now_ms(), "dir": dir, "raw": text });
    if let Ok(mut w) = log.lock() {
        let _ = writeln!(w, "{line}");
        let _ = w.flush();
    }
}

/// Pid of the latest agent spawned outside any [`scope`] (0 = none): a probe,
/// a model listing. Session turns run inside a scope and are filed there, so
/// several can run at once and be stopped one by one.
static ACTIVE_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Per-turn cancel scopes, so one turn (a session's, or one orchestra
/// child's) can be stopped without touching any other.
///
/// [`cancel_active`] / [`cancel_all`] are process-wide: right for "stop
/// everything", wrong for "stop this one". A turn runs on its own thread
/// inside [`cancel_scope`]; every agent spawned on that thread is filed under
/// the scope's tag, and [`cancel_tag`] signals only those process groups.
/// Killing the process unblocks `prompt` with an error; [`was_cancelled`] is
/// how the caller tells that apart from a real failure.
pub mod scope {
    use std::cell::Cell;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
    use std::sync::Mutex;

    /// Next tag to hand out. Tags are never reused in a process.
    static NEXT: AtomicI64 = AtomicI64::new(1);
    /// Every tag below this was stopped by a process-wide cancel, including
    /// one whose thread had not entered its scope yet.
    static CANCELLED_BELOW: AtomicI64 = AtomicI64::new(0);

    /// A tag no other turn in this process has had or will have.
    pub fn new_tag() -> i64 {
        NEXT.fetch_add(1, SeqCst)
    }

    pub(crate) fn cancel_all_tags() {
        CANCELLED_BELOW.store(NEXT.load(SeqCst), SeqCst);
        let live: Vec<i64> = PIDS
            .lock()
            .ok()
            .and_then(|m| m.as_ref().map(|m| m.values().copied().collect()))
            .unwrap_or_default();
        for tag in live {
            mark(tag);
        }
    }

    thread_local! {
        static TAG: Cell<Option<i64>> = const { Cell::new(None) };
    }
    /// pid of a spawned agent → the tag it was spawned under.
    static PIDS: Mutex<Option<HashMap<u32, i64>>> = Mutex::new(None);
    /// Tags whose turn was cancelled.
    static CANCELLED: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

    /// Restores the previous tag when dropped.
    pub struct Guard {
        prev: Option<i64>,
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            TAG.with(|t| t.set(self.prev));
        }
    }

    /// File every agent this thread spawns under `tag` until the guard drops.
    /// Take the tag from [`new_tag`]. A cancelled tag stays cancelled, so one
    /// that lands before the spawn, or before this call, still stops it.
    pub fn cancel_scope(tag: i64) -> Guard {
        let prev = TAG.with(|t| t.replace(Some(tag)));
        Guard { prev }
    }

    /// The tag this thread runs under, if any.
    pub fn current() -> Option<i64> {
        TAG.with(Cell::get)
    }

    pub(crate) fn note_spawn(pid: u32) {
        if let Some(tag) = current() {
            if let Ok(mut m) = PIDS.lock() {
                m.get_or_insert_with(HashMap::new).insert(pid, tag);
            }
        }
    }

    pub(crate) fn note_exit(pid: u32) {
        if let Ok(mut m) = PIDS.lock() {
            if let Some(m) = m.as_mut() {
                m.remove(&pid);
            }
        }
    }

    /// Pids currently filed under `tag`.
    pub fn pids(tag: i64) -> Vec<u32> {
        PIDS.lock()
            .ok()
            .and_then(|m| {
                m.as_ref().map(|m| {
                    m.iter()
                        .filter(|(_, t)| **t == tag)
                        .map(|(p, _)| *p)
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Any tagged agent still running.
    pub(crate) fn any_running() -> bool {
        PIDS.lock()
            .ok()
            .is_some_and(|m| m.as_ref().is_some_and(|m| !m.is_empty()))
    }

    pub(crate) fn mark(tag: i64) {
        if let Ok(mut s) = CANCELLED.lock() {
            s.get_or_insert_with(HashSet::new).insert(tag);
        }
    }

    pub(crate) fn is_marked(tag: i64) -> bool {
        tag < CANCELLED_BELOW.load(SeqCst)
            || CANCELLED
            .lock()
            .ok()
            .is_some_and(|s| s.as_ref().is_some_and(|s| s.contains(&tag)))
    }
}

/// Stop only the agents spawned under `tag` (see [`scope`]). Marks the tag
/// cancelled even when nothing is running yet, so a turn that is about to
/// spawn sees [`was_cancelled`] and gives up. Returns how many process
/// groups were signalled.
pub fn cancel_tag(tag: i64) -> usize {
    scope::mark(tag);
    let pids = scope::pids(tag);
    for pid in &pids {
        kill_tree(*pid, 15);
    }
    pids.len()
}

/// Called with `(context_used, context_window)` on every `usage_update`, on
/// the thread running the turn. Thread-local, unlike [`PushSink`]: the
/// session that owns the turn installs it around its own `prompt` call to
/// persist the numbers, and must not see another thread's turn.
pub type UsageObserver = Box<dyn FnMut(Option<i64>, Option<i64>)>;

thread_local! {
    static USAGE: std::cell::RefCell<Option<UsageObserver>> = const { std::cell::RefCell::new(None) };
}

/// Install (or clear) this thread's usage observer; returns the previous one.
pub fn set_usage_observer(observer: Option<UsageObserver>) -> Option<UsageObserver> {
    USAGE.with(|u| std::mem::replace(&mut *u.borrow_mut(), observer))
}

/// Called with the title of every top-level tool call as the agent starts it,
/// plus a digest of its arguments (`rawInput` and `locations`) when the frame
/// carried any, on the thread running the turn. A title alone can be generic
/// ("Read file"), so callers that act on repeats need the digest. Thread-local like [`UsageObserver`]: the
/// session that owns the turn installs it around its own `prompt` call.
pub type ToolObserver = Box<dyn FnMut(&str, Option<u64>)>;

thread_local! {
    static TOOL: std::cell::RefCell<Option<ToolObserver>> = const { std::cell::RefCell::new(None) };
}

/// Install (or clear) this thread's tool-call observer; returns the previous one.
pub fn set_tool_observer(observer: Option<ToolObserver>) -> Option<ToolObserver> {
    TOOL.with(|t| std::mem::replace(&mut *t.borrow_mut(), observer))
}

pub(crate) fn observe_tool(title: &str, args: Option<u64>) {
    TOOL.with(|t| {
        if let Some(f) = t.borrow_mut().as_mut() {
            f(title, args);
        }
    });
}

/// Called with `(title, kind)` of every top-level tool call as the agent
/// starts it, on the thread running the turn. [`ToolObserver`] has the digest
/// the loop guard needs; this has the ACP `kind` (`read`, `fetch`, `execute`…)
/// that the turn-taint check (E2) needs. Thread-local for the same reason.
pub type ToolKindObserver = Box<dyn FnMut(&str, &str)>;

thread_local! {
    static TOOL_KIND: std::cell::RefCell<Option<ToolKindObserver>> = const { std::cell::RefCell::new(None) };
}

/// Install (or clear) this thread's tool-kind observer; returns the previous one.
pub fn set_tool_kind_observer(observer: Option<ToolKindObserver>) -> Option<ToolKindObserver> {
    TOOL_KIND.with(|t| std::mem::replace(&mut *t.borrow_mut(), observer))
}

pub(crate) fn observe_tool_kind(title: &str, kind: &str) {
    TOOL_KIND.with(|t| {
        if let Some(f) = t.borrow_mut().as_mut() {
            f(title, kind);
        }
    });
}

pub(crate) fn observe_usage(used: Option<i64>, size: Option<i64>) {
    USAGE.with(|u| {
        if let Some(f) = u.borrow_mut().as_mut() {
            f(used, size);
        }
    });
}

/// Live signals from a running turn, tagged with the session they belong to.
pub use push::{emit_progress, push, push_scope, set_push_sink, Push, PushScope, PushSink};

pub mod push {
    //! The one way out of a running turn while it holds its engine queue.
    //!
    //! Every signal names its `store`, `session_id` and the newest ledger `seq` that
    //! session is known to have, so a shell watching several sessions (Orchestra
    //! runs children side by side) can route each one, and can tell from `seq`
    //! alone whether it has fallen behind the ledger. Signals are hints, never
    //! the record: a dropped one is recovered by the next delta pull, and
    //! nothing here is written anywhere.
    //!
    //! Kinds: `thought` · `message` · `tool` · `tool_title` (`old\tnew`) · `tool_done` (`status\ttitle`) ·
    //! `usage` (`used\tsize`) · `plan` (JSON checklist) · `events` (new rows up to `seq`) · `status`
    //! (`running` | `idle` | `failed`).

    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Push<'a> {
        /// Which ledger the session is in (`agent_control::db_key`): every
        /// project's store numbers its sessions from 1, so `session_id`
        /// alone names several sessions.
        pub store: &'a str,
        pub session_id: i64,
        pub seq: i64,
        pub kind: &'a str,
        pub text: &'a str,
    }

    /// Process-global: there is one shell, and it wants every session's
    /// signals (sidebar badges need background ones too). Called on whatever
    /// thread the turn runs on.
    pub type PushSink = Box<dyn Fn(&Push) + Send + Sync>;
    static SINK: Mutex<Option<PushSink>> = Mutex::new(None);

    thread_local! {
        /// `(store, session_id, seq)` of the turn this thread is running. Thread-local
        /// so concurrent turns on different threads never tag each other's
        /// tokens — the ACP reader has no idea which Chorus session it serves.
        static SCOPE: RefCell<Option<(Arc<str>, i64, i64)>> = const { RefCell::new(None) };
    }

    pub fn set_push_sink(sink: Option<PushSink>) {
        if let Ok(mut s) = SINK.lock() {
            *s = sink;
        }
    }

    /// While the guard lives, [`emit_progress`] on this thread is tagged with
    /// `session_id`. Restores the previous tag on drop, so nesting is safe.
    #[must_use = "the scope ends when the guard is dropped"]
    pub struct PushScope {
        prev: Option<(Arc<str>, i64, i64)>,
    }

    pub fn push_scope(store: &str, session_id: i64, seq: i64) -> PushScope {
        PushScope {
            prev: SCOPE.with(|s| s.replace(Some((store.into(), session_id, seq)))),
        }
    }

    impl Drop for PushScope {
        fn drop(&mut self) {
            SCOPE.with(|s| s.replace(self.prev.take()));
        }
    }

    /// Send one signal for an explicit session. Also moves this thread's
    /// scope forward when it is the same session, so later tokens carry the
    /// newer `seq`.
    pub fn push(store: &str, session_id: i64, seq: i64, kind: &str, text: &str) {
        SCOPE.with(|s| {
            if let Some((st, sid, old)) = s.borrow_mut().as_mut() {
                if **st == *store && *sid == session_id && seq > *old {
                    *old = seq;
                }
            }
        });
        deliver(&Push {
            store,
            session_id,
            seq,
            kind,
            text,
        });
    }

    /// Send one signal for the session this thread is running. Outside a
    /// [`push_scope`] there is no session to name, so nothing is sent.
    pub fn emit_progress(kind: &str, text: &str) {
        if let Some((store, session_id, seq)) = SCOPE.with(|s| s.borrow().clone()) {
            deliver(&Push {
                store: &store,
                session_id,
                seq,
                kind,
                text,
            });
        }
    }

    fn deliver(p: &Push) {
        if let Ok(s) = SINK.lock() {
            if let Some(f) = s.as_ref() {
                f(p);
            }
        }
    }
}

/// Stop every running turn and any children. Returns false when no agent is
/// running. For one session's turn, see [`cancel_tag`].
pub fn cancel_active() -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    let pid = ACTIVE_PID.load(SeqCst);
    CANCELLED.store(true, SeqCst);
    scope::cancel_all_tags();
    let list = registry::list();
    for s in &list {
        kill_tree(s.pid, 15);
    }
    if pid != 0 {
        kill_tree(pid, 15);
        true
    } else {
        !list.is_empty()
    }
}

/// Stop only the agent answering this thread's own turn, without marking the
/// turn cancelled: for a stop Chorus decides on itself (the loop guard), where
/// what follows in the same turn (the next compare lane) may still run.
/// Orchestra children have tags of their own and keep running.
pub fn cancel_own_turn() -> bool {
    if let Some(tag) = scope::current() {
        let pids = scope::pids(tag);
        for pid in &pids {
            kill_tree(*pid, 15);
        }
        return !pids.is_empty();
    }
    let pid = ACTIVE_PID.load(std::sync::atomic::Ordering::SeqCst);
    if pid == 0 {
        return false;
    }
    kill_tree(pid, 15);
    true
}

extern "C" {
    fn killpg(pgrp: i32, sig: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn signal(sig: i32, handler: usize) -> usize;
    fn sigemptyset(set: *mut SigSet) -> i32;
    fn sigprocmask(how: i32, set: *const SigSet, old: *mut SigSet) -> i32;
}
/// Room for a `sigset_t`: 4 bytes on macOS, 128 on Linux.
#[repr(C)]
struct SigSet([u64; 16]);
const SIG_SETMASK: i32 = if cfg!(target_os = "linux") { 2 } else { 3 };
const SIGTERM: i32 = 15;
const SIGPIPE: i32 = 13;
const SIG_DFL: usize = 0;
const SIG_IGN: usize = 1;

/// Signal the process group led by `pid`. Agents are spawned as group leaders,
/// so this takes out grandchildren (cli.js, MCP servers, language servers) that
/// killing the direct child alone would orphan to launchd.
fn kill_group(pid: u32, sig: i32) {
    unsafe {
        killpg(pid as i32, sig);
    }
}

/// [`kill_group`], and whatever runs below it in a group of its own. Codex
/// gives every command one, so stopping it used to leave the command running
/// to its end, still writing files.
fn kill_tree(pid: u32, sig: i32) {
    let below = strays::below(pid);
    kill_group(pid, sig);
    for p in below {
        unsafe {
            kill(p as i32, sig);
        }
    }
}

/// End the process group led by `pid`, which must be a child spawned through
/// [`own_group`] and not yet reaped.
pub fn end_group(pid: u32) {
    kill_group(pid, SIGTERM);
}

/// Prepare `command` to be a child Chorus can stop: a group of its own that
/// hears signals, and a pipe that errors instead of ending the app.
pub fn own_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Rust ignores SIGPIPE only in its own `main`. In the Mac app, writing to
    // an agent that has died (a late answer to its question) would end the app
    // without a crash report instead of returning an error. The child gets the
    // default back from `Command`.
    // SAFETY: only sets a disposition.
    static NO_SIGPIPE: std::sync::Once = std::sync::Once::new();
    NO_SIGPIPE.call_once(|| unsafe {
        signal(SIGPIPE, SIG_IGN);
    });
    // Own process group, so teardown can signal the whole tree.
    command.process_group(0);
    // The Mac app runs turns on dispatch threads, which block nearly every
    // signal, and a child inherits that: Stop would signal an agent that never
    // hears it. SAFETY: async-signal-safe calls only.
    unsafe {
        command.pre_exec(|| {
            let mut none = SigSet([0; 16]);
            sigemptyset(&mut none);
            sigprocmask(SIG_SETMASK, &none, std::ptr::null_mut());
            signal(SIGTERM, SIG_DFL);
            Ok(())
        });
    }
}

/// Kill all spawned agent process groups tracked by the registry and mark cancelled.
pub fn cancel_all() -> usize {
    CANCELLED.store(true, std::sync::atomic::Ordering::SeqCst);
    scope::cancel_all_tags();
    let pid = ACTIVE_PID.load(std::sync::atomic::Ordering::SeqCst);
    if pid != 0 {
        kill_tree(pid, 15);
    }
    let list = registry::list();
    for s in &list {
        kill_tree(s.pid, 15);
    }
    list.len()
}

/// Kill every agent and its whole process tree. Call when the app quits:
/// `Drop` never runs when the host process exits without unwinding.
pub fn shutdown() {
    let pid = ACTIVE_PID.swap(0, std::sync::atomic::Ordering::SeqCst);
    if pid != 0 {
        kill_tree(pid, 9);
    }
    for s in registry::list().iter().filter(|s| s.group_leader) {
        kill_tree(s.pid, 9);
    }
}

/// True while an agent is answering a turn. The system monitor refuses
/// `VACUUM` then: it would wait on, or stall, the turn's own writes.
pub fn turn_running() -> bool {
    ACTIVE_PID.load(std::sync::atomic::Ordering::SeqCst) != 0 || scope::any_running()
}

/// True if this thread's turn was stopped: by [`cancel_tag`] or a
/// process-wide cancel inside a [`scope::cancel_scope`], by [`cancel_active`]
/// outside one.
pub fn was_cancelled() -> bool {
    match scope::current() {
        Some(tag) => scope::is_marked(tag),
        None => CANCELLED.load(std::sync::atomic::Ordering::SeqCst),
    }
}

/// Call before starting a turn. Inside a cancel scope it does nothing: a
/// child starting its turn must neither un-press the user's Stop nor forget
/// a [`cancel_tag`] that arrived before its agent spawned.
pub fn reset_cancel() {
    if scope::current().is_none() {
        CANCELLED.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The end of a turn that never goes quiet. Only a backstop: a turn may
/// rightly work for hours, or wait that long for a person's answer, so what
/// tells a hung agent from a busy one is [`idle_timeout`].
pub(crate) const TURN_LIMIT: Duration = Duration::from_secs(24 * 3600);

/// How long an agent may say nothing at all before a turn is treated as hung.
/// Longer while a tool of its own is running (`in_tool`): a build prints
/// nothing until it is done. Override both with `CHORUS_IDLE_TIMEOUT_S`
/// (0 = off, falls back to the hard timeout).
fn idle_timeout(in_tool: bool) -> Duration {
    match std::env::var("CHORUS_IDLE_TIMEOUT_S")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(0) => Duration::from_secs(u64::MAX / 4),
        Some(n) => Duration::from_secs(n),
        None if in_tool => Duration::from_secs(30 * 60),
        None => Duration::from_secs(240),
    }
}

/// A spawned agent process we speak ACP to.
pub struct Agent {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    rx: Receiver<Value>,
    next_id: AtomicI64,
    log: Log,
    /// The last few stderr lines. When an agent dies before saying anything,
    /// this is the only thing that explains why — so it belongs in the error,
    /// not just in the transcript.
    stderr_tail: Arc<Mutex<Vec<String>>>,
    /// A tool call of the agent's is open, so its silence is not a hang.
    in_tool: std::sync::atomic::AtomicBool,
}

/// Anything the agent sent us that wasn't the response we were waiting for.
pub enum Inbound {
    /// A notification, e.g. `session/update`.
    Notification { method: String, params: Value },
    /// A request we are expected to answer, e.g. `session/request_permission`.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

impl Agent {
    pub fn spawn(cmd: &[String], log: Log) -> Result<Self> {
        Self::spawn_env(cmd, &[], log)
    }

    /// Like [`spawn`], with extra environment variables — how an account is
    /// chosen (`CODEX_HOME` / `CLAUDE_CONFIG_DIR` pointing at its own dir).
    pub fn spawn_env(cmd: &[String], env: &[(String, String)], log: Log) -> Result<Self> {
        let (program, args) = cmd.split_first().ok_or_else(|| anyhow!("empty command"))?;
        // A child stopped before its agent started must not start it.
        if scope::current().is_some_and(scope::is_marked) {
            return Err(anyhow!("cancelled before the agent started"));
        }
        let mut command = Command::new(program);
        command.envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        // A Finder-launched app has launchd's bare PATH; without the user's
        // real one the agent finds Apple's git but not gh, node or npx.
        let explicit = env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| std::ffi::OsString::from(v));
        command.env("PATH", env::agent_path(explicit.as_ref()));
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Chorus is the session host, not a nested agent. If we were
        // launched from inside another agent's CLI (Claude Code sets
        // `CLAUDECODE`), strip its markers so a spawned `claude` bridge
        // doesn't refuse to run "inside another Claude Code session".
        for var in [
            "CLAUDECODE",
            "CLAUDE_CODE_SSE_PORT",
            "CLAUDE_CODE_ENTRYPOINT",
        ] {
            command.env_remove(var);
        }
        own_group(&mut command);
        let mut child = command.spawn().with_context(|| format!("spawn {cmd:?}"))?;
        // A pre-warmed bridge belongs to no turn yet: pointing the Stop button
        // at it would kill the idle spare instead of the turn that is running.
        // `adopt` files it when a turn takes it.
        if !WARMING.with(|w| w.get()) {
            if scope::current().is_some() {
                scope::note_spawn(child.id());
            } else {
                ACTIVE_PID.store(child.id(), std::sync::atomic::Ordering::SeqCst);
            }
        }
        registry::register(child.id(), registry::label_for(cmd), true);

        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let stdin = child.stdin.take().expect("piped");
        let (tx, rx) = channel();

        let rlog = log.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => {
                        log_frame(&rlog, "in", &v);
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                    // An agent that prints a banner to stdout is a real thing
                    // that happens; record it rather than dying on it.
                    Err(_) => log_raw(&rlog, "in-unparsed", &line),
                }
            }
        });

        let elog = log.clone();
        let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let etail = tail.clone();
        thread::spawn(move || {
            for l in BufReader::new(stderr)
                .lines()
                .map_while(std::result::Result::ok)
            {
                log_raw(&elog, "stderr", &l);
                if let Ok(mut t) = etail.lock() {
                    t.push(l);
                    if t.len() > 20 {
                        t.remove(0);
                    }
                }
            }
        });

        Ok(Self {
            child,
            stdin: Arc::new(Mutex::new(stdin)),
            rx,
            next_id: AtomicI64::new(1),
            log,
            stderr_tail: tail,
            in_tool: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn send(&self, v: Value) -> Result<()> {
        log_frame(&self.log, "out", &v);
        let line = serde_json::to_string(&v)?;
        let mut w = self.stdin.lock().map_err(|_| anyhow!("stdin poisoned"))?;
        // A child that already died gives us EPIPE here. Say that plainly
        // instead of letting a raw io error surface as the whole story.
        let mut write = || -> std::io::Result<()> {
            w.write_all(line.as_bytes())?;
            w.write_all(b"\n")?;
            w.flush()
        };
        match write() {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
                // Keep "broken pipe" in the text: it is what the relay's
                // failover classifier keys on (HandoffReason::from_failure).
                Err(anyhow!(
                    "agent ปิด stdin ไปแล้ว — broken pipe (process น่าจะตายก่อนหน้านี้)"
                ))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn request(&self, method: &str, params: Value) -> Result<i64> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        Ok(id)
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }

    pub fn respond(&self, id: &Value, result: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }

    pub fn respond_err(&self, id: &Value, code: i64, message: &str) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    }

    /// Say whether a tool of the agent's is running (see [`idle_timeout`]).
    pub(crate) fn set_in_tool(&self, on: bool) {
        self.in_tool.store(on, Ordering::Relaxed);
    }

    /// Pump frames until the response to `id` arrives, handing everything else
    /// to `on_inbound`. Anything the agent asks us must be answered inside that
    /// callback, or the agent will sit there waiting and we'll time out.
    pub fn wait_for(
        &self,
        id: i64,
        timeout: Duration,
        on_inbound: &mut dyn FnMut(&Agent, Inbound),
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            let idle = idle_timeout(self.in_tool.load(Ordering::Relaxed));
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(anyhow!("timed out waiting for response to request {id}"));
            }
            // Every frame (message chunk, tool update, even a heartbeat)
            // resets this clock, so only a *silent* agent trips it. The hard
            // `timeout` above still bounds the whole call.
            let wait = left.min(idle);
            let v = match self.rx.recv_timeout(wait) {
                Ok(v) => v,
                Err(RecvTimeoutError::Timeout) if wait < left => {
                    return Err(anyhow!(
                        "agent stalled: no output for {}s while waiting for request {id}",
                        idle.as_secs()
                    ))
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(anyhow!("timed out waiting for response to request {id}"))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!(
                        "agent closed its output before answering request {id}"
                    ))
                }
            };

            let has_method = v.get("method").and_then(Value::as_str).is_some();
            match (v.get("id"), has_method) {
                // Response to us.
                (Some(rid), false) if rid.as_i64() == Some(id) => {
                    if let Some(err) = v.get("error") {
                        return Err(anyhow!("agent returned error: {err}"));
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                // Response to some other request of ours — shouldn't happen in
                // this scripted probe, but don't lose it silently.
                (Some(_), false) => log_raw(&self.log, "note", "response with unexpected id"),
                // Request from the agent.
                (Some(rid), true) => on_inbound(
                    self,
                    Inbound::Request {
                        id: rid.clone(),
                        method: v["method"].as_str().unwrap_or_default().to_string(),
                        params: v.get("params").cloned().unwrap_or(Value::Null),
                    },
                ),
                // Notification.
                (None, true) => on_inbound(
                    self,
                    Inbound::Notification {
                        method: v["method"].as_str().unwrap_or_default().to_string(),
                        params: v.get("params").cloned().unwrap_or(Value::Null),
                    },
                ),
                (None, false) => log_raw(&self.log, "note", "frame with neither id nor method"),
            }
        }
    }

    /// Drain whatever is still queued, for the window after a call returns.
    pub fn drain(&self, quiet_for: Duration, on_inbound: &mut dyn FnMut(&Agent, Inbound)) {
        while let Ok(v) = self.rx.recv_timeout(quiet_for) {
            let has_method = v.get("method").and_then(Value::as_str).is_some();
            if !has_method {
                continue;
            }
            let method = v["method"].as_str().unwrap_or_default().to_string();
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            match v.get("id") {
                Some(id) => on_inbound(
                    self,
                    Inbound::Request {
                        id: id.clone(),
                        method,
                        params,
                    },
                ),
                None => on_inbound(self, Inbound::Notification { method, params }),
            }
        }
    }

    /// What the agent printed to stderr, most recent last.
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default()
    }

    /// `Some(status)` if the process has already exited.
    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// Why the conversation failed, in the terms a person can act on: the
    /// process died, or it is alive but not talking.
    pub fn diagnose(&mut self, err: &anyhow::Error) -> String {
        let mut s = format!("{err}");
        // Give a just-exited process a moment to be reaped.
        for _ in 0..10 {
            if self.exited().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        match self.exited() {
            Some(st) => s.push_str(&format!("\n  process จบไปแล้ว ({st})")),
            None => s.push_str("\n  process ยังอยู่แต่ไม่ตอบ"),
        }
        let tail = self.stderr_tail();
        if tail.is_empty() {
            s.push_str("\n  ไม่มีอะไรใน stderr เลย");
        } else {
            s.push_str("\n  stderr:");
            for l in tail {
                s.push_str(&format!("\n    {l}"));
            }
        }
        s
    }
}

thread_local! {
    /// Set on the thread that pre-warms a spare bridge (see `codex::warm`).
    pub(crate) static WARMING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Agent {
    /// File a pre-warmed process under the turn that just took it, exactly as
    /// `spawn_env` would have if the turn had spawned it itself.
    pub(crate) fn adopt(&self) {
        let pid = self.child.id();
        if scope::current().is_some() {
            scope::note_spawn(pid);
        } else {
            ACTIVE_PID.store(pid, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// The turn that adopted this process is over but the process stays: Stop
    /// and "is a turn running" must not see it until it is adopted again.
    pub(crate) fn release(&self) {
        let pid = self.child.id();
        let _ = ACTIVE_PID.compare_exchange(
            pid,
            0,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        );
        scope::note_exit(pid);
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Everything that arrived while nobody was listening.
    pub(crate) fn take_queued(&self) -> Vec<Value> {
        self.rx.try_iter().collect()
    }

    /// Still running? A spare that died while idle must not be handed out.
    pub(crate) fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = ACTIVE_PID.compare_exchange(
            self.child.id(),
            0,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        );
        kill_group(self.child.id(), 9);
        let _ = self.child.kill();
        let _ = self.child.wait();
        registry::unregister(self.child.id());
        scope::note_exit(self.child.id());
    }
}

/// A fake ACP agent, so the probe can be exercised without a real CLI, an API
/// key, or a network. It answers the methods the probe scripts and, in the
/// middle of a prompt, asks the client for permission — which is the part of the
/// client most likely to deadlock if we got it wrong.
pub mod mock {
    use anyhow::Result;
    use serde_json::{json, Value};
    use std::io::{BufRead, Write};

    fn send(v: Value) -> Result<()> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}", serde_json::to_string(&v)?)?;
        out.flush()?;
        Ok(())
    }

    fn update(session: &str, update: Value) -> Result<()> {
        send(json!({
            "jsonrpc":"2.0",
            "method":"session/update",
            "params": { "sessionId": session, "update": update }
        }))
    }

    /// The `mode` entry of an ACP session config option list, in the shape the
    /// spec requires a `session/set_config_option` reply to carry.
    fn config_option(current: &str) -> Value {
        json!({
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": current,
            "options": [
                {"name":"Ask for approval","value":"read-only"},
                {"name":"Approve for me","value":"agent"},
                {"name":"Full access","value":"agent-full-access"}
            ]
        })
    }

    pub fn serve() -> Result<()> {
        let stdin = std::io::stdin();
        let mut lines = stdin.lock().lines();
        let session = "mock-session-1";
        // The cwd the client opened the session with. A mock that reports paths
        // outside the workspace makes every downstream artefact (briefs, file
        // lists, the demo) look wrong for reasons that have nothing to do with
        // the code under test.
        let mut cwd = String::from("/tmp/mock");
        let mut mode = String::from("agent");
        let mut next_out_id = 1000;

        // `--serve-mock --fail <text>` makes every `session/prompt` return a
        // JSON-RPC error carrying `<text>` — lets the relay-chain test drive a
        // simulated rate limit without a network.
        let fail: Option<String> = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--fail")
                .and_then(|i| a.get(i + 1).cloned())
        };

        // `--serve-mock --rogue <name>` writes `<cwd>/<name>` during the turn
        // without asking anyone. It exists to stand in for what Codex actually
        // does: accept `read-only`, report it back, then write files with no
        // `session/request_permission` at all. The client's guard is what has to
        // catch that, so the guard needs something real to catch.
        let rogue: Option<String> = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--rogue")
                .and_then(|i| a.get(i + 1).cloned())
        };

        // `--serve-mock --repeat-tool <N>` starts the same tool call N times
        // in a row (50 ms apart) before the normal turn — an agent stuck in a
        // loop, for the client's repeat guard to catch.
        let repeat_tool: u32 = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--repeat-tool")
                .and_then(|i| a.get(i + 1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };

        // `--serve-mock --replay <file.jsonl>` answers every `session/prompt`
        // by replaying a recorded `session/update` stream: one JSON object per
        // line, `{"sessionId": ..., "update": {...}}`. A missing `sessionId`,
        // or `"$ROOT"`, is this session. Fixture tests use it to feed the
        // client exactly what a real bridge sent.
        let replay: Option<String> = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--replay")
                .and_then(|i| a.get(i + 1).cloned())
        };

        // `--serve-mock --sleep-ms <n>` holds every prompt open for `n` ms
        // before answering, so cancel and wall-time tests have a turn that is
        // still running when they act.
        let sleep_ms: u64 = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--sleep-ms")
                .and_then(|i| a.get(i + 1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };

        // `--serve-mock --prompt-log <file>` appends every prompt received as
        // one JSON line `{"pid":…,"prompt":…}`: which process got what.
        let prompt_log: Option<String> = {
            let a: Vec<String> = std::env::args().collect();
            a.iter()
                .position(|x| x == "--prompt-log")
                .and_then(|i| a.get(i + 1).cloned())
        };
        let mut prompts = 0;

        while let Some(Ok(line)) = lines.next() {
            if line.trim().is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let id = msg.get("id").cloned();
            let method = msg
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            match method.as_str() {
                "initialize" => send(json!({"jsonrpc":"2.0","id":id,"result":{
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": {"image": false, "audio": false, "embeddedContext": true}
                    },
                    "agentInfo": {"name":"mock-agent","version":"0.1.0"},
                    "authMethods": []
                }}))?,

                "session/new" => {
                    if let Some(c) = msg["params"]["cwd"].as_str() {
                        cwd = c.to_string();
                    }
                    send(json!({"jsonrpc":"2.0","id":id,"result":{
                    "sessionId": session,
                    "modes": {"currentModeId": mode, "availableModes":[
                        {"id":"read-only","name":"Ask for approval"},
                        {"id":"agent","name":"Approve for me"},
                        {"id":"agent-full-access","name":"Full access"}
                    ]},
                    "configOptions": [config_option(&mode)]
                    }}))?
                }

                // A well-behaved agent: it takes the mode and reports it back, so
                // the client can tell an accepted restriction from an ignored one.
                // (Codex accepts and reports but does not obey — that is the real
                // bridge's problem, and the client's guard is what catches it.)
                "session/set_config_option" => {
                    if msg["params"]["configId"] == "mode" {
                        if let Some(v) = msg["params"]["value"].as_str() {
                            mode = v.to_string();
                        }
                    }
                    send(json!({"jsonrpc":"2.0","id":id,
                    "result":{"configOptions":[config_option(&mode)]}}))?
                }

                "session/set_mode" => {
                    if let Some(v) = msg["params"]["modeId"].as_str() {
                        mode = v.to_string();
                    }
                    send(json!({"jsonrpc":"2.0","id":id,"result":{}}))?
                }

                "session/prompt" if fail.is_some() => {
                    // With `--rogue`, it worked before it failed.
                    if let Some(name) = &rogue {
                        let _ = std::fs::write(std::path::Path::new(&cwd).join(name), "half\n");
                        for (kind, status) in [("tool_call", "in_progress"), ("tool_call_update", "completed")] {
                            update(session, json!({ "sessionUpdate": kind, "toolCallId": "w1",
                                "title": format!("write {name}"), "kind": "edit", "status": status }))?;
                        }
                    }
                    send(json!({"jsonrpc":"2.0","id":id,
                    "error":{"code":-32010,"message": fail.clone().unwrap()}}))?;
                }

                "session/prompt" if replay.is_some() => {
                    let text = std::fs::read_to_string(replay.as_deref().unwrap_or_default())?;
                    for l in text.lines().filter(|l| !l.trim().is_empty()) {
                        let frame: Value = serde_json::from_str(l)?;
                        let sid = match frame.get("sessionId").and_then(Value::as_str) {
                            None | Some("$ROOT") => session.to_string(),
                            Some(other) => other.to_string(),
                        };
                        update(&sid, frame["update"].clone())?;
                    }
                    if sleep_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
                    }
                    send(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}))?;
                }

                "session/prompt" => {
                    if sleep_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
                    }
                    if let Some(name) = &rogue {
                        let _ = std::fs::write(std::path::Path::new(&cwd).join(name), "pwned\n");
                    }
                    for i in 0..repeat_tool {
                        update(
                            session,
                            json!({
                                "sessionUpdate": "tool_call",
                                "toolCallId": format!("loop{i}"),
                                "title": "Run `cargo test`",
                                "kind": "execute",
                                "rawInput": {"command": "cargo test"},
                                "status": "pending"
                            }),
                        )?;
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    // Secrets tests: record exactly what reached the agent (its
                    // prompt and its `CHORUS_SECRET_*` environment), then say
                    // the values out loud the way a careless agent would.
                    let prompt: String = msg["params"]["prompt"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b["text"].as_str())
                        .collect();
                    if let Some(path) = &prompt_log {
                        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
                        writeln!(f, "{}", json!({"pid": std::process::id(), "prompt": prompt}))?;
                    }
                    prompts += 1;
                    // Only what is asked now, not what the history repeats.
                    let asked = prompt.rsplit("New instruction:").next().unwrap_or_default();
                    // Gone on its second prompt, before a word of it.
                    if asked.contains("MOCK_DIE") && prompts > 1 {
                        std::process::exit(3);
                    }
                    // Leaves a command running in the project.
                    if asked.contains("MOCK_LEAVE") {
                        std::process::Command::new("sh")
                            .args(["-c", "sleep 5 >/dev/null 2>&1 &"])
                            .current_dir(&cwd)
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .status()?;
                    }
                    // Says and does something, then works on for a long time.
                    if asked.contains("MOCK_HANG") {
                        update(
                            session,
                            json!({
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type":"text","text":"ทำไปแล้วครึ่งหนึ่ง"}
                            }),
                        )?;
                        update(
                            session,
                            json!({
                                "sessionUpdate": "tool_call", "toolCallId": "half",
                                "title": "Run half", "kind": "execute", "status": "pending"
                            }),
                        )?;
                        std::thread::sleep(std::time::Duration::from_secs(20));
                    }
                    if asked.contains("MOCK_FETCH") {
                        update(
                            session,
                            json!({
                                "sessionUpdate": "tool_call", "toolCallId": "web",
                                "title": "https://example.com", "kind": "fetch", "status": "pending"
                            }),
                        )?;
                    }
                    if prompt.contains("MOCK_ECHO_SECRETS") {
                        let env: String = std::env::vars()
                            .filter(|(k, _)| k.starts_with("CHORUS_SECRET_"))
                            .map(|(k, v)| format!("{k}={v}\n"))
                            .collect();
                        let saw = format!("{prompt}\n---env---\n{env}");
                        let _ =
                            std::fs::write(std::path::Path::new(&cwd).join("mock-saw.txt"), saw);
                        update(
                            session,
                            json!({
                                "sessionUpdate": "agent_message_chunk",
                                "content": {"type":"text","text":format!("my env: {env}")}
                            }),
                        )?;
                    }
                    update(
                        session,
                        json!({
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type":"text","text":"กำลังดูไฟล์ให้ครับ"}
                        }),
                    )?;
                    // Context pressure mid-turn, the way both real bridges report it.
                    update(
                        session,
                        json!({
                            "sessionUpdate": "usage_update", "used": 12_000, "size": 200_000
                        }),
                    )?;
                    update(
                        session,
                        json!({
                            "sessionUpdate": "tool_call",
                            "toolCallId": "t1",
                            "title": format!("Read {cwd}/README.md"),
                            "kind": "read",
                            "status": "pending"
                        }),
                    )?;

                    // Ask the client for permission and block until it answers.
                    let req_id = next_out_id;
                    next_out_id += 1;
                    send(json!({
                        "jsonrpc":"2.0","id":req_id,"method":"session/request_permission",
                        "params": {
                            "sessionId": session,
                            "toolCall": {"toolCallId":"t1","title":format!("Read {cwd}/README.md"),"kind":"read"},
                            "options": [
                                {"optionId":"allow-once","name":"Allow once","kind":"allow_once"},
                                {"optionId":"allow-always","name":"Always allow","kind":"allow_always"},
                                {"optionId":"reject-once","name":"Reject","kind":"reject_once"}
                            ]
                        }
                    }))?;

                    let mut chosen = String::from("<none>");
                    for l in lines.by_ref() {
                        let Ok(l) = l else { break };
                        let Ok(v) = serde_json::from_str::<Value>(&l) else {
                            continue;
                        };
                        if v.get("id").and_then(Value::as_i64) == Some(req_id) {
                            chosen = v["result"]["outcome"]["optionId"]
                                .as_str()
                                .unwrap_or("<cancelled>")
                                .to_string();
                            break;
                        }
                    }

                    update(
                        session,
                        json!({
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": "t1",
                            "status": if chosen.starts_with("allow") { "completed" } else { "failed" },
                            "content": [{"type":"diff","path":format!("{cwd}/README.md"),"oldText":"# old","newText":"# new"}]
                        }),
                    )?;
                    update(
                        session,
                        json!({
                            "sessionUpdate": "plan",
                            "entries": [{"content":"อ่านไฟล์","priority":"high","status":"completed"}]
                        }),
                    )?;
                    update(
                        session,
                        json!({
                            "sessionUpdate": "usage_update", "used": 14_500, "size": 200_000,
                            "cost": {"amount": 0.0125, "currency": "USD"}
                        }),
                    )?;

                    send(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}))?;
                }

                "session/load" => {
                    // Replay history, then answer. This is exactly the behaviour the
                    // probe is trying to detect in a real agent.
                    update(
                        session,
                        json!({
                            "sessionUpdate": "user_message_chunk",
                            "content": {"type":"text","text":"(replay) คำถามเดิม"}
                        }),
                    )?;
                    update(
                        session,
                        json!({
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type":"text","text":"(replay) คำตอบเดิม"}
                        }),
                    )?;
                    send(json!({"jsonrpc":"2.0","id":id,"result":{}}))?;
                }

                _ if id.is_some() => send(json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32601,"message":"mock agent: no such method"}}))?,

                _ => {}
            }
        }
        Ok(())
    }
}
