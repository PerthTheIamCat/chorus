//! Where a project's Chorus data lives — outside the project.
//!
//! The ledger (`store.db`), the shadow checkpoint repo and the skill drafts
//! used to sit in `<project>/.chorus/`. Agents then listed them as project
//! files and every `ls` showed them, so they moved to
//! `~/Library/Application Support/Chorus/projects/<folder>-<hash>/` — beside
//! the agent worktrees — one directory per project path.
//! `<project>/.chorus/` is left for what the user writes there by hand
//! (`skills/`, `mcp.json`, `rules/`, `hooks/`, `agents/`, `project.md`).
//!
//! The Seatbelt profile denies writes there (only `Library/Caches` and
//! `Library/Logs` are allowed under `~/Library`), so the shadow repo `revert_if_touched` trusts stays out of the
//! agent's reach just as the in-tree carve-out kept it.
//!
//! Old layouts move over the first time a path is asked for. A project under
//! the system temp directory keeps the in-tree layout: that is where tests
//! and scratch work live, and writing one directory per temp folder into the
//! user's home would fill it with orphans. So does an agent worktree: it is
//! already in the app's folder and lives only as long as its lane.
//! `CHORUS_DATA_DIR` overrides the root (`legacy` = always in-tree).

use std::path::{Path, PathBuf};

/// The in-tree directory every older version used.
pub const LEGACY_DIR: &str = ".chorus";

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn under_temp(ws: &Path) -> bool {
    let tmp = canonical(&std::env::temp_dir());
    let ws = canonical(ws);
    ws.starts_with(&tmp)
        || ws.starts_with("/tmp")
        || ws.starts_with("/private/tmp")
        || ws.starts_with("/private/var/folders")
        || ws.starts_with("/var/folders")
}

/// The data directory for `workspace`. Not created here.
pub fn data_dir(workspace: &Path) -> PathBuf {
    let root = match std::env::var("CHORUS_DATA_DIR") {
        Ok(v) if v == "legacy" => return workspace.join(LEGACY_DIR),
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => {
            let app = crate::worktrees::default_worktrees_dir()
                .parent()
                .map(Path::to_path_buf);
            let in_worktrees = canonical(workspace)
                .starts_with(canonical(&crate::worktrees::default_worktrees_dir()));
            match app {
                Some(app) if app.is_absolute() && !under_temp(workspace) && !in_worktrees => {
                    app.join("projects")
                }
                _ => return workspace.join(LEGACY_DIR),
            }
        }
    };
    let ws = canonical(workspace);
    let name: String = ws
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "root".into())
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    let hash = blake3::hash(ws.to_string_lossy().as_bytes()).to_hex();
    root.join(format!("{name}-{}", &hash[..12]))
}

fn is_legacy(workspace: &Path, dir: &Path) -> bool {
    dir == workspace.join(LEGACY_DIR)
}

/// Create the data dir and note which project it belongs to, so a person
/// browsing the projects folder can tell the directories apart.
fn ensure(workspace: &Path, dir: &Path) {
    if std::fs::create_dir_all(dir).is_ok() && !is_legacy(workspace, dir) {
        let note = dir.join("workspace");
        if !note.exists() {
            let _ = std::fs::write(note, format!("{}\n", canonical(workspace).display()));
        }
    }
}

/// Move `<ws>/.chorus/<rel>` to `<dir>/<rel>` when only the old one exists.
/// A failed move leaves the old one where it is and returns its path, so an
/// upgrade never loses a ledger.
fn migrate(workspace: &Path, dir: &Path, rel: &str, siblings: &[&str]) -> PathBuf {
    let new = dir.join(rel);
    if is_legacy(workspace, dir) {
        return new;
    }
    let old = workspace.join(LEGACY_DIR).join(rel);
    if new.exists() || !old.exists() {
        ensure(workspace, dir);
        return new;
    }
    ensure(workspace, dir);
    if std::fs::rename(&old, &new).is_err() {
        return old;
    }
    for s in siblings {
        let o = workspace.join(LEGACY_DIR).join(format!("{rel}{s}"));
        if o.exists() {
            let _ = std::fs::rename(&o, dir.join(format!("{rel}{s}")));
        }
    }
    // An empty `.chorus/` left behind is noise; one with the user's own
    // files in it stays (remove_dir refuses a non-empty directory).
    let _ = std::fs::remove_dir(workspace.join(LEGACY_DIR));
    new
}

