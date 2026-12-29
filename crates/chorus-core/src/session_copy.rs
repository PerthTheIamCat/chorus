//! A session's own copy of the project, and bringing its work back.
//!
//! One folder has one writing session at a time. A session started while the
//! folder is busy works in a git worktree that begins as an exact picture of
//! the folder — uncommitted work included — and is merged back when the
//! person says so.
//!
//! Merging compares three pictures: the copy when it started (*base*), the
//! project now, and the copy now. The pictures are commits nobody sees, made
//! with a throw-away index, so neither side's own index, branch or HEAD moves
//! and nothing has to be committed first. The result lands in the project as
//! ordinary uncommitted edits, all of it or none.
//!
//! What a copy is, is written beside its git metadata (`<gitdir>/chorus-origin`,
//! `refs/worktree/chorus-base`): outside every folder an agent may write, and
//! gone together with the worktree.

use crate::{ChorusError, Result};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ORIGIN: &str = "chorus-origin";
const CONFLICTS: &str = "chorus-conflicts";
const BASE_REF: &str = "refs/worktree/chorus-base";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCopy {
    /// Top of the worktree.
    pub root: PathBuf,
    /// The directory in it that stands for the project folder.
    pub cwd: PathBuf,
}

/// What the copy has that the project does not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub files: Vec<String>,
    /// New files that look like secrets: never carried over, so they are lost
    /// with the copy.
    pub left_out: Vec<String>,
    /// Files still holding conflict markers from [`bring_conflicts`].
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    Nothing,
    Merged(Vec<String>),
    /// Both sides changed these; the project was not touched.
    Conflict(Vec<String>),
}

fn invalid(m: impl Into<String>) -> ChorusError {
    ChorusError::Invalid(m.into())
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Git as plumbing: the user's hooks do not run for our pictures.
fn command(dir: &Path, index: Option<&Path>, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "core.hooksPath=/dev/null"]).args(args).current_dir(dir);
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    for (k, v) in [
        ("GIT_AUTHOR_NAME", "Chorus"),
        ("GIT_AUTHOR_EMAIL", "chorus@localhost"),
        ("GIT_COMMITTER_NAME", "Chorus"),
        ("GIT_COMMITTER_EMAIL", "chorus@localhost"),
    ] {
        c.env(k, v);
    }
    c
}

fn run(mut c: Command, stdin: Option<&[u8]>) -> Result<std::process::Output> {
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn()?;
    // Fed from its own thread: git may fill its output pipe before it has
    // read everything.
    let feed = stdin.map(|b| (child.stdin.take().expect("piped stdin"), b.to_vec()));
    let feeder = feed.map(|(mut pipe, bytes)| std::thread::spawn(move || pipe.write_all(&bytes)));
    let out = child.wait_with_output()?;
    if let Some(f) = feeder {
        let _ = f.join();
    }
    Ok(out)
}

fn git_bytes(dir: &Path, index: Option<&Path>, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
    let out = run(command(dir, index, args), stdin)?;
    if !out.status.success() {
        return Err(invalid(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes(dir, None, args, None)?).trim_end_matches('\n').to_string())
}

fn names(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
}

fn top_of(dir: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?))
}

fn git_dir(dir: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", "--git-dir"])?))
}

/// Make a copy of `folder` as it is now. `None` when git cannot: not a
/// repository, or one without a first commit.
pub fn create(folder: &Path, worktrees_dir: &Path) -> Result<Option<SessionCopy>> {
    let folder = canonical(folder);
    let Ok(top) = top_of(&folder) else { return Ok(None) };
    if git(&top, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Ok(None);
    }
    let prefix = git(&folder, &["rev-parse", "--show-prefix"])?;
    let info = crate::worktrees::create_compare_worktree(&top, "session", worktrees_dir)?;
    let root = PathBuf::from(&info.path);
    let set_up = || -> Result<SessionCopy> {
        let cwd = root.join(&prefix);
        // The folder may hold nothing git knows about yet.
        std::fs::create_dir_all(&cwd)?;
        let picture = snapshot(&root, None)?.commit;
        git(&root, &["update-ref", BASE_REF, &picture])?;
        std::fs::write(git_dir(&root)?.join(ORIGIN), format!("{}\n{}\n", folder.display(), info.branch))?;
        Ok(SessionCopy { root: canonical(&root), cwd: canonical(&cwd) })
    };
    set_up().map(Some).inspect_err(|_| {
        let _ = crate::worktrees::remove_worktree(&top, &root, Some(&info.branch));
    })
}

