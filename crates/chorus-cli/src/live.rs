//! Agents kept running between turns.
//!
//! A fresh provider session has to read the whole conversation again before it
//! can answer: with 36k tokens behind it Codex took 4–7 s to its first word,
//! against 2.7 s in a session it already had open (measured 29 Dec 2026). So
//! after a clean turn the process stays, and the next turn to the same agent
//! sends only what is new.
//!
//! The ledger is still the only source of truth (rule 2.2). What is held here
//! can be thrown away at any moment and the next turn starts from the ledger,
//! which is also the answer to every doubt below: when in doubt, drop it.
//!
//! `CHORUS_LIVE_AGENT=off` turns it off.

use chorus_acp::codex::CodexAgent;
use chorus_core::taint::Taint;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Idle processes across the whole app. Each one is a few hundred MB.
const MAX_IDLE: usize = 2;
const IDLE: Duration = Duration::from_secs(10 * 60);
/// Past this share of its window the provider starts summarising its own
/// history; Chorus's context is the better summary.
const FULL_AT: f64 = 0.7;

/// What an agent already knows, so a turn repeats nothing and omits nothing.
#[derive(Debug, Clone, Default)]
pub struct Book {
    /// The agent's name with its account (`codex@work`).
    pub agent: String,
    /// Every ledger row up to here is known to it, except [`Self::unseen`].
    pub seen_seq: i64,
    /// Rows others wrote while its last turn ran.
    pub unseen: Vec<i64>,
    /// Everything Chorus sent it.
    pub sent: String,
    /// The memory facts among it. One that is no longer a fact cannot be
    /// taken back out of an agent's head, so that ends it.
    pub facts: Vec<String>,
    /// What it has read from outside, for as long as it lives.
    pub taint: Option<Taint>,
}

pub struct Live {
    pub agent: CodexAgent,
    pub book: Book,
    /// The launch configuration it was started with (`warm::key`).
    pub key: u64,
}

struct Entry {
    owner: u64,
    store: String,
    sess: i64,
    since: Instant,
    live: Live,
}

static IDLE_AGENTS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

pub fn enabled() -> bool {
    !std::env::var("CHORUS_LIVE_AGENT").is_ok_and(|v| matches!(v.as_str(), "off" | "0" | "false"))
}

/// Whether the agent's bridge keeps a conversation at all. Antigravity's does
/// when `agy` has an ACP server; otherwise it starts `agy` anew every prompt.
pub fn remembers(agent_name: &str) -> bool {
    let n = agent_name.to_lowercase();
    !(n.contains("antigravity") || n.contains("agy")) || chorus_acp::agy::remembers()
}

/// Whether a context of `used` out of `window` leaves room for more turns.
/// Unknown counts as no.
pub fn has_room(used: Option<i64>, window: Option<i64>) -> bool {
    matches!((used, window), (Some(u), Some(w)) if w > 0 && (u as f64) < FULL_AT * w as f64)
}

/// Remove the entries `gone` picks, killing their processes after the lock is
/// released.
fn remove(gone: impl Fn(&Entry) -> bool) {
    let dropped: Vec<Entry> = match IDLE_AGENTS.lock() {
        Ok(mut all) => {
            let (out, keep) = std::mem::take(&mut *all).into_iter().partition(|e| gone(e));
            *all = keep;
            out
        }
        Err(_) => return,
    };
    drop(dropped);
}

pub fn put(owner: u64, store: &str, sess: i64, live: Live) {
    remove(|e| e.store == store && e.sess == sess);
    let oldest = {
        let Ok(mut all) = IDLE_AGENTS.lock() else { return };
        all.push(Entry { owner, store: store.to_string(), sess, since: Instant::now(), live });
        (all.len() > MAX_IDLE).then(|| all.remove(0))
    };
    drop(oldest);
    reap_later();
}

pub fn take(store: &str, sess: i64) -> Option<Live> {
    remove(|e| e.since.elapsed() >= IDLE);
    let mut all = IDLE_AGENTS.lock().ok()?;
    let i = all.iter().position(|e| e.store == store && e.sess == sess)?;
    Some(all.remove(i).live)
}

pub fn forget(store: &str, sess: i64) {
    remove(|e| e.store == store && e.sess == sess);
}

/// Every idle process running as `agent` (`codex@work`), whatever its session.
pub fn forget_agent(agent: &str) {
    remove(|e| e.live.book.agent == agent);
}

/// A closing session takes its own agent with it, not one a second handle on
/// the same session has put there.
pub fn forget_owner(owner: u64) {
    remove(|e| e.owner == owner);
}

/// What the idle agent of this session knows, and the configuration it runs.
pub fn peek(store: &str, sess: i64) -> Option<(Book, u64)> {
    let all = IDLE_AGENTS.lock().ok()?;
    let e = all.iter().find(|e| e.store == store && e.sess == sess && e.since.elapsed() < IDLE)?;
    Some((e.live.book.clone(), e.live.key))
}

/// Process id of this session's idle agent (tests, diagnostics).
pub fn pid(store: &str, sess: i64) -> Option<u32> {
    let all = IDLE_AGENTS.lock().ok()?;
    all.iter().find(|e| e.store == store && e.sess == sess).map(|e| e.live.agent.pid())
}

pub fn next_owner() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Sweep once a minute while anything is idle.
fn reap_later() {
    static RUNNING: Mutex<bool> = Mutex::new(false);
    {
        let Ok(mut running) = RUNNING.lock() else { return };
        if std::mem::replace(&mut *running, true) {
            return;
        }
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60));
        remove(|e| e.since.elapsed() >= IDLE);
        let Ok(mut running) = RUNNING.lock() else { return };
        if IDLE_AGENTS.lock().map_or(true, |all| all.is_empty()) {
            *running = false;
            return;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_or_nearly_full_window_has_no_room() {
        assert!(has_room(Some(30_000), Some(200_000)));
        assert!(!has_room(Some(150_000), Some(200_000)));
        assert!(!has_room(None, Some(200_000)));
        assert!(!has_room(Some(1), None));
    }

    #[test]
    fn antigravity_remembers_only_through_its_own_acp_server() {
        assert!(remembers("codex@work") && remembers("claude"));
        assert_eq!(remembers("antigravity"), chorus_acp::agy::remembers());
        assert_eq!(remembers("agy"), chorus_acp::agy::remembers());
    }
}