/// The project's ledger. Moves an old `<ws>/.chorus/store.db` (with its WAL
/// files) on first use.
pub fn store_path(workspace: &Path) -> PathBuf {
    migrate(workspace, &data_dir(workspace), "store.db", &["-wal", "-shm"])
}

/// The shadow checkpoint repo's git dir.
pub fn ckpt_dir(workspace: &Path) -> PathBuf {
    migrate(workspace, &data_dir(workspace), "ckpt", &[])
}

/// Skill drafts waiting for the person (see `skill_drafts`).
pub fn drafts_dir(workspace: &Path) -> PathBuf {
    migrate(workspace, &data_dir(workspace), "skill-drafts", &[])
}

/// The project a ledger belongs to — the reverse of [`store_path`]. Reads the
/// `workspace` note beside the ledger, or takes the parent of an in-tree
/// `.chorus/`. The location alone says nothing once the ledger is outside the
/// project, so callers must not derive the folder from the path themselves.
pub fn workspace_of(db: &Path) -> Option<PathBuf> {
    let dir = db.parent()?;
    if let Ok(note) = std::fs::read_to_string(dir.join("workspace")) {
        let ws = note.trim_end_matches(['\r', '\n']);
        if !ws.is_empty() {
            return Some(PathBuf::from(ws));
        }
    }
    (dir.file_name()? == LEGACY_DIR).then(|| canonical(dir.parent().unwrap_or(dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_projects_keep_the_in_tree_layout() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(data_dir(d.path()), d.path().join(LEGACY_DIR));
    }

    #[test]
    fn an_in_tree_ledger_leads_to_its_project_and_a_stray_one_to_nothing() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join(LEGACY_DIR).join("store.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        assert_eq!(workspace_of(&db), Some(canonical(d.path())));
        assert_eq!(workspace_of(&d.path().join("store.db")), None);
    }

    #[test]
    fn a_home_project_gets_a_stable_directory_and_its_old_ledger_moves() {
        // The test sets CHORUS_DATA_DIR only for this process's view of the
        // function, through a root it owns.
        let root = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let dir = {
            let ws_c = canonical(ws.path());
            let hash = blake3::hash(ws_c.to_string_lossy().as_bytes()).to_hex();
            let name: String = ws_c.file_name().unwrap().to_string_lossy().chars()
                .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .take(40).collect();
            root.path().join(format!("{name}-{}", &hash[..12]))
        };
        std::fs::create_dir_all(ws.path().join(".chorus")).unwrap();
        std::fs::write(ws.path().join(".chorus/store.db"), b"db").unwrap();
        std::fs::write(ws.path().join(".chorus/store.db-wal"), b"wal").unwrap();
        let got = migrate(ws.path(), &dir, "store.db", &["-wal", "-shm"]);
        assert_eq!(got, dir.join("store.db"));
        assert_eq!(std::fs::read(&got).unwrap(), b"db");
        assert!(dir.join("store.db-wal").exists());
        assert!(!ws.path().join(".chorus").exists(), "empty .chorus left behind");
        assert!(dir.join("workspace").exists());
        // And the ledger leads back to its project, not to its own folder.
        assert_eq!(workspace_of(&got), Some(canonical(ws.path())));
        // Idempotent.
        assert_eq!(migrate(ws.path(), &dir, "store.db", &[]), dir.join("store.db"));
    }
}
