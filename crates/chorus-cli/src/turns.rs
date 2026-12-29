//! Which turns are running in this process, and which may start.
//!
//! Several sessions can work at once, but not carelessly:
//!
//! - one session runs one turn at a time;
//! - one folder has one writing turn at a time. Sessions in a folder share its
//!   shadow repo, so undoing a refused turn (`revert_if_touched`) would undo
//!   the other session's edits with it;
//! - at most [`set_limit`] turns run together, because every bridge is a node
//!   process worth 150–300 MB.
//!
//! A turn that may not start yet waits its turn; Stop ends the wait. Turns
//! nested in another (a compare lane, a relay hop) and orchestra children run
//! under the scope of the turn that started them and are not counted here:
//! children have worktrees and caps of their own.
//!
//! In memory only, and only for this process: a second process (the CLI next
//! to the app) is not seen.

use chorus_acp::scope;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// The error text of a turn the person stopped (the shell knows it).
pub const STOPPED: &str = "หยุดโดยผู้ใช้";

type Key = (String, i64);

#[derive(Debug, Clone)]
struct Entry {
    tag: i64,
    key: Key,
    /// Canonical folders this turn writes to; empty for a read-only turn.
    writes: Vec<PathBuf>,
    /// Sessions whose turns ran nested in this one (compare lanes).
    nested: Vec<Key>,
}

#[derive(Default)]
struct State {
    running: Vec<Entry>,
    /// First come, first served.
    waiting: Vec<Entry>,
    /// 0 = no limit.
    limit: usize,
    clock: u64,
    /// Folder → (clock, tag) of the latest turn admitted to write there.
    last_write: Vec<(PathBuf, u64, i64)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static CHANGED: Condvar = Condvar::new();

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut s = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(s.get_or_insert_with(State::default))
}

/// Same folder, or one inside the other: a restore of the outer one reaches
/// the inner one's files.
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn conflicts(a: &Entry, b: &Entry) -> bool {
    a.key == b.key || a.writes.iter().any(|x| b.writes.iter().any(|y| overlaps(x, y)))
}

/// Whether waiting turn `tag` may start. Walks the queue in order, so a turn
/// never overtakes an earlier one it conflicts with, and one stuck behind a
/// busy folder does not hold up turns elsewhere.
fn may_start(s: &State, tag: i64) -> bool {
    let mut busy: Vec<&Entry> = s.running.iter().collect();
    let mut blocked: Vec<&Entry> = Vec::new();
    for e in &s.waiting {
        if s.limit != 0 && busy.len() >= s.limit {
            return false;
        }
        let free = !busy.iter().chain(&blocked).any(|o| conflicts(e, o));
        if e.tag == tag {
            return free;
        }
        if free {
            busy.push(e);
        } else {
            blocked.push(e);
        }
    }
    false
}

/// Held for as long as a turn runs. Not `Send`: the scope is this thread's.
#[must_use = "the turn is over when the lease is dropped"]
pub struct Lease {
    tag: Option<i64>,
    _scope: Option<scope::Guard>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(tag) = self.tag {
            with(|s| {
                s.running.retain(|e| e.tag != tag);
                s.waiting.retain(|e| e.tag != tag);
            });
            CHANGED.notify_all();
        }
    }
}

fn canonical(folders: &[PathBuf]) -> Vec<PathBuf> {
    folders.iter().map(|f| f.canonicalize().unwrap_or_else(|_| f.clone())).collect()
}

