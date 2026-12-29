//! Read supported chat stores on demand. Only candidate notes leave this module.
use crate::external_sessions::{self, Provider, Root};
use crate::{memory_center, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const SESSION_LIMIT: usize = 50;
const SESSION_BYTES: u64 = 8 * 1024 * 1024;
const T3_MESSAGE_LIMIT: i64 = 5000;
const CANDIDATES_PER_SOURCE: usize = 100;

#[derive(Serialize)]
pub struct Candidate {
    text: String,
    source: &'static str,
}

#[derive(Serialize)]
pub struct Source {
    label: &'static str,
    scanned: usize,
    skipped: usize,
    found: bool,
}

#[derive(Serialize)]
pub struct Scan {
    candidates: Vec<Candidate>,
    sources: Vec<Source>,
}

/// Match explicit preferences or requests to remember. Preserve the user's
/// wording instead of guessing facts from agent output or tool results.
fn notes(message: &str) -> impl Iterator<Item = &str> {
    let mut in_code = false;
    let markers = [
        "remember ",
        "remember:",
        "please remember ",
        "please remember:",
        "i prefer ",
        "my preference is ",
        "always use ",
        "never use ",
        "from now on ",
        "please always ",
        "please never ",
        "ช่วยจำว่า",
        "ช่วยจำไว้",
        "จำไว้ว่า",
        "ต่อไปให้",
        "ต่อไปนี้",
        "ฉันชอบ",
        "ผมชอบ",
        "ขอให้ตอบ",
        "ตอบเป็นภาษา",
    ];
    message.lines().filter_map(move |line| {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_code = !in_code;
            return None;
        }
        if in_code || line.chars().count() > 140 || line.chars().any(char::is_control) {
            return None;
        }
        let lowered = line.to_lowercase();
        if markers.iter().any(|marker| lowered.starts_with(marker))
            && memory_center::check_input(line).is_ok()
        {
            Some(line)
        } else {
            None
        }
    })
}

fn collect_notes(
    candidates: &mut Vec<Candidate>,
    seen: &mut HashSet<String>,
    label: &'static str,
    text: &str,
    remaining: &mut usize,
) {
    for note in notes(text) {
        if *remaining == 0 {
            break;
        }
        if seen.insert(note.to_lowercase()) {
            candidates.push(Candidate {
                text: note.into(),
                source: label,
            });
            *remaining -= 1;
        }
    }
}

/// Last line of a request Chorus itself sent while importing. The agent's CLI
/// saves that chat like any other, and the next scan must not read it back.
pub const TASK_MARK: &str = "(นำเข้าความจำโดย Chorus)";

/// Broader opt-in pass for one account. Never forward a transcript or tool output.
pub fn account_excerpts(root: &Root) -> (Vec<String>, usize, usize) {
    let mut excerpts = Vec::new();
    let mut seen = HashSet::new();
    let mut read = 0;
    let mut skipped = 0;
    for session in external_sessions::recent_user_messages(
        std::slice::from_ref(root),
        SESSION_LIMIT,
        SESSION_BYTES,
    ) {
        let Ok(messages) = session else {
            skipped += 1;
            continue;
        };
        read += 1;
        for message in messages.iter().rev() {
            if excerpts.len() >= 60 {
                break;
            }
            if message.contains("chorus_memory")
                || message.contains(TASK_MARK)
                || memory_center::check_input(message).is_err()
            {
                continue;
            }
            for line in notes(message).chain(message.lines().map(str::trim).filter(|line| {
                !message.contains("```")
                    && !message.contains("~~~")
                    && line.chars().count() <= 140
                    && !line.chars().any(char::is_control)
                    && [
                        "อยากให้",
                        "ชอบให้",
                        "ทุกครั้ง",
                        "เป็นค่าเริ่มต้น",
                        "ใช้เสมอ",
                        "อย่าลืม",
                        "prefer ",
                        "by default",
                        "always ",
                        "never ",
                        "remember that",
                    ]
                    .iter()
                    .any(|cue| line.to_lowercase().contains(cue))
            })) {
                if excerpts.len() >= 60 {
                    break;
                }
                if memory_center::check_input(line).is_ok() && seen.insert(line.to_lowercase()) {
                    excerpts.push(line.to_owned());
                }
            }
        }
    }
    (excerpts, read, skipped)
}

pub fn scan(roots: &[Root], t3_override: Option<&Path>) -> Scan {
    let mut result = Scan {
        candidates: Vec::new(),
        sources: Vec::new(),
    };
    let mut seen = HashSet::new();
    for provider in Provider::ALL {
        let label = provider.label();
        let roots: Vec<_> = roots
            .iter()
            .filter(|root| root.provider == provider)
            .cloned()
            .collect();
        let sessions =
            external_sessions::recent_user_messages(&roots, SESSION_LIMIT, SESSION_BYTES);
        let mut status = Source {
            label,
            scanned: 0,
            skipped: 0,
            found: false,
        };
        let mut remaining = CANDIDATES_PER_SOURCE;
        for session in sessions {
            status.found = true;
            match session {
                Ok(messages) => {
                    status.scanned += 1;
                    for text in messages.iter().rev() {
                        collect_notes(
                            &mut result.candidates,
                            &mut seen,
                            label,
                            text,
                            &mut remaining,
                        );
                    }
                }
                Err(_) => status.skipped += 1,
            }
        }
        result.sources.push(status);
    }

    let label = "T3 Code";
    let paths = t3_override.map_or_else(t3_paths, |file| vec![file.to_path_buf()]);
    let mut status = Source {
        label,
        scanned: 0,
        skipped: 0,
        found: !paths.is_empty(),
    };
    let mut remaining = CANDIDATES_PER_SOURCE;
    for path in paths {
        match scan_t3(&path, |text| {
            collect_notes(
                &mut result.candidates,
                &mut seen,
                label,
                text,
                &mut remaining,
            );
        }) {
            Ok(count) => status.scanned += count,
            Err(_) => status.skipped += 1,
        }
    }
    result.sources.push(status);
    result
}

