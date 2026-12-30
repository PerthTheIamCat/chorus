//! One-click commit → push → PR for the changes a user just accepted.
//!
//! Runs the user's own `git` and `gh` (their credentials, their hooks) in the
//! project folder. Nothing here forces, rewrites history or touches other
//! branches: the worst case is a commit the user can undo with `git reset`.
//! Secret-looking files are refused at the staging step rather than warned
//! about afterwards (CLAUDE.md 7.28).

use serde::Serialize;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// Two-letter porcelain code, e.g. " M", "??", "A ".
    pub code: String,
    /// Looks like a secret (.env, private key…) — never staged.
    pub blocked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub branch: String,
    pub default_branch: Option<String>,
    pub on_default: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub has_remote: bool,
    pub gh_ready: bool,
    pub files: Vec<FileChange>,
    /// Changed files left out because the session did not touch them
    /// (see [`status_scoped`]).
    pub hidden: usize,
}

fn git(ws: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(args)
        .output()
        .map_err(|e| format!("รัน git ไม่ได้: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { err };
        Err(msg.trim().to_string())
    }
}

/// Files that must never be committed by a one-click flow.
pub fn is_secret_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_lowercase();
    if lower.starts_with(".env") {
        return !(lower.ends_with(".example") || lower.ends_with(".sample") || lower.ends_with(".template"));
    }
    ["pem", "key", "p12", "pfx", "jks", "keystore"]
        .iter()
        .any(|e| lower.ends_with(&format!(".{e}")))
        || matches!(lower.as_str(), "id_rsa" | "id_ed25519" | "id_ecdsa" | ".netrc")
}

pub fn status(ws: &Path) -> Result<Status, String> {
    status_scoped(ws, None)
}