/// Start a turn of `(store, sess)` on this thread, waiting until it may run.
/// `writes`: the folders it may change (none for a read-only turn).
/// `on_wait` is called once if it has to wait.
pub fn begin(
    store: &str,
    sess: i64,
    writes: &[PathBuf],
    on_wait: impl FnOnce(),
) -> anyhow::Result<Lease> {
    let key = (store.to_string(), sess);
    if let Some(outer) = scope::current() {
        with(|s| {
            if let Some(e) = s.running.iter_mut().find(|e| e.tag == outer) {
                if e.key != key && !e.nested.contains(&key) {
                    e.nested.push(key);
                }
            }
        });
        return Ok(Lease { tag: None, _scope: None });
    }
    let tag = scope::new_tag();
    let lease = Lease { tag: Some(tag), _scope: Some(scope::cancel_scope(tag)) };
    let entry = Entry { tag, key, writes: canonical(writes), nested: Vec::new() };
    with(|s| s.waiting.push(entry));
    let mut on_wait = Some(on_wait);
    loop {
        // `lease` cleans up on every way out of here.
        anyhow::ensure!(!chorus_acp::was_cancelled(), STOPPED);
        if with(|s| admit(s, tag)) {
            // Others behind us may be free to go as well.
            CHANGED.notify_all();
            return Ok(lease);
        }
        if let Some(f) = on_wait.take() {
            f();
            continue;
        }
        let guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
        // The timeout is what notices a Stop that names no turn here
        // (`cancel_active`).
        let _ = CHANGED.wait_timeout(guard, Duration::from_millis(200));
    }
}

fn admit(s: &mut State, tag: i64) -> bool {
    if !may_start(s, tag) {
        return false;
    }
    let Some(i) = s.waiting.iter().position(|e| e.tag == tag) else {
        return false;
    };
    let e = s.waiting.remove(i);
    s.clock += 1;
    let clock = s.clock;
    for f in &e.writes {
        s.last_write.retain(|(p, ..)| p != f);
        s.last_write.push((f.clone(), clock, tag));
    }
    s.running.push(e);
    true
}

/// Stop the turn `(store, sess)` is running or waiting to run, and nothing
/// else. Returns the sessions whose children should stop with it, `None` when
/// there was no such turn.
pub fn stop(store: &str, sess: i64) -> Option<Vec<i64>> {
    let hit: Vec<(i64, Vec<i64>)> = with(|s| {
        s.running
            .iter()
            .chain(&s.waiting)
            .filter(|e| e.key.0 == store && e.key.1 == sess)
            .map(|e| (e.tag, e.nested.iter().map(|k| k.1).collect()))
            .collect()
    });
    if hit.is_empty() {
        return None;
    }
    let mut sessions = Vec::new();
    for (tag, nested) in hit {
        chorus_acp::cancel_tag(tag);
        sessions.extend(nested);
    }
    CHANGED.notify_all();
    Some(sessions)
}

/// Sessions of this store with a turn running or waiting to run.
pub fn sessions_in(store: &str) -> Vec<i64> {
    with(|s| {
        s.running
            .iter()
            .chain(&s.waiting)
            .filter(|e| e.key.0 == store)
            .map(|e| e.key.1)
            .collect()
    })
}

/// Whether a turn writes in `folder`, or waits to.
pub fn folder_busy(folder: &Path) -> bool {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    with(|s| {
        s.running
            .iter()
            .chain(&s.waiting)
            .any(|e| e.writes.iter().any(|w| overlaps(w, &folder)))
    })
}

/// How many turns may run together; 0 = no limit.
pub fn set_limit(n: usize) {
    with(|s| s.limit = n);
    CHANGED.notify_all();
}

pub fn limit() -> usize {
    with(|s| s.limit)
}

/// What this machine's memory carries comfortably.
pub fn default_limit() -> usize {
    limit_for(memory_bytes())
}

fn limit_for(bytes: Option<u64>) -> usize {
    match bytes.map(|b| b >> 30) {
        Some(gb) if gb > 16 => 6,
        Some(gb) if gb > 8 => 4,
        _ => 2,
    }
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> Option<u64> {
    extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            old: *mut std::ffi::c_void,
            old_len: *mut usize,
            new: *mut std::ffi::c_void,
            new_len: usize,
        ) -> i32;
    }
    let (mut v, mut len) = (0u64, std::mem::size_of::<u64>());
    let rc = unsafe {
        sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut v as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(v)
}