/// The checkout `dir` is in and its git directory, read without running git
/// (every session row asks).
fn checkout(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let dir = dir.canonicalize().ok()?;
    let top = dir.ancestors().find(|d| d.join(".git").exists())?;
    let entry = top.join(".git");
    if entry.is_dir() {
        return Some((top.to_path_buf(), entry));
    }
    let text = std::fs::read_to_string(&entry).ok()?;
    let to = top.join(text.strip_prefix("gitdir: ")?.trim_end());
    Some((top.to_path_buf(), to.canonicalize().ok()?))
}

fn common_dir(git_dir: &Path) -> Option<PathBuf> {
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(rel) => git_dir.join(rel.trim_end()).canonicalize().ok(),
        Err(_) => git_dir.canonicalize().ok(),
    }
}

fn read_origin(cwd: &Path) -> Option<(PathBuf, String)> {
    let (_, dir) = checkout(cwd)?;
    let text = std::fs::read_to_string(dir.join(ORIGIN)).ok()?;
    let (folder, branch) = text.trim_end().split_once('\n')?;
    Some((PathBuf::from(folder), branch.to_string()))
}

/// The project folder `cwd` is a copy of. `None` for anything else — also for
/// a directory that only claims to be one: the claim has to sit inside the
/// project's own git directory, because a copy inherits the project's trust,
/// tools and secrets.
pub fn origin(cwd: &Path) -> Option<PathBuf> {
    let (folder, _) = read_origin(cwd)?;
    let (_, own) = checkout(cwd)?;
    let (_, theirs) = checkout(&folder)?;
    let common = common_dir(&theirs)?;
    (own.parent() == Some(common.join("worktrees").as_path())).then_some(folder)
}

struct Snapshot {
    commit: String,
    left_out: Vec<String>,
}

/// Chorus puts these into every folder an agent works in.
fn is_ours(top: &Path, rel: &str) -> bool {
    use crate::projector::{drift, drift_raw, AgentFile, Drift};
    if rel.split('/').any(|c| c == ".chorus") {
        return true;
    }
    if !AgentFile::is_projected(rel) {
        return false;
    }
    let text = std::fs::read_to_string(top.join(rel)).ok();
    matches!(drift(text.as_deref()), Drift::Untouched) || matches!(drift_raw(text.as_deref()), Drift::Untouched)
}

/// A commit holding `top`'s files as they are on disk. The checkout's own
/// index is only read.
fn snapshot(top: &Path, parent: Option<&str>) -> Result<Snapshot> {
    let tmp = std::env::temp_dir().join(format!("chorus-index-{}-{}", std::process::id(), unique()));
    let _gone = RemoveOnDrop(tmp.clone());
    let real = PathBuf::from(git(top, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?);
    if real.exists() {
        std::fs::copy(&real, &tmp)?;
    }
    let ix = Some(tmp.as_path());
    git_bytes(top, ix, &["add", "-u"], None)?;
    let mut left_out = Vec::new();
    let mut add = Vec::new();
    for rel in names(&git_bytes(top, ix, &["ls-files", "-o", "--exclude-standard", "-z"], None)?) {
        // A trailing slash is another repository inside this one.
        if rel.ends_with('/') || is_ours(top, &rel) {
            continue;
        }
        if crate::gitflow::is_secret_path(&rel) {
            left_out.push(rel);
            continue;
        }
        add.extend_from_slice(rel.as_bytes());
        add.push(0);
    }
    if !add.is_empty() {
        git_bytes(top, ix, &["update-index", "--add", "-z", "--stdin"], Some(&add))?;
    }
    let tree = git_bytes(top, ix, &["write-tree"], None)?;
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    Ok(Snapshot { commit: commit(top, &tree, parent)?, left_out })
}

fn commit(top: &Path, tree: &str, parent: Option<&str>) -> Result<String> {
    let mut args = vec!["commit-tree", "--no-gpg-sign", tree, "-m", "chorus session copy"];
    if let Some(p) = parent {
        args.extend(["-p", p]);
    }
    git(top, &args)
}

fn unique() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct RemoveOnDrop(PathBuf);
impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

fn changed(top: &Path, from: &str, to: &str) -> Result<Vec<String>> {
    Ok(names(&git_bytes(top, None, &["diff-tree", "-r", "--no-renames", "--name-only", "-z", from, to], None)?))
}

/// Change the files of `top` from picture `from` to picture `to`. Git checks
/// the whole patch against what is on disk before it writes anything.
fn apply(top: &Path, from: &str, to: &str) -> Result<()> {
    let patch = git_bytes(
        top,
        None,
        &[
            "diff-tree", "-r", "-p", "--binary", "--full-index", "--no-renames", "--no-ext-diff",
            "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", from, to,
        ],
        None,
    )?;
    if !patch.is_empty() {
        git_bytes(top, None, &["apply", "--whitespace=nowarn", "-p1", "-"], Some(&patch))?;
    }
    Ok(())
}

fn has_markers(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| {
        b.split(|c| *c == b'\n').any(|l| l.starts_with(b"<<<<<<< ") || l.starts_with(b">>>>>>> "))
    })
}

