//! Chorus CLI internals, exposed as a library so integration tests (and a
//! future UniFFI shell) can drive the Session Engine directly.

pub mod accounts;
pub mod versions;
pub mod agents;
pub mod child_verify;
pub mod drafts;
pub mod inspector;
pub mod limits;
pub mod live;
pub mod login;
pub mod metrics;
pub mod orchestra;
pub mod session;
pub mod taint_gate;
pub mod turns;
pub use chorus_acp::{cancel_active, sandbox, set_push_sink, shutdown, Push};

/// The shell's Stop button: end the turn session `sess` of the ledger at `db`
/// is running or waiting to run, with the children it started. Every other
/// session keeps working. Returns whether anything was stopped.
pub fn stop_session(db: &std::path::Path, sess: i64) -> anyhow::Result<bool> {
    use chorus_core::agent_control as ac;
    anyhow::ensure!(db.exists(), "no store at {}", db.display());
    let store = chorus_core::Store::open(db)?;
    let turn = turns::stop(&ac::db_key(store.conn()), sess);
    let mut stopped = turn.is_some();
    for s in std::iter::once(sess).chain(turn.unwrap_or_default()) {
        stopped |= ac::stop_running_children(store.conn(), s)? > 0;
    }
    Ok(stopped)
}
