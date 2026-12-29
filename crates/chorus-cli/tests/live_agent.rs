//! An agent kept running between turns: it is sent what is new, all of it and
//! once, and is dropped whenever it cannot be trusted with the next turn.
//!
//! Every turn runs under `AllowAll` against the mock, whose `--prompt-log`
//! says which process received which prompt.

use chorus_cli::live;
use chorus_cli::session::{Permission, Policy, Session};
use chorus_core::memory;
use chorus_core::types::{EventKind, NewEvent};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

mod common;

/// The registry holds two agents for the whole process.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Rig {
    s: Session,
    log: PathBuf,
    _dir: tempfile::TempDir,
    _lock: MutexGuard<'static, ()>,
}

fn rig() -> Rig {
    let lock = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    std::env::set_var("CHORUS_BRIDGE_PREWARM", "off");
    std::env::set_var("CHORUS_SECRETS_BACKEND", "memory");
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CHORUS_STATE_DIR", dir.path().join("state"));
    let cwd = dir.path().join("w");
    std::fs::create_dir_all(&cwd).unwrap();
    let log = dir.path().join("prompts.jsonl");
    let mut s = Session::create(&dir.path().join("s.db"), &cwd, "live").unwrap().with_bridge(vec![
        common::probe_bin().to_string_lossy().into_owned(),
        "--serve-mock".into(),
        "--prompt-log".into(),
        log.to_string_lossy().into_owned(),
    ]);
    s.set_keep_agents(true);
    Rig { s, log, _dir: dir, _lock: lock }
}

impl Rig {
    fn say(&mut self, agent: &str, text: &str) {
        self.s.run_turn(agent, "p", text, Policy::AllowAll).unwrap();
    }

    /// `(pid, prompt)` of every prompt so far.
    fn prompts(&self) -> Vec<(u64, String)> {
        std::fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                (v["pid"].as_u64().unwrap(), v["prompt"].as_str().unwrap().to_string())
            })
            .collect()
    }

    fn pid(&self) -> Option<u32> {
        live::pid(&self.s.store_key(), self.s.session_id())
    }
}

fn kill(pid: u32) {
    std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
}

#[test]
fn the_second_message_goes_to_the_same_agent_and_carries_only_itself() {
    let mut r = rig();
    r.say("codex", "คำขอแรก");
    r.say("codex", "คำขอที่สอง");
    r.say("codex", "คำขอที่สาม");
    let p = r.prompts();
    assert!(p.iter().all(|(pid, _)| *pid == p[0].0), "one process: {p:?}");
    assert_eq!(p[1].1, "คำขอที่สอง");
    assert_eq!(p[2].1, "คำขอที่สาม");
    // The bridge reports a running total of its cost; the ledger must not
    // add the first turn again with every later one.
    let cost: f64 = r
        .s
        .store()
        .conn()
        .query_row("SELECT COALESCE(SUM(cost_usd), 0) FROM event", [], |x| x.get(0))
        .unwrap();
    assert!((cost - 0.0125).abs() < 1e-9, "{cost}");
}

#[test]
fn an_agent_that_comes_back_knows_what_the_other_did() {
    let mut r = rig();
    r.say("codex", "งานของ codex");
    r.say("claude", "งานของ claude");
    r.say("codex", "กลับมา codex");
    let p = r.prompts();
    assert_ne!(p[0].0, p[2].0, "switching agents ends the first");
    assert!(p[2].1.contains("งานของ codex") && p[2].1.contains("งานของ claude"), "{}", p[2].1);
}

#[test]
fn what_others_wrote_since_is_told_once() {
    let mut r = rig();
    r.say("codex", "เริ่ม");
    let c = r.s.store().conn();
    let other = chorus_core::actor::intern(c, "reviewer", "x").unwrap();
    let sess = r.s.session_id();
    chorus_core::ledger::append(c, &NewEvent::new(sess, EventKind::Msg, other, "ลูกพบ-บั๊กในไฟล์-ก")).unwrap();
    memory::add(c, 1, "fact-ใหม่ ใช้ pnpm ในโปรเจกต์").unwrap();
    r.say("codex", "ใช้ pnpm ในโปรเจกต์ไหม");
    r.say("codex", "ใช้ pnpm ในโปรเจกต์ไหม ถามอีกครั้ง");
    let p = r.prompts();
    assert_eq!(p[0].0, p[2].0);
    assert!(p[1].1.contains("reviewer: ลูกพบ-บั๊กในไฟล์-ก"), "{}", p[1].1);
    assert_eq!(p[1].1.matches("fact-ใหม่").count(), 1, "{}", p[1].1);
    assert!(!p[1].1.contains("เริ่ม"), "its own turn is not repeated: {}", p[1].1);
    assert_eq!(p[2].1, "ใช้ pnpm ในโปรเจกต์ไหม ถามอีกครั้ง");
}

