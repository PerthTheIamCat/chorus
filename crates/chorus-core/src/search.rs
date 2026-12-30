//! SQLite FTS5 cross-session search and session export (Markdown/HTML).

use crate::Result;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// One session that says what was searched for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub session_id: i64,
    pub session_title: String,
    /// The newest matching message.
    pub seq: i64,
    pub actor: String,
    /// The text around the match, on one line.
    pub snippet: String,
    /// How many messages of the session match.
    pub matches: usize,
}

/// Characters shown before and after a match.
const AROUND: usize = 60;

/// Search what was said in every session of the store, one hit per session,
/// newest first. A plain substring match: the query is user text, and FTS5
/// `MATCH` syntax would turn a stray `"` or `-` into an error instead of a
/// search.
pub fn search_sessions(conn: &Connection, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut stmt = conn.prepare(
        "SELECT e.sess, COALESCE(s.title, ''), e.seq, COALESCE(a.name, ''), e.body,
                (SELECT f.body FROM event f JOIN actor u ON u.id = f.actor
                 WHERE f.sess = e.sess AND f.kind = 0 AND u.name = 'user' ORDER BY f.seq LIMIT 1)
         FROM event e
         LEFT JOIN session s ON s.id = e.sess
         LEFT JOIN actor a ON a.id = e.actor
         WHERE e.kind = 0 AND e.body LIKE ?1 ESCAPE '\\'
         ORDER BY e.sess DESC, e.seq DESC
         LIMIT 2000",
    )?;
    let mut rows = stmt.query(params![pattern])?;
    let mut hits: Vec<SearchHit> = Vec::new();
    while let Some(row) = rows.next()? {
        let session_id: i64 = row.get(0)?;
        if let Some(last) = hits.last_mut().filter(|h| h.session_id == session_id) {
            last.matches += 1;
            continue;
        }
        if hits.len() == limit {
            break;
        }
        let title: String = row.get(1)?;
        let first: Option<String> = row.get(5)?;
        hits.push(SearchHit {
            session_id,
            session_title: if title.trim().is_empty() || title == "session" {
                first.as_deref().map(one_line).unwrap_or_default().chars().take(80).collect()
            } else {
                title
            },
            seq: row.get(2)?,
            actor: row.get(3)?,
            snippet: around(&row.get::<_, String>(4)?, query),
            matches: 1,
        });
    }
    Ok(hits)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `body` on one line without the Markdown marks that only make sense drawn:
/// table rules, heading hashes, code ticks.
fn readable(body: &str) -> String {
    body.split_whitespace()
        .filter(|w| !w.chars().all(|c| matches!(c, '#' | '|' | '-' | ':' | '`')))
        .map(|w| w.trim_matches(|c| matches!(c, '`' | '|')).replace("**", ""))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The first place `query` occurs in `body`, with a little of what is around it.
fn around(body: &str, query: &str) -> String {
    let text: Vec<char> = readable(body).chars().collect();
    let lower = |c: &char| c.to_ascii_lowercase();
    let needle: Vec<char> = one_line(query).chars().map(|c| c.to_ascii_lowercase()).collect();
    let at = text
        .windows(needle.len().max(1))
        .position(|w| w.iter().map(lower).eq(needle.iter().copied()))
        .unwrap_or(0);
    let from = at.saturating_sub(AROUND);
    let to = (at + needle.len() + AROUND).min(text.len());
    let mut out: String = text[from..to].iter().collect();
    if from > 0 {
        out.insert(0, '…');
    }
    if to < text.len() {
        out.push('…');
    }
    out
}

/// Export entire conversation session to formatted Markdown
pub fn export_session_markdown(conn: &Connection, session_id: i64) -> Result<String> {
    let mut md = format!("# Chorus Session {}\n\n", session_id);
    for e in crate::ledger::history(conn, session_id, usize::MAX)? {
        // Large bodies live in the blob store; `ledger::body` resolves both.
        let body = crate::ledger::body(conn, &e)?;
        let actor_name = crate::actor::name(conn, e.actor).unwrap_or_else(|_| "agent".into());
        md.push_str(&format!("### Turn {} ({})\n\n{}\n\n---\n\n", e.seq, actor_name, body));
    }
    Ok(md)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EventKind, NewEvent};

    #[test]
    fn a_snippet_reads_as_words_not_markdown() {
        let body = "เสร็จแล้ว `total` รับส่วนลดได้\n\n## สิ่งที่เปลี่ยน\n\n| ไฟล์ | อะไร |\n|---|---|\n| `a.js` | **ใหม่** |";
        assert_eq!(around(body, "ส่วนลด"), "เสร็จแล้ว total รับส่วนลดได้ สิ่งที่เปลี่ยน ไฟล์ อะไร a.js ใหม่");
    }

    #[test]
    fn a_search_returns_each_session_once_with_its_title_and_the_match_in_view() {
        let s = crate::Store::open_in_memory().unwrap();
        let c = s.conn();
        let user = crate::actor::intern(c, "user", "user").unwrap();
        let long = format!("{} หาคำว่า Needle ตรงนี้ {}", "ก".repeat(300), "ข".repeat(300));
        let a = crate::ledger::new_session(c, "session", "/tmp").unwrap();
        for body in ["แก้ตะกร้าสินค้า", long.as_str(), "needle อีกครั้ง 100%"] {
            crate::ledger::append(c, &NewEvent::new(a, EventKind::Msg, user, body)).unwrap();
        }
        let hits = search_sessions(c, "needle", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].session_title.as_str(), hits[0].matches), ("แก้ตะกร้าสินค้า", 2));
        assert_eq!(hits[0].snippet, "needle อีกครั้ง 100%");
        assert!(around(&long, "needle").contains("Needle") && around(&long, "needle").starts_with('…'));
        assert_eq!(search_sessions(c, "100%", 10).unwrap().len(), 1);
        assert!(search_sessions(c, "1%0", 10).unwrap().is_empty(), "% is text, not a wildcard");
    }
}
