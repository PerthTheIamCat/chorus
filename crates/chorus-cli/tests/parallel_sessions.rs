//! Several sessions working at once in one process: each can be stopped on
//! its own, none loses another's files, and a shared ledger is never "locked".
//! Its own test binary: the push sink, the running turns and their limit are
//! process-wide.

use chorus_cli::session::{AgentSpec, Permission, Policy, Session};
use chorus_cli::turns;
use chorus_core::agent_control::{self, SubagentStatus};
use chorus_core::Store;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod common;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    turns::set_limit(0);
    g
}

fn bridge(extra: &[&str]) -> Vec<String> {
    let mut b = vec![common::probe_bin().to_string_lossy().into_owned(), "--serve-mock".into()];
    b.extend(extra.iter().map(|s| s.to_string()));
    b
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Every `status` push as `(store, session, status)`.
type Statuses = Arc<Mutex<Vec<(String, i64, String)>>>;

fn statuses() -> Statuses {
    let seen: Statuses = Default::default();
    let sink = seen.clone();
    chorus_cli::set_push_sink(Some(Box::new(move |p: &chorus_cli::Push| {
        if p.kind == "status" {
            sink.lock().unwrap().push((p.store.into(), p.session_id, p.text.into()));
        }
    })));
    seen
}

fn of(seen: &Statuses, store: &str, sess: i64) -> Vec<String> {
    let seen = seen.lock().unwrap();
    seen.iter().filter(|(s, i, _)| s == store && *i == sess).map(|(.., t)| t.clone()).collect()
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    // The ledger is not part of the project's files here.
    std::fs::write(dir.path().join(".gitignore"), "store.db*\n").unwrap();
    (dir, db)
}

fn git_init(dir: &Path) {
    for args in [
        &["init", "--quiet"][..],
        &["add", "-A"],
        &["-c", "user.name=t", "-c", "user.email=t@test.local", "commit", "--quiet", "-m", "start"],
    ] {
        let ok = std::process::Command::new("git").args(args).current_dir(dir).status().unwrap();
        assert!(ok.success(), "git {args:?}");
    }
}

fn relay(mut s: Session, text: &'static str) -> std::thread::JoinHandle<Result<String, String>> {
    std::thread::spawn(move || {
        s.run_relay(&[AgentSpec::new("codex", "openai")], text, Policy::AllowAll)
            .map(|r| r.turn.stop_reason)
            .map_err(|e| format!("{e:#}"))
    })
}

#[test]
fn stopping_one_session_stops_its_children_and_nothing_else() {
    let _g = serial();
    let ((dir_a, db_a), (dir_b, db_b)) = (project(), project());
    git_init(dir_a.path()); // children get worktrees
    let a = Session::create(&db_a, dir_a.path(), "a").unwrap().with_bridge(bridge(&["--sleep-ms", "20000"]));
    let b = Session::create(&db_b, dir_b.path(), "b").unwrap().with_bridge(bridge(&["--sleep-ms", "3000"]));
    // The same id in two projects: only the store tells them apart.
    assert_eq!(a.session_id(), b.session_id());
    let (id, key_a, key_b) = (a.session_id(), a.store_key(), b.store_key());

    let seen = statuses();
    let started = Instant::now();
    let (ta, tb) = (relay(a, "long work"), relay(b, "other work"));
    wait_until("both run", || {
        of(&seen, &key_a, id) == ["running"] && of(&seen, &key_b, id) == ["running"]
    });
    let store = Store::open(&db_a).unwrap();
    let child = agent_control::spawn_agent_with_options(
        store.conn(),
        Some(id),
        "investigator",
        "look around",
        None,
        true,
        dir_a.path().to_str().unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(child.status, SubagentStatus::Running, "{:?}", child.summary);

    assert!(chorus_cli::stop_session(&db_a, id).unwrap());
    let err = ta.join().unwrap().unwrap_err();
    assert!(err.contains(turns::STOPPED), "{err}");
    assert!(started.elapsed() < Duration::from_secs(15), "stopped, not finished");
    let child = agent_control::get_subagent(store.conn(), child.id).unwrap();
    assert_eq!(child.status, SubagentStatus::Cancelled);

    assert_eq!(tb.join().unwrap().as_deref(), Ok("end_turn"), "B was not stopped");
    chorus_cli::set_push_sink(None);
    assert_eq!(of(&seen, &key_b, id), ["running", "idle"]);
    assert_eq!(of(&seen, &key_a, id), ["running", "idle"], "stopped by hand is not a failure");
    assert!(!chorus_cli::stop_session(&db_a, id).unwrap(), "nothing left to stop");
}

#[test]
fn a_stopped_session_can_work_again() {
    let _g = serial();
    let (dir, db) = project();
    let s = Session::create(&db, dir.path(), "s").unwrap().with_bridge(bridge(&["--sleep-ms", "20000"]));
    let (id, key) = (s.session_id(), s.store_key());
    let seen = statuses();
    let t = relay(s, "long work");
    wait_until("runs", || !of(&seen, &key, id).is_empty());
    chorus_cli::stop_session(&db, id).unwrap();
    assert!(t.join().unwrap().is_err());
    chorus_cli::set_push_sink(None);

    let s = Session::open(&db, id).unwrap().with_bridge(bridge(&[]));
    assert_eq!(relay(s, "again").join().unwrap().as_deref(), Ok("end_turn"));
    // "Stop everything" does not stick to the next turn either.
    chorus_cli::cancel_active();
    let s = Session::open(&db, id).unwrap().with_bridge(bridge(&[]));
    assert_eq!(relay(s, "and again").join().unwrap().as_deref(), Ok("end_turn"));
}

/// What the agent said and did before Stop is on disk, so it stays in the
/// thread, and the next agent is told the turn was cut off.
#[test]
fn a_stopped_turn_keeps_what_the_agent_had_done() {
    let _g = serial();
    let (dir, db) = project();
    let s = Session::create(&db, dir.path(), "s").unwrap().with_bridge(bridge(&[]));
    let id = s.session_id();
    let said: Arc<Mutex<String>> = Default::default();
    let sink = said.clone();
    chorus_cli::set_push_sink(Some(Box::new(move |p: &chorus_cli::Push| {
        if p.kind == "tool" {
            sink.lock().unwrap().push_str(p.text);
        }
    })));
    let t = relay(s, "MOCK_HANG");
    wait_until("the tool call", || said.lock().unwrap().contains("Run half"));
    chorus_cli::stop_session(&db, id).unwrap();
    assert!(t.join().unwrap().unwrap_err().contains(turns::STOPPED));
    chorus_cli::set_push_sink(None);

    let texts = body_texts(&db, id);
    let at = |what: &str| texts.iter().position(|t| t.contains(what)).unwrap_or_else(|| panic!("no {what}: {texts:?}"));
    assert!(at("MOCK_HANG") < at("ทำไปแล้วครึ่งหนึ่ง"));
    assert!(at("ทำไปแล้วครึ่งหนึ่ง") < at("Run half"));
    assert_eq!(at("คุณหยุดเทิร์นนี้"), texts.len() - 1, "{texts:?}");
}

/// Stop while the agent waits for a permission answer: the shell closes the
/// card with a No, which must read as "stopped", not as refusing the edits.
#[test]
fn stopping_at_a_permission_question_ends_the_turn_and_keeps_the_files() {
    let _g = serial();
    let (dir, db) = project();
    let mut s = Session::create(&db, dir.path(), "s").unwrap().with_bridge(bridge(&["--rogue", "edited.txt"]));
    let (id, at) = (s.session_id(), db.clone());
    let ask: chorus_cli::session::AutoAsker = Arc::new(move |_: &str, _: &_| {
        chorus_cli::stop_session(&at, id).unwrap();
        Permission::Deny
    });
    let err = s.run_auto(&[AgentSpec::new("codex", "openai")], "edit", &[], ask).map(|_| ()).unwrap_err();
    assert!(format!("{err:#}").contains(turns::STOPPED), "{err:#}");
    assert!(dir.path().join("edited.txt").exists(), "stopping undoes nothing");
}

#[test]
fn refusing_one_session_keeps_the_other_sessions_files() {
    let _g = serial();
    let (dir, db) = project();
    let mut a = Session::create(&db, dir.path(), "a")
        .unwrap()
        .with_bridge(bridge(&["--sleep-ms", "800", "--rogue", "from-a.txt"]));
    let b = Session::create(&db, dir.path(), "b").unwrap().with_bridge(bridge(&["--rogue", "from-b.txt"]));
    let (key, id_a, id_b) = (a.store_key(), a.session_id(), b.session_id());

    let seen = statuses();
    let ta = std::thread::spawn(move || {
        a.run_turn_decide("codex", "openai", "edit", &mut |_| Permission::Deny).map(|_| ())
    });
    wait_until("a runs", || of(&seen, &key, id_a) == ["running"]);
    let tb = relay(b, "edit too");
    wait_until("b waits", || of(&seen, &key, id_b) == ["queued"]);
    assert!(
        Session::open(&db, id_b).unwrap().restore_to("").is_err(),
        "files are not rolled back under a working agent"
    );

    assert!(ta.join().unwrap().is_err(), "a refused edit fails the turn");
    assert_eq!(tb.join().unwrap().as_deref(), Ok("end_turn"));
    chorus_cli::set_push_sink(None);
    assert!(!dir.path().join("from-a.txt").exists(), "undone");
    assert!(dir.path().join("from-b.txt").exists(), "b's work survives");
}

/// A read-only turn needs Seatbelt (CLAUDE.md 7.22).
#[cfg(target_os = "macos")]
#[test]
fn a_read_only_turn_runs_beside_a_writer_and_leaves_its_files_alone() {
    let _g = serial();
    let (dir, db) = project();
    let writer = Session::create(&db, dir.path(), "w")
        .unwrap()
        .with_bridge(bridge(&["--sleep-ms", "600", "--rogue", "from-writer.txt"]));
    let mut reader =
        Session::create(&db, dir.path(), "r").unwrap().with_bridge(bridge(&["--sleep-ms", "1800"]));
    let (key, id_w, id_r) = (writer.store_key(), writer.session_id(), reader.session_id());
    let seen = statuses();
    let tr = std::thread::spawn(move || {
        reader.run_turn("codex", "openai", "read", Policy::ReadOnly).map(|_| ()).map_err(|e| format!("{e:#}"))
    });
    wait_until("the reader runs", || of(&seen, &key, id_r) == ["running"]);
    assert_eq!(relay(writer, "write").join().unwrap().as_deref(), Ok("end_turn"));
    tr.join().unwrap().unwrap();
    chorus_cli::set_push_sink(None);
    assert_eq!(of(&seen, &key, id_w), ["running", "idle"], "no waiting for a reader");
    assert!(dir.path().join("from-writer.txt").exists());
}

#[test]
fn a_waiting_turn_can_be_stopped_and_never_starts() {
    let _g = serial();
    turns::set_limit(1);
    let ((dir_a, db_a), (dir_b, db_b)) = (project(), project());
    let a = Session::create(&db_a, dir_a.path(), "a").unwrap().with_bridge(bridge(&["--sleep-ms", "1500"]));
    let b = Session::create(&db_b, dir_b.path(), "b").unwrap().with_bridge(bridge(&[]));
    let (id, key_a, key_b) = (a.session_id(), a.store_key(), b.store_key());
    let seen = statuses();
    let ta = relay(a, "first");
    wait_until("a runs", || of(&seen, &key_a, id) == ["running"]);
    let tb = relay(b, "second");
    wait_until("b waits", || of(&seen, &key_b, id) == ["queued"]);
    assert!(chorus_cli::stop_session(&db_b, id).unwrap());
    assert!(tb.join().unwrap().unwrap_err().contains(turns::STOPPED));
    assert_eq!(ta.join().unwrap().as_deref(), Ok("end_turn"));
    chorus_cli::set_push_sink(None);
    assert_eq!(of(&seen, &key_b, id), ["queued", "idle"]);
    turns::set_limit(0);
}

#[test]
fn turns_sharing_a_ledger_do_not_lock_each_other_out() {
    let _g = serial();
    let (_dir, db) = project();
    let folders: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let sessions: Vec<Session> = folders
        .iter()
        .map(|f| Session::create(&db, f.path(), "s").unwrap().with_bridge(bridge(&[])))
        .collect();
    let run = |mut s: Session| {
        std::thread::spawn(move || {
            for _ in 0..4 {
                s.run_turn("codex", "openai", "work", Policy::AllowAll).map_err(|e| format!("{e:#}"))?;
            }
            Ok::<_, String>(())
        })
    };
    let turns: Vec<_> = sessions.into_iter().map(run).collect();
    for t in turns {
        assert_eq!(t.join().unwrap(), Ok(()));
    }
}

#[test]
fn stopping_an_unknown_store_creates_nothing() {
    let missing = Path::new("/nonexistent/chorus/store.db");
    assert!(chorus_cli::stop_session(missing, 1).is_err());
}

// ---- a session's own copy --------------------------------------------------

/// Points the copies at a throw-away directory for as long as it lives. The
/// tests in this file run one at a time (`serial`).
struct Trees(#[allow(dead_code)] tempfile::TempDir);

fn trees() -> Trees {
    let d = tempfile::tempdir().unwrap();
    std::env::set_var("CHORUS_WORKTREES_DIR", d.path());
    Trees(d)
}

impl Drop for Trees {
    fn drop(&mut self) {
        std::env::remove_var("CHORUS_WORKTREES_DIR");
    }
}

fn body_texts(db: &Path, sess: i64) -> Vec<String> {
    let store = Store::open(db).unwrap();
    let c = store.conn();
    let h = chorus_core::ledger::history(c, sess, 100).unwrap();
    h.iter().map(|e| chorus_core::ledger::body(c, e).unwrap()).collect()
}

#[test]
fn a_second_session_works_at_once_in_its_own_copy_and_merges_back() {
    let _g = serial();
    let _t = trees();
    let (dir, db) = project();
    let top = dir.path().canonicalize().unwrap();
    std::fs::write(top.join("a.txt"), "one\n").unwrap();
    git_init(&top);
    std::fs::write(top.join("draft.txt"), "not committed\n").unwrap();

    let quiet = Session::create_beside(&db, &top, "nobody else here").unwrap();
    assert_eq!((quiet.cwd(), quiet.copy_of()), (top.as_path(), None));
    drop(quiet);

    let seen = statuses();
    let a = Session::create(&db, &top, "a").unwrap().with_bridge(bridge(&["--sleep-ms", "3000"]));
    let (id_a, key) = (a.session_id(), a.store_key());
    let ta = relay(a, "long work");
    wait_until("a runs", || of(&seen, &key, id_a) == ["running"]);

    let mut b = Session::create_beside(&db, &top, "b").unwrap().with_bridge(bridge(&["--rogue", "from-b.txt"]));
    let id_b = b.session_id();
    assert_eq!(b.copy_of(), Some(top.as_path()));
    assert_eq!(std::fs::read_to_string(b.cwd().join("draft.txt")).unwrap(), "not committed\n");
    // The project's own folders are not among the ones a copy may change.
    b.set_project_folders(&[top.clone(), dir.path().to_path_buf()]);
    assert!(b.project_folders().is_empty());

    b.run_relay(&[AgentSpec::new("codex", "openai")], "quick work", Policy::AllowAll).unwrap();
    assert!(!ta.is_finished(), "b did not wait for a");
    assert_eq!(of(&seen, &key, id_b), ["running", "idle"], "and was never queued");
    assert!(b.cwd().join("from-b.txt").exists() && !top.join("from-b.txt").exists());

    let busy = b.merge_copy().unwrap_err().to_string();
    assert!(busy.contains("กำลังแก้ไฟล์"), "{busy}");
    ta.join().unwrap().unwrap();
    chorus_cli::set_push_sink(None);

    let err = chorus_cli::session::delete_session(&db, id_b, false).unwrap_err().to_string();
    assert!(err.contains("from-b.txt"), "{err}");
    let chorus_core::session_copy::Merge::Merged(files) = b.merge_copy().unwrap() else { panic!("merges") };
    assert_eq!(files, ["from-b.txt"]);
    assert!(top.join("from-b.txt").exists());
    assert!(body_texts(&db, id_b).iter().any(|t| t.contains("รวมงานจากสำเนาเข้าโปรเจกต์แล้ว: from-b.txt")));

    let rows = chorus_cli::session::list_sessions(&db).unwrap();
    assert!(rows.iter().all(|r| r.copy == (r.id == id_b)));

    // Merged: nothing is lost, so it goes without asking, copy and all.
    let cwd = b.cwd().to_path_buf();
    drop(b);
    chorus_cli::session::delete_session(&db, id_b, false).unwrap();
    assert!(!cwd.exists());
}

#[test]
fn a_rewound_chat_keeps_the_copy_until_the_last_of_them_goes() {
    let _g = serial();
    let _t = trees();
    let (dir, db) = project();
    git_init(dir.path());
    let copy = chorus_core::session_copy::create(dir.path(), &chorus_core::worktrees::default_worktrees_dir())
        .unwrap()
        .unwrap();
    let mut s = Session::create(&db, &copy.cwd, "s").unwrap().with_bridge(bridge(&["--rogue", "work.txt"]));
    s.run_relay(&[AgentSpec::new("codex", "openai")], "work", Policy::AllowAll).unwrap();
    let id = s.session_id();
    let seq = chorus_core::ledger::history(s.store().conn(), id, 100).unwrap()[0].seq;
    let fork = s.rewind_before(seq, false, true).unwrap().session_id;
    drop(s);

    use chorus_cli::session::{delete_session, unmerged_files};
    assert!(unmerged_files(&db, fork).unwrap().is_empty(), "the other session still has them");
    delete_session(&db, fork, false).unwrap();
    assert!(copy.cwd.exists());
    assert_eq!(unmerged_files(&db, id).unwrap(), ["work.txt"]);
    assert!(delete_session(&db, id, false).is_err());
    delete_session(&db, id, true).unwrap();
    assert!(!copy.root.exists());
}

#[test]
fn a_session_whose_copy_is_gone_says_so_and_does_not_bring_it_back() {
    let _g = serial();
    let _t = trees();
    let (dir, db) = project();
    git_init(dir.path());
    let copy = chorus_core::session_copy::create(dir.path(), &chorus_core::worktrees::default_worktrees_dir())
        .unwrap()
        .unwrap();
    let id = Session::create(&db, &copy.cwd, "s").unwrap().session_id();
    chorus_core::session_copy::remove(&copy.cwd).unwrap();
    let mut s = Session::open(&db, id).unwrap().with_bridge(bridge(&[]));
    let err = s.run_relay(&[AgentSpec::new("codex", "openai")], "x", Policy::AllowAll).err().unwrap();
    assert!(format!("{err:#}").contains("ไม่เจอโฟลเดอร์"), "{err:#}");
    assert!(!copy.cwd.exists());
}

#[test]
fn without_git_a_second_session_waits_in_the_folder() {
    let _g = serial();
    let _t = trees();
    let (dir, db) = project();
    let seen = statuses();
    let a = Session::create(&db, dir.path(), "a").unwrap().with_bridge(bridge(&["--sleep-ms", "1500"]));
    let (id, key) = (a.session_id(), a.store_key());
    let t = relay(a, "work");
    wait_until("runs", || !of(&seen, &key, id).is_empty());
    let mut b = Session::create_beside(&db, dir.path(), "b").unwrap().with_bridge(bridge(&[]));
    assert_eq!(b.copy_of(), None);
    b.run_relay(&[AgentSpec::new("codex", "openai")], "next", Policy::AllowAll).unwrap();
    t.join().unwrap().unwrap();
    chorus_cli::set_push_sink(None);
    assert_eq!(of(&seen, &key, b.session_id())[..2], ["queued", "running"]);
}
