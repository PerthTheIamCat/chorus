use chorus_cli::session::Session;
use chorus_core::{memory, memory_center::Action, Store};

fn save(lines: &[&str]) -> Action {
    Action::Save {
        texts: lines.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn only_explicit_global_memories_follow_other_projects() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let global = root.join("personal.db");
    let mut a = Session::create(&root.join("a.db"), root, "A").unwrap();
    memory::add(a.store().conn(), 0, "legacy private").unwrap();
    a.set_global_memory(&global).unwrap();
    a.memory_center(true, save(&["ตอบภาษาไทย"])).unwrap();
    assert_eq!(
        a.memory_center(false, Action::List).unwrap().entries.len(),
        1
    );
    let mut b = Session::create(&root.join("b.db"), root, "B").unwrap();
    b.set_global_memory(&global).unwrap();
    let context = b.assemble_context_for(120_000, Some("hello")).unwrap();
    assert!(context.contains("ตอบภาษาไทย"), "{context}");
    assert!(!context.contains("legacy private"));
    assert!(b.memory_state().unwrap().0.is_empty());
    assert!(b
        .memory_center(false, Action::List)
        .unwrap()
        .entries
        .is_empty());
}

#[test]
fn import_rolls_back_and_undo_only_archives_new_items() {
    let dir = tempfile::tempdir().unwrap();
    let s = Session::create(&dir.path().join("a.db"), dir.path(), "A").unwrap();
    let prior = s.memory_center(false, save(&["old"])).unwrap();
    assert!(s
        .memory_center(false, save(&["new", &"x".repeat(141)]))
        .is_err());
    assert_eq!(
        s.memory_center(false, Action::List).unwrap().entries.len(),
        1
    );
    let batch = s
        .memory_center(false, save(&["old", "new", " new "]))
        .unwrap();
    assert_eq!(batch.added.len(), 1);
    let new = batch.added[0].clone();
    let undone = s
        .memory_center(
            false,
            Action::Archive {
                entries: batch.added,
            },
        )
        .unwrap();
    assert_eq!(undone.entries.len(), 2);
    assert_eq!(s.memory_state().unwrap().0, vec!["old"]);
    assert_eq!(undone.entries[1].id, prior.entries[0].id);
    assert!(s
        .memory_center(
            false,
            Action::Edit {
                entry: new,
                text: "stale edit".into()
            }
        )
        .is_err());
    let restored = s
        .memory_center(
            false,
            Action::Restore {
                entry: undone.entries[0].clone(),
            },
        )
        .unwrap();
    assert_eq!(restored.entries.len(), 2);
    assert!(s.memory_state().unwrap().0.contains(&"new".to_string()));
}

#[test]
fn editing_shared_memory_keeps_previous_version_even_after_reattaching() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let shared = root.join("shared.db");
    let mut s = Session::create(&root.join("folder.db"), root, "A").unwrap();
    memory::add(s.store().conn(), 1, "original").unwrap();
    s.set_memory_db(&shared).unwrap();
    let entry = s
        .memory_center(false, Action::List)
        .unwrap()
        .entries
        .remove(0);
    s.memory_center(
        false,
        Action::Edit {
            entry,
            text: "updated".into(),
        },
    )
    .unwrap();
    s.set_memory_db(&shared).unwrap();
    assert_eq!(s.memory_state().unwrap().0, vec!["updated"]);
    assert_eq!(
        memory::top(s.store().conn(), 1, 10).unwrap()[0].text,
        "original"
    );
    let db = Store::open(&shared).unwrap();
    let rows = chorus_core::memory_center::apply(db.conn(), 1, Action::List)
        .unwrap()
        .entries;
    assert_eq!(rows.len(), 2);
    assert!(rows[1].archived);
    assert_eq!(rows[1].text, "original");
}

mod common;

#[test]
fn personal_memory_reaches_first_and_later_prompts_without_project_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let workspace = root.join("project");
    std::fs::create_dir(&workspace).unwrap();
    let mut s = Session::create(&root.join("ledger.db"), &workspace, "chat")
        .unwrap()
        .with_bridge(vec![
            common::probe_bin().to_string_lossy().into_owned(),
            "--serve-mock".into(),
        ]);
    s.set_global_memory(&root.join("personal.db")).unwrap();
    let personal = "Personal preference for short replies";
    s.memory_center(true, save(&[personal])).unwrap();
    for msg in ["MOCK_ECHO_SECRETS hello", "MOCK_ECHO_SECRETS again"] {
        s.run_turn(
            "codex",
            "openai",
            msg,
            chorus_cli::session::Policy::AllowAll,
        )
        .unwrap();
        let sent = std::fs::read_to_string(workspace.join("mock-saw.txt")).unwrap();
        assert!(sent.contains(personal));
        let projected = std::fs::read_to_string(workspace.join("AGENTS.md")).unwrap_or_default();
        assert!(!projected.contains(personal));
    }
}

#[test]
fn unsafe_import_does_not_write_even_the_safe_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let s = Session::create(&dir.path().join("a.db"), dir.path(), "A").unwrap();
    let synthetic = format!("ghp_{}", "a1B2c3D4e5F6".repeat(3));
    assert!(s.memory_center(false, save(&["safe", &synthetic])).is_err());
    assert!(s
        .memory_center(false, Action::List)
        .unwrap()
        .entries
        .is_empty());
}
