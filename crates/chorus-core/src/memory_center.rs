//! Human-reviewed changes only. Agents still use memory::propose.
//! Archived facts stay intact in reserved scopes, outside retrieval (0..=2).
//! Mapping each scope separately keeps legacy duplicates and their embeddings.
use crate::{memory, secrets, ChorusError, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Entry {
    pub id: i64,
    pub text: String,
    pub archived: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    List,
    Save { texts: Vec<String> },
    Edit { entry: Entry, text: String },
    Archive { entries: Vec<Entry> },
    Restore { entry: Entry },
}

#[derive(Serialize)]
pub struct Change {
    pub entries: Vec<Entry>,
    pub added: Vec<Entry>,
}

fn invalid(message: &str) -> ChorusError {
    ChorusError::Invalid(message.into())
}

pub fn check_input(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > 64000 || text.contains('\0') {
        return Err(invalid("กรุณาใส่ข้อความขนาดไม่เกิน 64 KB"));
    }
    if !secrets::find(text).is_empty() || !secrets::referenced(text).is_empty() {
        return Err(invalid("พบข้อมูลที่อาจเป็นความลับ กรุณานำออกก่อน"));
    }
    Ok(())
}

fn list(c: &Connection) -> Result<Vec<Entry>> {
    let mut stmt = c.prepare(
        "SELECT id, text, scope < 0 FROM fact WHERE scope IN (0,1,2,-100,-101,-102) ORDER BY id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Entry {
            id: r.get(0)?,
            text: r.get(1)?,
            archived: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn move_entry(c: &Connection, entry: &Entry, restore: bool) -> Result<()> {
    if entry.archived != restore {
        return Err(invalid("สถานะความจำเปลี่ยนไป กรุณาโหลดใหม่"));
    }
    // A queued replacement must never target an archived version.
    let changed = c.execute(
        "UPDATE fact SET scope = -100 - scope
         WHERE id = ?1 AND text = ?2 AND (scope < 0) = ?3
         AND scope IN (0,1,2,-100,-101,-102)
         AND NOT EXISTS (SELECT 1 FROM fact_proposal WHERE replaces = ?1)
         AND NOT EXISTS (SELECT 1 FROM fact other WHERE other.text = ?2 AND other.scope = -100 - fact.scope)",
        (entry.id, &entry.text, restore),
    )?;
    if changed != 1 {
        return Err(invalid(
            "รายการเปลี่ยนไป มีข้อความซ้ำ หรือมีข้อเสนอรอตรวจสอบ กรุณาโหลดใหม่",
        ));
    }
    Ok(())
}

fn insert(c: &Connection, scope: i64, raw: &str) -> Result<Option<Entry>> {
    let text = raw.trim();
    check_input(text)?;
    if text.chars().any(char::is_control) {
        return Err(invalid("ใช้หนึ่งบรรทัดต่อความจำ"));
    }
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM fact WHERE scope IN (0,1,2) AND text = ?1)",
        [text],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM fact WHERE scope IN (-100,-101,-102) AND text = ?1)",
        [text],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(invalid("มีข้อความนี้ในคลังแล้ว กรุณากู้คืนจากคลัง"));
    }
    let id = memory::add(c, scope, text)?;
    Ok(Some(Entry {
        id,
        text: text.to_owned(),
        archived: false,
    }))
}

pub fn apply(c: &Connection, scope: i64, action: Action) -> Result<Change> {
    let tx = crate::store::write_tx(c)?;
    let mut added = Vec::new();
    match action {
        Action::List => {}
        Action::Save { texts } => {
            if texts.is_empty() || texts.len() > 500 {
                return Err(invalid("เลือกครั้งละ 1–500 รายการ"));
            }
            for text in texts {
                if let Some(entry) = insert(&tx, scope, &text)? {
                    added.push(entry);
                }
            }
        }
        Action::Edit { entry, text } => {
            let replacement =
                insert(&tx, scope, &text)?.ok_or_else(|| invalid("ข้อความซ้ำกับความจำที่มีอยู่"))?;
            move_entry(&tx, &entry, false)?;
            added.push(replacement);
        }
        Action::Archive { entries } => {
            for entry in entries {
                move_entry(&tx, &entry, false)?;
            }
        }
        Action::Restore { entry } => move_entry(&tx, &entry, true)?,
    }
    let entries = list(&tx)?;
    tx.commit()?;
    Ok(Change { entries, added })
}

pub fn archived(c: &Connection, scope: i64, text: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM fact WHERE scope = ?1 AND text = ?2)",
        (-100 - scope, text),
        |r| r.get(0),
    )?)
}
