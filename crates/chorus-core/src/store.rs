//! Top-level handle: owns the sqlite connection and applies pragmas/migrations
//! on open.

use crate::{schema, Result};
use rusqlite::Connection;
use std::path::Path;

pub struct Store {
    pub(crate) conn: Connection,
}

/// How long a write waits for another connection's. Several turns write one
/// ledger at once, each in short transactions.
const WRITE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A transaction that takes the write lock at once. One that starts by
/// reading and only then writes fails with "database is locked" the moment
/// another connection has written in between, however long the busy timeout.
pub(crate) fn write_tx(c: &Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)
}

impl Store {
    /// Open (creating if needed) a database file on disk, in WAL mode.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(WRITE_WAIT)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        schema::migrate(&conn)?;
        Ok(Self { conn })
    }

    /// Open an existing database for reading only, with no pragmas and no
    /// migration. This is the shell's second handle: in WAL mode it reads
    /// while a turn on the main handle writes, so panels can pull deltas
    /// mid-turn without touching the queue that turn holds (CLAUDE.md 7.7).
    pub fn open_read_only(path: &Path) -> Result<Self> {
        use rusqlite::OpenFlags;
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(250))?;
        Ok(Self { conn })
    }

    /// Open a private, in-memory database. Useful for tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        // WAL is meaningless (and rejected) for `:memory:` databases.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        schema::migrate(&conn)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}