struct Sides {
    copy: PathBuf,
    project: PathBuf,
    base: String,
}

fn sides(cwd: &Path) -> Result<Sides> {
    let folder = origin(cwd).ok_or_else(|| invalid("session นี้ไม่ได้ทำงานในสำเนาแยก หรือไม่เจอโปรเจกต์ต้นทางแล้ว"))?;
    let copy = top_of(cwd)?;
    let base = git(&copy, &["rev-parse", "--verify", BASE_REF])?;
    Ok(Sides { project: top_of(&folder)?, copy, base })
}

fn open_conflicts(copy: &Path) -> Result<Vec<String>> {
    let listed = std::fs::read(git_dir(copy)?.join(CONFLICTS)).unwrap_or_default();
    Ok(names(&listed).into_iter().filter(|f| has_markers(&copy.join(f))).collect())
}

pub fn status(cwd: &Path) -> Result<Status> {
    let s = sides(cwd)?;
    let now = snapshot(&s.copy, Some(&s.base))?;
    Ok(Status {
        files: changed(&s.copy, &s.base, &now.commit)?,
        left_out: now.left_out,
        conflicts: open_conflicts(&s.copy)?,
    })
}

/// Both sides as they are now, and what they make together.
struct Meeting {
    mine: String,
    theirs: String,
    /// The combined files; conflicted ones carry markers.
    tree: String,
    conflicts: Vec<String>,
}

fn meet(s: &Sides) -> Result<Meeting> {
    let mine = snapshot(&s.project, Some(&s.base))?.commit;
    let theirs = snapshot(&s.copy, Some(&s.base))?.commit;
    // Both have `base` as their only parent, so that is what git compares to.
    let args = ["merge-tree", "--write-tree", "-z", "--name-only", "--no-messages", &mine, &theirs];
    let out = run(command(&s.project, None, &args), None)?;
    // 1 = conflicts; anything above is a failure.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Err(invalid(format!("git merge-tree: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let mut list = names(&out.stdout).into_iter();
    let tree = list.next().ok_or_else(|| invalid("git merge-tree said nothing"))?;
    let conflicts: Vec<String> = list.collect();
    if out.status.code() == Some(1) && conflicts.is_empty() {
        return Err(invalid("git merge-tree reported a conflict without a file"));
    }
    Ok(Meeting { mine, theirs, tree, conflicts })
}

/// Bring the copy's work into the project. The caller holds both folders. The
/// copy catches up with the project at the same time, so the session can go on
/// and merge again later.
pub fn merge(cwd: &Path) -> Result<Merge> {
    let s = sides(cwd)?;
    let open = open_conflicts(&s.copy)?;
    if !open.is_empty() {
        return Err(invalid(format!("ยังมีจุดที่ชนกันค้างอยู่ในสำเนา: {}", open.join(", "))));
    }
    let m = meet(&s)?;
    if changed(&s.copy, &s.base, &m.theirs)?.is_empty() {
        return Ok(Merge::Nothing);
    }
    if !m.conflicts.is_empty() {
        return Ok(Merge::Conflict(m.conflicts));
    }
    let both = commit(&s.project, &m.tree, None)?;
    let files = changed(&s.project, &m.mine, &both)?;
    apply(&s.project, &m.mine, &both)?;
    // From here on the work is in the project. A copy that could not catch up
    // keeps its old base, and the same edits merge again as "already there".
    if apply(&s.copy, &m.theirs, &both).is_ok() {
        git(&s.copy, &["update-ref", BASE_REF, &both])?;
        let _ = std::fs::remove_file(git_dir(&s.copy)?.join(CONFLICTS));
    }
    Ok(Merge::Merged(files))
}