/// Like [`status`], but with `scope` only files the session actually changed
/// are listed. Files that were already modified or untracked when the session
/// opened (a `.gitignore`, another tool's project file) stay out of the sheet,
/// so a one-file turn is not offered as "49 files". Out-of-scope files are
/// counted in `hidden`, never silently dropped.
pub fn status_scoped(ws: &Path, scope: Option<&[String]>) -> Result<Status, String> {
    git(ws, &["rev-parse", "--is-inside-work-tree"]).map_err(|_| "โฟลเดอร์นี้ไม่ใช่ git repo".to_string())?;
    let branch = git(ws, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let default_branch = git(ws, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|s| s.strip_prefix("origin/").map(str::to_string))
        .or_else(|| {
            ["main", "master"]
                .iter()
                .find(|b| git(ws, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_ok())
                .map(|b| b.to_string())
        });
    let upstream = git(ws, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).ok();
    let ahead = upstream
        .as_ref()
        .and_then(|u| git(ws, &["rev-list", "--count", &format!("{u}..HEAD")]).ok())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let has_remote = git(ws, &["remote"]).map(|r| !r.trim().is_empty()).unwrap_or(false);
    let gh_ready = Command::new("gh")
        .args(["auth", "status"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let files = changes(ws)?;
    let total = files.len();
    let files: Vec<FileChange> = match scope {
        Some(keep) => files.into_iter().filter(|f| in_scope(&f.path, keep)).collect(),
        None => files,
    };
    let hidden = total - files.len();
    Ok(Status {
        on_default: default_branch.as_deref() == Some(branch.as_str()),
        branch,
        default_branch,
        upstream,
        ahead,
        has_remote,
        gh_ready,
        files,
        hidden,
    })
}

/// `path` is one of `keep`, or lives under a directory entry of it.
fn changes(ws: &Path) -> Result<Vec<FileChange>, String> {
    let porcelain = git(ws, &["status", "--porcelain=v1", "-uall"])?;
    Ok(porcelain
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| {
            let path = l[3..].rsplit(" -> ").next().unwrap_or(&l[3..]).trim_matches('"').to_string();
            FileChange { blocked: is_secret_path(&path), code: l[..2].to_string(), path }
        })
        .collect())
}

/// Files of `diff` that the user's own repo has not committed yet; `None` when
/// the folder is not a git repo. Cheap enough to ask after every turn
/// (`status` also asks `gh` who is logged in).
pub fn uncommitted(ws: &Path, diff: &str) -> Option<Vec<String>> {
    let touched: Vec<String> = diff
        .lines()
        .filter(|l| l.starts_with("diff --git "))
        .filter_map(|l| l.split_once(" b/").map(|(_, p)| p.to_string()))
        .collect();
    let files = changes(ws).ok()?;
    Some(files.into_iter().map(|f| f.path).filter(|p| in_scope(p, &touched)).collect())
}

fn in_scope(path: &str, keep: &[String]) -> bool {
    keep.iter().any(|k| {
        let k = k.trim_end_matches('/');
        path == k || path.strip_prefix(k).is_some_and(|rest| rest.starts_with('/'))
    })
}

/// A Conventional Commits draft from the changed paths. Deliberately plain —
/// the user edits it in the sheet; it only saves typing the type and scope.
pub fn suggest_message(files: &[FileChange]) -> String {
    suggest_message_with_goal(files, "")
}

/// Same, but the subject comes from what the user asked for (`goal`, the first
/// line of the session's opening request) when there is one — "update 3 files"
/// says nothing a diff does not already. Without a goal the subject names the
/// files, up to three.
pub fn suggest_message_with_goal(files: &[FileChange], goal: &str) -> String {
    let paths: Vec<&str> = files.iter().filter(|f| !f.blocked).map(|f| f.path.as_str()).collect();
    if paths.is_empty() {
        return String::new();
    }
    let all = |pred: &dyn Fn(&str) -> bool| paths.iter().all(|p| pred(p));
    let kind = if all(&|p| p.ends_with(".md") || p.starts_with("docs/")) {
        "docs"
    } else if all(&|p| p.contains("test") || p.contains("spec")) {
        "test"
    } else if all(&|p| p.starts_with(".github/") || p.ends_with(".toml") || p.ends_with(".lock") || p.ends_with(".json")) {
        "chore"
    } else if files.iter().all(|f| f.code.trim() == "??" || f.code.starts_with('A')) {
        "feat"
    } else {
        kind_of_goal(goal)
    };
    let scope = {
        // crates/<name>/… → <name>; apps/<name>/… → <name>; else first dir.
        let first = |p: &str| {
            let mut it = p.split('/');
            match (it.next(), it.next(), it.next()) {
                (Some("crates" | "apps"), Some(n), Some(_)) => Some(n.trim_start_matches("chorus-").to_string()),
                (Some(d), Some(_), _) => Some(d.to_string()),
                _ => None,
            }
        };
        let scopes: std::collections::BTreeSet<_> = paths.iter().map(|p| first(p)).collect();
        if scopes.len() == 1 { scopes.into_iter().next().flatten() } else { None }
    };
    let prefix = match &scope {
        Some(s) => format!("{kind}({s}): "),
        None => format!("{kind}: "),
    };
    let (subject, body) = match goal_subject(goal, SUBJECT_MAX.saturating_sub(prefix.chars().count())) {
        Some(g) => g,
        None => {
            let names: Vec<String> = paths
                .iter()
                .map(|p| Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                .collect();
            let s = if names.len() <= 3 {
                format!("update {}", names.join(", "))
            } else {
                format!("update {}, {} and {} more", names[0], names[1], names.len() - 2)
            };
            (s, None)
        }
    };
    match body {
        Some(b) => format!("{prefix}{subject}\n\n{b}"),
        None => format!("{prefix}{subject}"),
    }
}

/// The type for edits to existing code, from what was asked for. "fix" claims
/// something was broken, so it needs the request to say so.
fn kind_of_goal(goal: &str) -> &'static str {
    let goal = goal.to_lowercase();
    let word = |list: &[&str]| goal.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| list.contains(&w));
    let thai = |list: &[&str]| list.iter().any(|t| goal.contains(t));
    if word(&["fix", "fixes", "fixed", "bug", "bugs", "broken", "crash", "crashes", "error", "fails"])
        || thai(&["บั๊ก", "บัค", "แก้ไข", "พัง", "ค้าง", "ไม่ทำงาน", "ผิดพลาด"])
    {
        "fix"
    } else if word(&["add", "adds", "create", "implement", "support", "new"]) || thai(&["เพิ่ม", "สร้าง", "รองรับ"]) {
        "feat"
    } else if word(&["refactor", "rename", "clean", "cleanup", "simplify"]) || thai(&["จัดระเบียบ", "เปลี่ยนชื่อ", "รีแฟกเตอร์"]) {
        "refactor"
    } else {
        "chore"
    }
}

/// Longest commit header (`type(scope): subject`) the draft produces.
const SUBJECT_MAX: usize = 72;

/// A commit subject from the user's request, plus the full request as a body
/// when the subject could not hold all of it.
///
/// The subject is the first line, first letter lower-cased (Conventional
/// Commits), no trailing punctuation, at most `budget` characters, cut at a
/// word boundary and never with an ellipsis — "…" in a subject reads as a
/// bug. Text without spaces (Thai) is cut at the character limit. `None` when
/// the request is empty.
fn goal_subject(goal: &str, budget: usize) -> Option<(String, Option<String>)> {
    let goal = goal.trim();
    let line = goal.lines().map(str::trim).find(|l| !l.is_empty())?;
    let trim_end = |t: &str| t.trim_end_matches(|c: char| ".!?:;,—-".contains(c) || c.is_whitespace()).to_string();
    let line = trim_end(line);
    let mut chars = line.chars();
    let first = chars.next()?;
    // "API keys …" keeps its capitals; "Add …" does not.
    let lowered: String = if chars.clone().next().is_some_and(char::is_uppercase) {
        line.clone()
    } else {
        first.to_lowercase().chain(chars).collect()
    };
    let budget = budget.max(20);
    let subject = if lowered.chars().count() <= budget {
        lowered.clone()
    } else {
        let head: String = lowered.chars().take(budget).collect();
        let next_is_space = lowered.chars().nth(budget).is_some_and(char::is_whitespace);
        let cut = match head.rfind(char::is_whitespace) {
            Some(i) if !next_is_space && i > 0 => head[..i].to_string(),
            _ => head,
        };
        trim_end(&cut)
    };
    // Keep the whole request when the subject is only part of it.
    let whole_request = goal.lines().map(str::trim).filter(|l| !l.is_empty()).count() == 1
        && trim_end(goal).chars().count() <= subject.chars().count();
    let body = (!whole_request).then(|| goal.chars().take(1500).collect::<String>());
    Some((subject, body))
}

/// Branch name from a commit subject: `feat(term): add tabs` → `feat/term-add-tabs`.
pub fn branch_from_message(msg: &str) -> String {
    let subject = msg.lines().next().unwrap_or("");
    let slug: String = subject
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(40).collect();
    format!("chorus/{}", if slug.is_empty() { "changes" } else { slug.trim_end_matches('-') })
}

#[derive(Debug, Serialize)]
pub struct CommitOutcome {
    pub sha: String,
    pub branch: String,
    pub created_branch: bool,
    pub committed: usize,
}

/// Stage `paths` (never secret-looking ones), commit, and — when still on the
/// default branch — move the commit onto a new branch first, so one click
/// never lands on `main`.
pub fn commit(ws: &Path, message: &str, paths: &[String]) -> Result<CommitOutcome, String> {
    if message.trim().is_empty() {
        return Err("ต้องมีข้อความ commit".into());
    }
    let st = status(ws)?;
    let chosen: Vec<&FileChange> = st.files.iter().filter(|f| paths.contains(&f.path)).collect();
    if let Some(b) = chosen.iter().find(|f| f.blocked) {
        return Err(format!("{} ดูเหมือนไฟล์ลับ — ไม่ commit ให้ (เอาออกจากรายการก่อน)", b.path));
    }
    if chosen.is_empty() {
        return Err("ไม่มีไฟล์ที่เลือกให้ commit".into());
    }
    let mut created_branch = false;
    if st.on_default {
        git(ws, &["switch", "-c", &branch_from_message(message)])?;
        created_branch = true;
    }
    // Reset the index first: a previously staged file the user un-ticked must
    // not ride along.
    git(ws, &["reset", "-q"]).ok();
    let mut add = vec!["add", "--"];
    add.extend(chosen.iter().map(|f| f.path.as_str()));
    git(ws, &add)?;
    git(ws, &["commit", "-q", "-m", message])?;
    Ok(CommitOutcome {
        sha: git(ws, &["rev-parse", "--short", "HEAD"])?,
        branch: git(ws, &["rev-parse", "--abbrev-ref", "HEAD"])?,
        created_branch,
        committed: chosen.len(),
    })
}

/// `git push -u origin HEAD` — plain, never forced.
pub fn push(ws: &Path) -> Result<String, String> {
    let remote = if git(ws, &["remote", "get-url", "origin"]).is_ok() {
        "origin".to_string()
    } else {
        git(ws, &["remote"])?.lines().next().map(str::to_string).ok_or("ไม่มี remote")?
    };
    git(ws, &["push", "-u", &remote, "HEAD"])?;
    git(ws, &["rev-parse", "--abbrev-ref", "HEAD"])
}

/// `gh pr create`; returns the PR URL.
pub fn create_pr(ws: &Path, title: &str, body: &str, base: Option<&str>) -> Result<String, String> {
    let mut cmd = Command::new("gh");
    cmd.current_dir(ws).args(["pr", "create", "--title", title, "--body", body]);
    if let Some(b) = base {
        cmd.args(["--base", b]);
    }
    let out = cmd.output().map_err(|e| format!("รัน gh ไม่ได้ (ติดตั้งแล้วหรือยัง?): {e}"))?;
    if out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines().rev().find(|l| l.starts_with("http")).map(str::to_string).ok_or_else(|| text.trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        sh(d.path(), &["init", "-q", "-b", "main"]);
        sh(d.path(), &["config", "user.email", "t@t"]);
        sh(d.path(), &["config", "user.name", "t"]);
        sh(d.path(), &["config", "commit.gpgsign", "false"]);
        std::fs::write(d.path().join("a.txt"), "1").unwrap();
        sh(d.path(), &["add", "."]);
        sh(d.path(), &["commit", "-qm", "init"]);
        d
    }

    #[test]
    fn secrets_are_recognised() {
        for p in [".env", "app/.env.local", "k.pem", "x/id_rsa", "a.p12"] {
            assert!(is_secret_path(p), "{p}");
        }
        for p in [".env.example", "src/main.rs", "environment.md"] {
            assert!(!is_secret_path(p), "{p}");
        }
    }

    #[test]
    fn commit_from_default_branch_makes_a_branch_and_skips_unchosen() {
        let d = repo();
        std::fs::write(d.path().join("b.txt"), "2").unwrap();
        std::fs::write(d.path().join("c.txt"), "3").unwrap();
        let out = commit(d.path(), "feat(x): add b", &["b.txt".into()]).unwrap();
        assert!(out.created_branch);
        assert_eq!(out.branch, "chorus/feat-x-add-b");
        let st = status(d.path()).unwrap();
        assert_eq!(st.files.len(), 1);
        assert_eq!(st.files[0].path, "c.txt");
    }

    #[test]
    fn a_secret_file_is_refused_not_staged() {
        let d = repo();
        std::fs::write(d.path().join(".env"), "K=v").unwrap();
        let err = commit(d.path(), "chore: env", &[".env".into()]).unwrap_err();
        assert!(err.contains(".env"));
        // and nothing was committed or branched
        assert_eq!(status(d.path()).unwrap().branch, "main");
    }

    #[test]
    fn push_to_a_bare_remote() {
        let d = repo();
        let bare = tempfile::tempdir().unwrap();
        sh(bare.path(), &["init", "-q", "--bare"]);
        sh(d.path(), &["remote", "add", "origin", bare.path().to_str().unwrap()]);
        std::fs::write(d.path().join("b.txt"), "2").unwrap();
        commit(d.path(), "feat: b", &["b.txt".into()]).unwrap();
        let b = push(d.path()).unwrap();
        assert_eq!(b, "chorus/feat-b");
        assert_eq!(status(d.path()).unwrap().ahead, 0);
    }

    #[test]
    fn uncommitted_is_what_the_session_changed_and_nobody_committed() {
        let d = repo();
        let diff = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-1\n+2\n";
        std::fs::write(d.path().join("a.txt"), "2\n").unwrap();
        std::fs::write(d.path().join("other.txt"), "x").unwrap();
        assert_eq!(uncommitted(d.path(), diff).unwrap(), ["a.txt"]);
        commit(d.path(), "feat: a", &["a.txt".into()]).unwrap();
        assert!(uncommitted(d.path(), diff).unwrap().is_empty());
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(uncommitted(plain.path(), diff), None);
    }

    #[test]
    fn scope_hides_files_the_session_did_not_touch() {
        let d = repo();
        std::fs::write(d.path().join("old.yml"), "x").unwrap();
        std::fs::write(d.path().join("new.txt"), "y").unwrap();
        let all = status(d.path()).unwrap();
        assert_eq!((all.files.len(), all.hidden), (2, 0));
        let scoped = status_scoped(d.path(), Some(&["new.txt".to_string()])).unwrap();
        assert_eq!(scoped.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["new.txt"]);
        assert_eq!(scoped.hidden, 1);
    }

    #[test]
    fn message_names_the_goal_or_the_files() {
        let f = |p: &str| FileChange { path: p.into(), code: "??".into(), blocked: false };
        let one = [f("docs/a.md")];
        assert_eq!(suggest_message_with_goal(&one, "Add the usage guide."), "docs(docs): add the usage guide");
        assert_eq!(suggest_message_with_goal(&[f("src/a.rs"), f("src/b.rs")], ""), "feat(src): update a.rs, b.rs");
        let many: Vec<_> = ["a", "b", "c", "d"].iter().map(|n| f(&format!("{n}.rs"))).collect();
        assert_eq!(suggest_message_with_goal(&many, ""), "feat: update a.rs, b.rs and 2 more");
    }

    #[test]
    fn a_long_request_gets_a_short_subject_and_the_full_text_as_body() {
        let f = |p: &str| FileChange { path: p.into(), code: "??".into(), blocked: false };
        let goal = "Add a settings page where the user can pick the default agent, the default model and the \
                    thinking level, and remember the choice per project";
        let msg = suggest_message_with_goal(&[f("apps/macos/Settings.swift")], goal);
        let (head, body) = msg.split_once("\n\n").expect("subject and body");
        assert!(head.chars().count() <= 72, "{head}");
        assert!(!head.contains('…'));
        assert!(head.starts_with("feat(macos): add a settings page where"), "{head}");
        assert_eq!(body, goal);
        // Thai has no spaces: cut by characters, still no ellipsis.
        let thai = "ทำหน้าตั้งค่าให้เลือก agent เริ่มต้นและโมเดลเริ่มต้นได้ และจำค่าไว้แยกตามโปรเจกต์ทุกครั้งที่เปิดแอป";
        let msg = suggest_message_with_goal(&[f("a.swift")], thai);
        assert!(msg.lines().next().unwrap().chars().count() <= 72);
        assert!(!msg.contains('…'));
        assert!(msg.ends_with(thai));
    }

    #[test]
    fn suggestion_uses_type_and_scope() {
        let f = |p: &str, c: &str| FileChange { path: p.into(), code: c.into(), blocked: false };
        assert_eq!(suggest_message(&[f("README.md", " M")]), "docs: update README.md");
        assert_eq!(
            suggest_message(&[f("crates/chorus-core/src/a.rs", " M"), f("crates/chorus-core/src/b.rs", " M")]),
            "chore(core): update a.rs, b.rs"
        );
    }

    #[test]
    fn edits_are_a_fix_only_when_the_request_says_so() {
        let edited = [FileChange { path: "a.js".into(), code: " M".into(), blocked: false }];
        let kind = |goal: &str| suggest_message_with_goal(&edited, goal).split(':').next().unwrap().to_string();
        assert_eq!(kind("เพิ่มส่วนลดให้ฟังก์ชัน total"), "feat");
        assert_eq!(kind("Add a discount"), "feat");
        assert_eq!(kind("แก้บั๊กราคารวม"), "fix");
        assert_eq!(kind("Fix the total"), "fix");
        assert_eq!(kind("rename total to sum"), "refactor");
        assert_eq!(kind("ปรับสีปุ่ม"), "chore");
        // "address" is not "add", "prefix" is not "fix".
        assert_eq!(kind("address prefix"), "chore");
        assert_eq!(suggest_message_with_goal(&edited, "API keys on the page"), "chore: API keys on the page");
    }
}