fn t3_paths() -> Vec<PathBuf> {
    let home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".t3")));
    let Some(dir) = home else { return Vec::new() };
    ["statev2.sqlite", "state.sqlite"]
        .into_iter()
        .map(|name| dir.join("userdata").join(name))
        .filter(|path| path.is_file())
        .collect()
}

fn scan_t3(path: &Path, mut visit: impl FnMut(&str)) -> Result<usize> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.pragma_update(None, "trusted_schema", false)?;
    let v2: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='orchestration_v2_projection_messages')",
        [], |row| row.get(0),
    )?;
    let query = if v2 {
        "SELECT substr(json_extract(payload_json, '$.text'), 1, 12000)
         FROM orchestration_v2_projection_messages
         WHERE role = 'user' AND json_valid(payload_json)
         ORDER BY created_at DESC, message_id DESC LIMIT ?1"
    } else {
        "SELECT substr(text, 1, 12000) FROM projection_thread_messages
         WHERE role = 'user' ORDER BY created_at DESC, message_id DESC LIMIT ?1"
    };
    let mut stmt = db.prepare(query)?;
    let mut rows = stmt.query([T3_MESSAGE_LIMIT])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if let Some(text) = row.get::<_, Option<String>>(0)? {
            visit(&text);
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_preferences_and_ignores_code_secrets_and_incidental_text() {
        let input = "Fix the build today\nI prefer small diffs\n```text\nRemember: code sample\n```\nช่วยจำว่าชอบคำตอบสั้น\nRemember: ghp_a1B2c3D4e5F6a1B2c3D4e5F6a1B2c3D4e5F6";
        assert_eq!(
            notes(input).collect::<Vec<_>>(),
            ["I prefer small diffs", "ช่วยจำว่าชอบคำตอบสั้น"]
        );
    }

    #[test]
    fn scans_each_cli_and_honors_gemini_rewinds() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = |name: &str, data: &str| {
            let path = temp.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        };
        fixture(
            "claude/projects/demo/chat.jsonl",
            r#"{"type":"user","message":{"content":"I prefer small diffs"}}
{"type":"assistant","message":{"content":"Remember: invented"}}"#,
        );
        fixture(
            "codex/sessions/2026/01/01/rollout-test.jsonl",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Always use pnpm"}]}}
{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Remember: invented"}]}}"#,
        );
        fixture(
            "gemini/tmp/demo/chats/chat.jsonl",
            r#"{"id":"one","type":"user","content":"Please remember: answer concisely"}
{"id":"two","type":"user","content":"Remember: rewound"}
{"$rewindTo":"two"}"#,
        );
        let roots = [
            (Provider::Claude, "claude"),
            (Provider::Codex, "codex"),
            (Provider::Gemini, "gemini"),
        ]
        .map(|(provider, name)| Root {
            provider,
            dir: temp.path().join(name),
            account: None,
        });
        let report = scan(&roots, Some(&temp.path().join("missing.sqlite")));
        let candidates: Vec<_> = report
            .candidates
            .iter()
            .map(|item| (item.source, item.text.as_str()))
            .collect();
        assert_eq!(
            candidates,
            [
                ("Claude Code", "I prefer small diffs"),
                ("Codex", "Always use pnpm"),
                ("Gemini CLI", "Please remember: answer concisely"),
            ]
        );
    }

    #[test]
    fn reads_t3_v1_and_v2_user_messages_only_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE projection_thread_messages (message_id TEXT, role TEXT, text TEXT, created_at TEXT);
          INSERT INTO projection_thread_messages VALUES ('a','user','I prefer small diffs','1'),('b','assistant','Remember: invented','2'),('c','user','I prefer small diffs','3');").unwrap();
        let mut text = Vec::new();
        assert_eq!(scan_t3(&path, |s| text.push(s.to_owned())).unwrap(), 2);
        assert_eq!(text, ["I prefer small diffs", "I prefer small diffs"]);
        db.execute_batch(r#"CREATE TABLE orchestration_v2_projection_messages (message_id TEXT, role TEXT, payload_json TEXT, created_at TEXT);
          INSERT INTO orchestration_v2_projection_messages VALUES ('a','user','{"text":"Remember: V2 preference"}','1'),('b','assistant','{"text":"Remember: never import"}','2');"#).unwrap();
        let report = scan(&[], Some(&path));
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].text, "Remember: V2 preference");
        assert_eq!(report.candidates[0].source, "T3 Code");
        assert!(!dir.path().join("missing.sqlite").exists());
        assert!(scan_t3(&dir.path().join("missing.sqlite"), |_| {}).is_err());
        assert!(!dir.path().join("missing.sqlite").exists());
    }
}