/// Put the project's side of a conflict into the copy, with markers where both
/// changed the same lines, so it is settled there and not in the project.
/// Returns the files to look at; empty when nothing conflicts any more.
pub fn bring_conflicts(cwd: &Path) -> Result<Vec<String>> {
    let s = sides(cwd)?;
    let open = open_conflicts(&s.copy)?;
    if !open.is_empty() {
        return Ok(open);
    }
    let m = meet(&s)?;
    if m.conflicts.is_empty() {
        return Ok(Vec::new());
    }
    let both = commit(&s.copy, &m.tree, None)?;
    apply(&s.copy, &m.theirs, &both)?;
    // The project's side is in the copy now; measure from there.
    git(&s.copy, &["update-ref", BASE_REF, &m.mine])?;
    std::fs::write(git_dir(&s.copy)?.join(CONFLICTS), m.conflicts.join("\0"))?;
    Ok(m.conflicts)
}

/// Delete the copy and its branch. Refuses anything Chorus did not make.
pub fn remove(cwd: &Path) -> Result<()> {
    let (_, branch) = read_origin(cwd).ok_or_else(|| invalid("not a session copy"))?;
    let (top, dir) = checkout(cwd).ok_or_else(|| invalid("not a session copy"))?;
    let common = common_dir(&dir).ok_or_else(|| invalid("no git directory"))?;
    let path = top.to_string_lossy().into_owned();
    git(&common, &["worktree", "remove", "--force", &path])?;
    if branch.starts_with("chorus/") {
        let _ = git(&common, &["branch", "-D", &branch]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Repo {
        _dir: tempfile::TempDir,
        top: PathBuf,
        trees: PathBuf,
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
        git(dir, args).unwrap()
    }

    fn repo() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path());
        let top = root.join("app");
        fs::create_dir_all(top.join("sub")).unwrap();
        sh(&top, &["init", "-q", "-b", "main"]);
        fs::write(top.join("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
        fs::write(top.join("sub/s.txt"), "s\n").unwrap();
        fs::write(top.join(".gitignore"), "node_modules\n").unwrap();
        sh(&top, &["add", "."]);
        sh(&top, &["commit", "-qm", "init"]);
        Repo { _dir: dir, top, trees: root.join("trees") }
    }

    fn read(p: PathBuf) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_copy_starts_from_uncommitted_work_without_secrets() {
        let r = repo();
        fs::write(r.top.join("a.txt"), "changed\n").unwrap();
        fs::write(r.top.join("new.txt"), "new\n").unwrap();
        fs::write(r.top.join(".env"), "K=v\n").unwrap();
        fs::create_dir_all(r.top.join("node_modules/x")).unwrap();
        fs::write(r.top.join("node_modules/x/i.js"), "x").unwrap();
        let c = create(&r.top, &r.trees).unwrap().unwrap();
        assert_eq!(read(c.cwd.join("a.txt")), "changed\n");
        assert_eq!(read(c.cwd.join("new.txt")), "new\n");
        assert!(!c.cwd.join(".env").exists() && !c.cwd.join("node_modules").exists());
        assert_eq!(origin(&c.cwd), Some(r.top.clone()));
        assert_eq!(origin(&r.top), None);
        assert_eq!(status(&c.cwd).unwrap(), Status::default(), "what it started with is not its work");
    }

    #[test]
    fn work_from_both_sides_ends_up_in_the_project_uncommitted() {
        let r = repo();
        fs::write(r.top.join("draft.txt"), "draft\n").unwrap();
        let c = create(&r.top, &r.trees).unwrap().unwrap();
        // The copy edits one end, adds, deletes; the project edits the other end.
        fs::write(c.cwd.join("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\nnine\n").unwrap();
        fs::write(c.cwd.join("added.bin"), [0u8, 159, 146, 150]).unwrap();
        fs::remove_file(c.cwd.join("sub/s.txt")).unwrap();
        fs::write(r.top.join("a.txt"), "one\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
        let (head, index) = (sh(&r.top, &["rev-parse", "HEAD"]), sh(&r.top, &["diff", "--cached", "--name-only"]));

        let Merge::Merged(files) = merge(&c.cwd).unwrap() else { panic!("clean merge") };
        assert_eq!(files, ["a.txt", "added.bin", "sub/s.txt"]);
        assert_eq!(read(r.top.join("a.txt")), "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
        assert_eq!(fs::read(r.top.join("added.bin")).unwrap(), [0u8, 159, 146, 150]);
        assert!(!r.top.join("sub/s.txt").exists());
        assert_eq!(read(r.top.join("draft.txt")), "draft\n");
        assert_eq!(sh(&r.top, &["rev-parse", "HEAD"]), head);
        assert_eq!(sh(&r.top, &["diff", "--cached", "--name-only"]), index);

        // The copy caught up and can go on.
        assert_eq!(read(c.cwd.join("a.txt")), read(r.top.join("a.txt")));
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Nothing);
        fs::write(c.cwd.join("again.txt"), "x\n").unwrap();
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Merged(vec!["again.txt".into()]));
    }

    #[test]
    fn a_conflict_is_settled_in_the_copy_and_never_touches_the_project() {
        let r = repo();
        let c = create(&r.top, &r.trees).unwrap().unwrap();
        fs::write(c.cwd.join("a.txt"), "copy\n").unwrap();
        fs::write(c.cwd.join("ok.txt"), "ok\n").unwrap();
        fs::write(r.top.join("a.txt"), "project\n").unwrap();
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Conflict(vec!["a.txt".into()]));
        assert_eq!(read(r.top.join("a.txt")), "project\n");
        assert!(!r.top.join("ok.txt").exists(), "all of it or none");

        assert_eq!(bring_conflicts(&c.cwd).unwrap(), ["a.txt"]);
        let text = read(c.cwd.join("a.txt"));
        assert!(text.contains("<<<<<<< ") && text.contains("project\n") && text.contains("copy\n"), "{text}");
        assert_eq!(status(&c.cwd).unwrap().conflicts, ["a.txt"]);
        assert!(merge(&c.cwd).unwrap_err().to_string().contains("a.txt"));
        assert_eq!(read(r.top.join("a.txt")), "project\n");

        fs::write(c.cwd.join("a.txt"), "project and copy\n").unwrap();
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Merged(vec!["a.txt".into(), "ok.txt".into()]));
        assert_eq!(read(r.top.join("a.txt")), "project and copy\n");
    }

    #[test]
    fn a_folder_inside_the_repository_keeps_its_place() {
        let r = repo();
        let c = create(&r.top.join("sub"), &r.trees).unwrap().unwrap();
        assert_eq!(c.cwd, c.root.join("sub"));
        assert_eq!(origin(&c.cwd), Some(r.top.join("sub")));
        fs::write(c.cwd.join("s.txt"), "S\n").unwrap();
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Merged(vec!["sub/s.txt".into()]));
        assert_eq!(read(r.top.join("sub/s.txt")), "S\n");
    }

    #[test]
    fn what_chorus_itself_wrote_is_not_work_and_secrets_are_named() {
        let r = repo();
        let c = create(&r.top, &r.trees).unwrap().unwrap();
        fs::create_dir_all(c.cwd.join(".chorus/ckpt")).unwrap();
        fs::write(c.cwd.join(".chorus/ckpt/x"), "x").unwrap();
        fs::create_dir_all(c.cwd.join(".claude/skills/k")).unwrap();
        fs::write(c.cwd.join(".claude/skills/k/SKILL.md"), crate::projector::render_raw("---\nname: k\n---\nbody")).unwrap();
        fs::write(c.cwd.join(".env"), "K=v\n").unwrap();
        let s = status(&c.cwd).unwrap();
        assert!(s.files.is_empty(), "{s:?}");
        assert_eq!(s.left_out, [".env"]);
        assert_eq!(merge(&c.cwd).unwrap(), Merge::Nothing);
    }

    #[test]
    fn no_copy_without_a_commit_and_no_removal_of_a_users_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let trees = dir.path().join("trees");
        let plain = dir.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert_eq!(create(&plain, &trees).unwrap(), None);
        sh(&plain, &["init", "-q"]);
        assert_eq!(create(&plain, &trees).unwrap(), None);

        let r = repo();
        let own = r.trees.join("own");
        fs::create_dir_all(&r.trees).unwrap();
        sh(&r.top, &["worktree", "add", "-q", "-b", "mine", own.to_str().unwrap()]);
        assert_eq!(origin(&own), None);
        assert!(remove(&own).is_err() && own.exists());

        let c = create(&own, &r.trees).unwrap().unwrap();
        assert_eq!(origin(&c.cwd), Some(canonical(&own)), "a copy of a worktree goes back to that worktree");
        remove(&c.cwd).unwrap();
        assert!(!c.root.exists());
        assert_eq!(sh(&r.top, &["branch", "--list", "chorus/*"]), "");
    }

    /// A directory that says it is a copy of someone else's project gets none
    /// of that project's trust.
    #[test]
    fn a_forged_claim_is_not_believed() {
        let r = repo();
        let fake = r.trees.join("fake");
        let meta = r.trees.join("meta/worktrees/fake");
        fs::create_dir_all(&fake).unwrap();
        fs::create_dir_all(&meta).unwrap();
        fs::write(fake.join(".git"), format!("gitdir: {}\n", meta.display())).unwrap();
        fs::write(meta.join(ORIGIN), format!("{}\nchorus/x\n", r.top.display())).unwrap();
        assert_eq!(origin(&fake), None);
    }
}