#[cfg(not(target_os = "macos"))]
fn memory_bytes() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = info.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Watches a folder for writes by *other* turns. A read-only turn checks the
/// tree afterwards and puts back what changed; when someone else was allowed
/// to write there meanwhile, what changed is theirs.
pub struct Watch {
    folder: PathBuf,
    own: Option<i64>,
    clock: u64,
    busy: bool,
}

pub fn watch(folder: &Path) -> Watch {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let own = scope::current();
    with(|s| Watch {
        busy: s
            .running
            .iter()
            .any(|e| Some(e.tag) != own && e.writes.iter().any(|w| overlaps(w, &folder))),
        clock: s.clock,
        own,
        folder,
    })
}

impl Watch {
    pub fn others_wrote(&self) -> bool {
        self.busy
            || with(|s| {
                s.last_write.iter().any(|(f, at, tag)| {
                    *at > self.clock && Some(*tag) != self.own && overlaps(f, &self.folder)
                })
            })
    }
}

/// Hold `folders` for a change made outside any turn (rewind, restore, reject
/// a hunk, bring a copy's work back). Fails at once when a turn is writing there: the person is looking
/// at the button, and rolling files back under an agent would lose its work.
pub fn hold(store: &str, sess: i64, folders: &[&Path]) -> anyhow::Result<Lease> {
    if scope::current().is_some() {
        return Ok(Lease { tag: None, _scope: None });
    }
    let tag = scope::new_tag();
    let entry = Entry {
        tag,
        key: (store.to_string(), sess),
        writes: canonical(&folders.iter().map(|f| f.to_path_buf()).collect::<Vec<_>>()),
        nested: Vec::new(),
    };
    with(|s| {
        anyhow::ensure!(
            !s.running.iter().any(|o| conflicts(&entry, o)),
            "มีงานอื่นกำลังแก้ไฟล์ในโฟลเดอร์นี้ รอให้เสร็จหรือหยุดงานนั้นก่อน"
        );
        s.clock += 1;
        let clock = s.clock;
        for f in &entry.writes {
            s.last_write.retain(|(p, ..)| p != f);
            s.last_write.push((f.clone(), clock, tag));
        }
        s.running.push(entry);
        Ok(())
    })?;
    Ok(Lease { tag: Some(tag), _scope: Some(scope::cancel_scope(tag)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(tag: i64, sess: i64, writes: &[&str]) -> Entry {
        Entry {
            tag,
            key: ("db".into(), sess),
            writes: writes.iter().map(PathBuf::from).collect(),
            nested: Vec::new(),
        }
    }

    #[test]
    fn one_writer_per_folder_and_nobody_overtakes() {
        let s = State {
            running: vec![e(1, 1, &["/w/app"])],
            waiting: vec![e(2, 2, &["/w"]), e(3, 3, &["/w/app/sub"]), e(4, 4, &["/w-other"]), e(5, 5, &[])],
            ..Default::default()
        };
        assert!(!may_start(&s, 2), "the outer folder contains a busy one");
        assert!(!may_start(&s, 3));
        assert!(may_start(&s, 4), "another folder is not held up");
        assert!(may_start(&s, 5), "a reader needs no folder");

        // The folder frees up: the first in line gets it, not the second.
        let s = State { running: vec![], ..s };
        assert!(may_start(&s, 2));
        assert!(!may_start(&s, 3));
    }

    #[test]
    fn one_turn_per_session_and_a_shared_limit() {
        let s = State {
            running: vec![e(1, 1, &[])],
            waiting: vec![e(2, 1, &[]), e(3, 3, &[]), e(4, 4, &[])],
            limit: 2,
            ..Default::default()
        };
        assert!(!may_start(&s, 2), "same session");
        assert!(may_start(&s, 3));
        assert!(!may_start(&s, 4), "the limit counts the one ahead");
    }

    #[test]
    fn the_limit_follows_memory() {
        assert_eq!(limit_for(Some(8 << 30)), 2);
        assert_eq!(limit_for(Some(16 << 30)), 4);
        assert_eq!(limit_for(Some(36 << 30)), 6);
        assert_eq!(limit_for(None), 2);
        assert!(memory_bytes().is_some());
    }
}