#[test]
fn one_that_died_is_replaced_with_the_whole_session() {
    // While idle.
    let mut r = rig();
    r.say("codex", "จำคำว่า มะม่วง");
    kill(r.pid().expect("kept"));
    r.say("codex", "คำอะไร");
    let p = r.prompts();
    assert_eq!(p.len(), 2);
    assert_ne!(p[0].0, p[1].0);
    assert!(p[1].1.contains("มะม่วง") && p[1].1.contains("คำอะไร"), "{}", p[1].1);

    // On receiving the message, before doing anything with it.
    r.say("codex", "MOCK_DIE ต่อเลย");
    let p = r.prompts();
    assert_eq!(p.len(), 4, "sent again once: {p:?}");
    assert_eq!(p[2].0, p[1].0);
    assert_ne!(p[3].0, p[2].0);
    assert!(p[3].1.contains("มะม่วง") && p[3].1.contains("MOCK_DIE"), "{}", p[3].1);
}

#[test]
fn an_agent_that_left_a_command_running_is_not_kept() {
    let mut r = rig();
    r.say("codex", "MOCK_LEAVE");
    assert_eq!(r.pid(), None);
}

#[test]
fn an_agent_is_not_kept_after_a_stop_a_changed_fact_or_files_put_back() {
    let mut r = rig();
    memory::add(r.s.store().conn(), 1, "ข้อเก่า ใช้ npm").unwrap();
    r.say("codex", "หนึ่ง ใช้ npm");
    r.s.store().conn().execute("DELETE FROM fact", []).unwrap();
    r.say("codex", "สอง");
    let p = r.prompts();
    assert_ne!(p[0].0, p[1].0, "it still believed a fact that is gone");

    assert!(r.pid().is_some());
    r.s.restore_to("").unwrap();
    assert_eq!(r.pid(), None);

    r.say("codex", "สาม");
    let pid = r.pid().unwrap();
    // A refused turn: another configuration, and nothing kept from it.
    let _ = r.s.run_turn("codex", "p", "สี่", Policy::ReadOnly);
    assert_ne!(r.pid(), Some(pid));
}

#[test]
fn what_it_read_from_outside_stays_with_it() {
    let mut r = rig();
    r.say("codex", "MOCK_FETCH");
    r.say("codex", "ต่อ");
    let (book, _) = live::peek(&r.s.store_key(), r.s.session_id()).unwrap();
    assert!(book.taint.is_some(), "the page is still in its head");
}

#[test]
fn the_inspector_shows_what_the_running_agent_would_be_sent() {
    let mut r = rig();
    r.say("codex", "เริ่ม");
    let c = r.s.store().conn();
    let other = chorus_core::actor::intern(c, "reviewer", "x").unwrap();
    chorus_core::ledger::append(c, &NewEvent::new(r.s.session_id(), EventKind::Msg, other, "ข่าวใหม่")).unwrap();
    let i = chorus_cli::inspector::inspect(&r.s, 120_000, "", None).unwrap();
    let live = i.live.expect("an agent is waiting");
    assert_eq!(live.agent, "codex");
    assert!(live.text.contains("ข่าวใหม่") && !live.text.contains("เริ่ม"), "{}", live.text);
    assert!(r.pid().is_some(), "looking leaves it alone");
}

#[test]
fn an_automatic_turn_keeps_its_agent_too_and_is_not_running_afterwards() {
    let mut r = rig();
    let chain = [chorus_cli::session::AgentSpec::new("codex", "p")];
    let yes: chorus_cli::session::AutoAsker = Arc::new(|_, _| Permission::Allow);
    r.s.run_auto(&chain, "หนึ่ง", &[], yes.clone()).unwrap();
    assert!(r.pid().is_some());
    assert!(!chorus_acp::turn_running(), "an idle agent is nobody's turn");
    r.s.run_auto(&chain, "สอง", &[], yes).unwrap();
    assert_eq!(r.prompts()[1].1, "สอง");
}

#[test]
fn closing_the_session_ends_its_agent() {
    let r = {
        let mut r = rig();
        r.say("codex", "หนึ่ง");
        r
    };
    let (key, sess) = (r.s.store_key(), r.s.session_id());
    drop(r);
    assert_eq!(live::pid(&key, sess), None);
}
