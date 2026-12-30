//! A thin C ABI over the Session Engine, for the native shells.
//!
//! Design rule 2.3: no logic lives above this line. Every function here
//! either marshals a call into `chorus_cli::session` or shapes its result
//! as JSON. The Swift (and later C#) side only draws and forwards input.
//!
//! Contract:
//!   - Strings in are borrowed `const char*` (UTF-8, NUL-terminated).
//!   - Strings out are owned `char*` the caller must pass to
//!     `chorus_string_free`. They are always JSON: `{"ok":true,...}` or
//!     `{"ok":false,"error":"..."}`.
//!   - `ChorusEngine*` is opaque; free it with `chorus_engine_free`.
//!   - Every call is blocking. The shell calls off its main thread.

use chorus_cli::session::{Policy, Session};
use chorus_core::attachments::{Attachment, MAX_FILE_BYTES};
use chorus_core::handoff::HandoffReason;
use chorus_core::integration_catalog;
use chorus_core::router::{CandidateSet, RoutePreset, Router, RouterConfig, TaskSummary};
use serde::Serialize;
use std::ffi::{c_char, c_int, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

mod composer;

/// For each installed tool Chorus manages: the installed version and the one
/// its official registry offers now, for the app's "update available" notice.
/// Reaches PyPI, npm, git or Homebrew, so call it off the main thread.
#[no_mangle]
pub extern "C" fn chorus_catalog_latest_json() -> *mut c_char {
    match catch_unwind(integration_catalog::latest_versions) {
        Ok(Ok(list)) => out(serde_json::json!({"ok": true, "entries": list}).to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog latest"),
    }
}

/// Each provider's CLI and ACP bridge: installed version, the latest one
/// upstream offers, and the command that updates the CLI. Reaches npm and
/// Homebrew, so call it off the main thread.
#[no_mangle]
pub extern "C" fn chorus_provider_versions_json() -> *mut c_char {
    match catch_unwind(chorus_cli::versions::report) {
        Ok(list) => out(serde_json::json!({"ok": true, "providers": list}).to_string()),
        Err(_) => err("panic in provider versions"),
    }
}

/// Update one provider's bridge (`claude`, `codex`) to npm's latest.
///
/// # Safety
/// `agent` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_bridge_update_json(agent: *const c_char) -> *mut c_char {
    let Some(agent) = borrow(agent) else {
        return err("agent must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| chorus_cli::versions::update_bridge(agent))) {
        Ok(Ok(dir)) => out(serde_json::json!({"ok": true, "dir": dir}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in bridge update"),
    }
}

/// Curated catalog and user/project state, without reading any secret values.
/// A project path is used only to scope enabled integrations.
///
/// # Safety
/// `project` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_catalog_list_json(project: *const c_char) -> *mut c_char {
    let Some(project) = borrow(project) else {
        return err("project must be valid UTF-8");
    };
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        // Entries pulled from the catalog are cleared before listing, so an
        // old install never lingers in a project. A failure here is reported
        // with the list rather than hiding the whole catalog.
        let (retired_cleared, retired_error) = match integration_catalog::forget_retired() {
            Ok(ids) => (ids, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        let state = integration_catalog::load_state().map_err(|e| e.to_string())?;
        let enabled =
            integration_catalog::enabled_for(Path::new(project)).map_err(|e| e.to_string())?;
        let enabled: std::collections::BTreeSet<&str> =
            enabled.iter().map(|entry| entry.id).collect();
        let entries: Vec<_> = integration_catalog::catalog().iter().map(|entry| {
            let installed = integration_catalog::current_record(entry, &state);
            let installed = installed.as_ref();
            serde_json::json!({
                "id": entry.id, "title": entry.title, "source": entry.source,
                "maintainer": entry.maintainer, "license": entry.license,
                "modes": entry.modes,
                "required_runtimes": entry.required_runtimes, "actions": entry.actions,
                "project_access": entry.project_access, "network": entry.network,
                "secret_names": entry.secret_names, "installed": installed,
                "installed_method": installed.map(|record| record.method),
                "brew_formula": (entry.recipe.method == integration_catalog::InstallMethod::Homebrew).then_some(entry.recipe.package),
                "missing_installer": integration_catalog::missing_installer(entry),
                "enabled": enabled.contains(entry.id),
                "can_remove": true,
            })
        }).collect();
        Ok(serde_json::json!({"ok":true,"entries":entries,
            "retired_cleared":retired_cleared,"retired_error":retired_error}))
    }));
    match result {
        Ok(Ok(value)) => out(value.to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog list"),
    }
}

/// `action`: install, update, remove, enable, or disable. Install/update use
/// Chorus-owned paths and the catalog's approved recipe.
///
/// # Safety
/// All pointers must point to valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_catalog_action_json(
    project: *const c_char,
    id: *const c_char,
    action: *const c_char,
) -> *mut c_char {
    let (Some(project), Some(id), Some(action)) = (borrow(project), borrow(id), borrow(action))
    else {
        return err("catalog action arguments must be valid UTF-8");
    };
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        integration_catalog::perform(action, id, Path::new(project)).map_err(|e| e.to_string())
    }));
    match result {
        Ok(Ok(())) => out("{\"ok\":true}".to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog action"),
    }
}

/// What `action` would create, change or remove. Same arguments as
/// `chorus_catalog_action_json`; nothing is touched.
///
/// # Safety
/// All pointers must point to valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_catalog_plan_json(
    project: *const c_char,
    id: *const c_char,
    action: *const c_char,
) -> *mut c_char {
    let (Some(project), Some(id), Some(action)) = (borrow(project), borrow(id), borrow(action))
    else {
        return err("catalog plan arguments must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        integration_catalog::plan(id, action, Path::new(project))
    })) {
        Ok(Ok(plan)) => out(serde_json::json!({"ok":true,"plan":plan}).to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog plan"),
    }
}

/// Dashboard data for one installed integration, scoped to `project`.
///
/// # Safety
/// All pointers must point to valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_catalog_dashboard_json(
    project: *const c_char,
    id: *const c_char,
) -> *mut c_char {
    let (Some(project), Some(id)) = (borrow(project), borrow(id)) else {
        return err("dashboard arguments must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        integration_catalog::dashboard(id, Path::new(project))
    })) {
        Ok(Ok(d)) => out(serde_json::json!({"ok":true,"dashboard":d}).to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog dashboard"),
    }
}

/// Run one of an integration's `run` actions. The shell must have shown the
/// action's `effects` and got a yes first.
///
/// # Safety
/// All pointers must point to valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_catalog_run_json(
    project: *const c_char,
    id: *const c_char,
    key: *const c_char,
) -> *mut c_char {
    let (Some(project), Some(id), Some(key)) = (borrow(project), borrow(id), borrow(key)) else {
        return err("run arguments must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        integration_catalog::run_action(id, key, Path::new(project))
    })) {
        Ok(Ok(result)) => out(serde_json::json!({"ok":true,"result":result}).to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in catalog run"),
    }
}

/// Position of the running catalog action, or `{"ok":true,"progress":null}`.
#[no_mangle]
pub extern "C" fn chorus_catalog_progress_json() -> *mut c_char {
    out(serde_json::json!({"ok":true,"progress":integration_catalog::progress()}).to_string())
}

/// Opaque handle. One per open session.
pub struct ChorusEngine {
    session: Session,
    /// "Allow for this session" answers — per open session, memory only.
    grants: chorus_cli::session::PermissionGrants,
    open: OpenBase,
}

/// Checkpoint bases of every open session: a prune started from one session
/// must keep what the others diff against.
static OPEN_BASES: std::sync::Mutex<std::collections::BTreeMap<u64, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn open_bases() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<u64, String>> {
    OPEN_BASES.lock().unwrap_or_else(|p| p.into_inner())
}

/// One session's entry in `OPEN_BASES`, gone when its handle is freed.
struct OpenBase(u64);

impl OpenBase {
    fn new(sha: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let b = Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        b.set(sha);
        b
    }

    fn set(&self, sha: &str) {
        open_bases().insert(self.0, sha.to_string());
    }
}

impl Drop for OpenBase {
    fn drop(&mut self) {
        open_bases().remove(&self.0);
    }
}

/// The shell runs several sessions; keep it within this machine's memory
/// unless it already chose a limit with `chorus_set_turn_limit`.
fn default_turn_limit() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| chorus_cli::turns::set_limit(chorus_cli::turns::default_limit()));
}

impl ChorusEngine {
    fn new(mut session: Session) -> Self {
        session.set_keep_agents(true);
        default_turn_limit();
        let open = OpenBase::new(session.checkpoint_base());
        Self {
            session,
            grants: Default::default(),
            open,
        }
    }
}

// ---- string helpers ---------------------------------------------------

unsafe fn borrow<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

unsafe fn borrow_optional<'a>(p: *const c_char) -> Result<Option<&'a str>, &'static str> {
    if p.is_null() {
        return Ok(None);
    }
    CStr::from_ptr(p)
        .to_str()
        .map(Some)
        .map_err(|_| "string must be valid UTF-8")
}

unsafe fn borrow_bytes<'a>(p: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if p.is_null() || len > isize::MAX as usize {
        return None;
    }
    Some(std::slice::from_raw_parts(p, len))
}

unsafe fn borrow_attachment_ids(p: *const c_char) -> Result<Vec<i64>, &'static str> {
    let json = borrow(p).ok_or("attachment_ids must be a non-null UTF-8 JSON array")?;
    if json.len() > 1024 {
        return Err("attachment_ids JSON exceeds 1024 bytes");
    }
    let ids: Vec<i64> = serde_json::from_str(json)
        .map_err(|_| "attachment_ids must be a JSON array of integers")?;
    if ids.len() > 5 {
        return Err("at most five attachments may be sent in one message");
    }
    Ok(ids)
}

/// A preset name from the caller; null, empty or unknown means Balanced.
unsafe fn borrow_preset(p: *const c_char) -> RoutePreset {
    borrow(p).and_then(RoutePreset::parse).unwrap_or_default()
}

/// Run the local-only router against JSON task/candidate inputs.
///
/// Candidates without a `tier` get one from the curated table in
/// `chorus_cli::agents::model_tier`; names it does not know keep `None` and
/// the router guesses from the name.
///
/// # Safety
/// The first three arguments must be valid NUL-terminated UTF-8 strings.
/// `preset` may be null (Balanced).
#[no_mangle]
pub unsafe extern "C" fn chorus_route_json(
    task_json: *const c_char,
    candidates_json: *const c_char,
    model: *const c_char,
    preset: *const c_char,
) -> *mut c_char {
    let (Some(task_json), Some(candidates_json), Some(model)) =
        (borrow(task_json), borrow(candidates_json), borrow(model))
    else {
        return err("task_json, candidates_json, and model must be valid UTF-8");
    };
    let preset = borrow_preset(preset);
    if task_json.len() > 512 * 1024 || candidates_json.len() > 512 * 1024 {
        return err("router JSON inputs must each be at most 512 KiB");
    }
    match catch_unwind(AssertUnwindSafe(|| {
        let task: TaskSummary =
            serde_json::from_str(task_json).map_err(|e| format!("invalid task_json: {e}"))?;
        let mut candidates: CandidateSet = serde_json::from_str(candidates_json)
            .map_err(|e| format!("invalid candidates_json: {e}"))?;
        for candidate in &mut candidates.candidates {
            if candidate.tier.is_none() {
                candidate.tier = chorus_cli::agents::model_tier(&candidate.model);
            }
        }
        let router = Router::new(RouterConfig::local(model).with_preset(preset))
            .map_err(|e| format!("invalid router configuration: {e}"))?;
        let route = router.route_with_fallback(&task, &candidates);
        // Measured outcomes (L4) may swap in a better-proven candidate of the
        // same cost tier. Any trouble opening the store leaves the proposal as is.
        Ok::<_, String>(match (route, open_router_store(None)) {
            (chorus_core::router::RouteResult::Proposal(p), Ok(store)) => {
                chorus_core::router::RouteResult::Proposal(chorus_core::outcomes::refine_proposal(
                    store.conn(),
                    &task,
                    &candidates,
                    p,
                ))
            }
            (route, _) => route,
        })
    })) {
        Ok(Ok(route)) => out(serde_json::json!({"ok":true,"route":route}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in route_json"),
    }
}

/// Discover locally installed Ollama models for router setup.
///
/// # Safety
/// `model` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_router_models_json(model: *const c_char) -> *mut c_char {
    let Some(model) = borrow(model) else {
        return err("model must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let router = Router::new(RouterConfig::local(model)).map_err(|error| error.to_string())?;
        router.discover_models().map_err(|error| error.message)
    })) {
        Ok(Ok(models)) => out(serde_json::json!({"ok":true,"models":models}).to_string()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in router model discovery"),
    }
}

/// Pull one named model from local Ollama for router setup.
///
/// # Safety
/// `model` must point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_router_pull_json(model: *const c_char) -> *mut c_char {
    let Some(model) = borrow(model) else {
        return err("model must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let router = Router::new(RouterConfig::local(model)).map_err(|error| error.to_string())?;
        router.pull_model(model)
    })) {
        Ok(Ok(())) => out("{\"ok\":true}".to_owned()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in router model pull"),
    }
}

/// List curated local models and their installation/disk status.
///
/// # Safety
/// No pointer arguments. The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_model_manager_list_json() -> *mut c_char {
    match catch_unwind(AssertUnwindSafe(|| {
        let mgr = chorus_core::model_manager::ModelManager::new();
        let models: Vec<_> = chorus_core::model_manager::ModelManager::curated_models()
            .into_iter()
            .map(|spec| mgr.status(&spec))
            .collect();
        serde_json::to_string(&serde_json::json!({
            "ok": true,
            "models": models
        }))
    })) {
        Ok(Ok(json)) => out(json),
        Ok(Err(e)) => err(e.to_string()),
        Err(_) => err("panic in model_manager_list"),
    }
}

/// Finalize a downloaded temp file into Chorus local models storage.
///
/// # Safety
/// `temp_path` and `model_id` must point to valid UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_model_manager_finalize_json(
    temp_path: *const c_char,
    model_id: *const c_char,
) -> *mut c_char {
    let Some(temp_path) = borrow(temp_path) else {
        return err("temp_path must be valid UTF-8");
    };
    let Some(model_id) = borrow(model_id) else {
        return err("model_id must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let mgr = chorus_core::model_manager::ModelManager::new();
        let spec =
            chorus_core::model_manager::ModelManager::find_spec(model_id).ok_or_else(|| {
                chorus_core::error::ChorusError::Invalid(format!("unknown model id: {model_id}"))
            })?;
        let path = mgr.finalize_download(std::path::Path::new(temp_path), &spec)?;
        Ok::<_, chorus_core::error::ChorusError>(
            serde_json::json!({
                "ok": true,
                "path": path.to_string_lossy().to_string()
            })
            .to_string(),
        )
    })) {
        Ok(Ok(json)) => out(json),
        Ok(Err(e)) => err(e.to_string()),
        Err(_) => err("panic in model_manager_finalize"),
    }
}

/// Delete a model file from disk to reclaim storage.
///
/// # Safety
/// `model_id` must point to a valid UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_model_manager_delete_json(model_id: *const c_char) -> *mut c_char {
    let Some(model_id) = borrow(model_id) else {
        return err("model_id must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let mgr = chorus_core::model_manager::ModelManager::new();
        let spec =
            chorus_core::model_manager::ModelManager::find_spec(model_id).ok_or_else(|| {
                chorus_core::error::ChorusError::Invalid(format!("unknown model id: {model_id}"))
            })?;
        let deleted = mgr.delete_model(&spec)?;
        Ok::<_, chorus_core::error::ChorusError>(
            serde_json::json!({
                "ok": true,
                "deleted": deleted
            })
            .to_string(),
        )
    })) {
        Ok(Ok(json)) => out(json),
        Ok(Err(e)) => err(e.to_string()),
        Err(_) => err("panic in model_manager_delete"),
    }
}

fn out(s: String) -> *mut c_char {
    CString::new(s).unwrap_or_default().into_raw()
}

#[derive(Serialize)]
struct Err_<'a> {
    ok: bool,
    error: &'a str,
}

fn err(msg: impl std::fmt::Display) -> *mut c_char {
    out(serde_json::to_string(&Err_ {
        ok: false,
        error: &msg.to_string(),
    })
    .unwrap())
}

/// Free a string returned by any `chorus_*` function.
///
/// # Safety
/// `p` must be a pointer previously returned by this library, and must not
/// be used again after this call.
#[no_mangle]
pub unsafe extern "C" fn chorus_string_free(p: *mut c_char) {
    if !p.is_null() {
        drop(CString::from_raw(p));
    }
}

// ---- engine lifecycle ----------------------------------------------

/// Open (creating if needed) a store and start a new session.
/// Returns `NULL` on failure.
///
/// # Safety
/// `db_path`, `cwd`, `title` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_engine_open(
    db_path: *const c_char,
    cwd: *const c_char,
    title: *const c_char,
) -> *mut ChorusEngine {
    let run = || -> Option<ChorusEngine> {
        let db = PathBuf::from(borrow(db_path)?);
        let cwd = PathBuf::from(borrow(cwd)?);
        let title = borrow(title)?;
        let session = Session::create(&db, &cwd, title).ok()?;
        Some(ChorusEngine::new(session))
    };
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Some(e)) => Box::into_raw(Box::new(e)),
        _ => std::ptr::null_mut(),
    }
}

/// Reattach to an existing session by id. Returns `NULL` on failure.
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_engine_reopen(
    db_path: *const c_char,
    session_id: i64,
) -> *mut ChorusEngine {
    let run = || -> Option<ChorusEngine> {
        let db = PathBuf::from(borrow(db_path)?);
        let mut session = Session::open(&db, session_id).ok()?;
        if let Some(preset) = remembered_preset(&session) {
            session.set_route_preset(preset);
        }
        Some(ChorusEngine::new(session))
    };
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Some(e)) => Box::into_raw(Box::new(e)),
        _ => std::ptr::null_mut(),
    }
}

// ---- drafts: a new session has no row until its first message ------

fn drafts() -> &'static std::sync::Mutex<chorus_cli::drafts::DraftBook> {
    static BOOK: std::sync::OnceLock<std::sync::Mutex<chorus_cli::drafts::DraftBook>> =
        std::sync::OnceLock::new();
    BOOK.get_or_init(Default::default)
}

/// ✎ / "session ใหม่": the draft for `cwd`, reusing an unsent one. Writes
/// nothing — no row, no store, no snapshot.
/// JSON: {"ok":true,"draft":{"id":N,"db":"...","cwd":"..."},"reused":bool}
///
/// # Safety
/// `db_path` and `cwd` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_draft_open(db_path: *const c_char, cwd: *const c_char) -> *mut c_char {
    let (Some(db), Some(cwd)) = (borrow(db_path), borrow(cwd)) else {
        return err("db_path/cwd must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        let mut book = drafts().lock().map_err(|_| "draft book poisoned")?;
        Ok::<_, &str>(book.open(Path::new(db), Path::new(cwd)))
    }));
    match r {
        Ok(Ok(o)) => out(
            serde_json::json!({
                "ok": true,
                "draft": {
                    "id": o.draft.id,
                    "db": o.draft.db.to_string_lossy(),
                    "cwd": o.draft.cwd.to_string_lossy(),
                },
                "reused": o.reused,
            })
            .to_string(),
        ),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in draft_open"),
    }
}

/// The first message of a draft: create its session and return an engine
/// for it, like `chorus_engine_open`. NULL on failure; the draft then stays
/// so the send can be retried.
///
/// # Safety
/// `title` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_draft_commit(draft_id: u64, title: *const c_char) -> *mut ChorusEngine {
    let run = || -> Option<ChorusEngine> {
        let title = borrow(title)?;
        let session = drafts().lock().ok()?.commit(draft_id, title).ok()?;
        Some(ChorusEngine::new(session))
    };
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Some(e)) => Box::into_raw(Box::new(e)),
        _ => std::ptr::null_mut(),
    }
}

/// Sessions in `db_path` with nothing in them (no event, attachment, fork or
/// child), for the "ลบ session ที่ว่าง" confirmation. `keep` (the open
/// session, or -1) is never listed. JSON: {"ok":true,"ids":[N,...]}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_empty_sessions(db_path: *const c_char, keep: i64) -> *mut c_char {
    empty_sessions_call(db_path, keep, false)
}

/// Delete what `chorus_empty_sessions` lists, re-checked in one transaction.
/// JSON: {"ok":true,"ids":[deleted ids]}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_delete_empty_sessions(db_path: *const c_char, keep: i64) -> *mut c_char {
    empty_sessions_call(db_path, keep, true)
}

unsafe fn empty_sessions_call(db_path: *const c_char, keep: i64, delete: bool) -> *mut c_char {
    let Some(db) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    // A project folder with no store yet has nothing to clean.
    if !Path::new(db).exists() {
        return out(serde_json::json!({ "ok": true, "ids": [] }).to_string());
    }
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<i64>, String> {
        let store = chorus_core::store::Store::open(Path::new(db)).map_err(|e| e.to_string())?;
        // A new session writes its first message only once its turn may start.
        let mut keep_ids = chorus_cli::turns::sessions_in(&chorus_core::agent_control::db_key(store.conn()));
        keep_ids.push(keep);
        let keep = keep_ids;
        Ok(if delete {
            chorus_cli::session::delete_empty_sessions(Path::new(db), &keep).map_err(|e| format!("{e:#}"))?
        } else {
            chorus_core::session_cleanup::empty_sessions(store.conn(), &keep).map_err(|e| e.to_string())?
        })
    }));
    match r {
        Ok(Ok(ids)) => out(serde_json::json!({ "ok": true, "ids": ids }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in empty_sessions"),
    }
}

/// Free an engine handle.
///
/// # Safety
/// `e` must be a handle from `chorus_engine_open`/`_reopen`, not freed before.
#[no_mangle]
pub unsafe extern "C" fn chorus_engine_free(e: *mut ChorusEngine) {
    if !e.is_null() {
        drop(Box::from_raw(e));
    }
}

/// The session's numeric id.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_engine_session_id(e: *const ChorusEngine) -> i64 {
    match e.as_ref() {
        Some(e) => e.session.session_id(),
        None => -1,
    }
}

// ---- attachments -----------------------------------------------------

/// Import original bytes and optional locally prepared text or image data.
/// The prepared values are mutually exclusive. `normalized_image_mime == NULL`
/// means there is no normalized image; `derived_text == NULL` means no text.
///
/// # Safety
/// `e` must be live; `name` valid UTF-8; each non-empty byte range must be
/// readable for its stated length; optional strings must be valid UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_import_attachment(
    e: *mut ChorusEngine,
    name: *const c_char,
    media_type: *const c_char,
    bytes: *const u8,
    bytes_len: usize,
    derived_text: *const c_char,
    normalized_image: *const u8,
    normalized_image_len: usize,
    normalized_image_mime: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let Some(name) = borrow(name) else {
        return err("name must be valid UTF-8");
    };
    let media_type = match borrow_optional(media_type) {
        Ok(v) => v,
        Err(e) => return err(e),
    };
    let derived_text = match borrow_optional(derived_text) {
        Ok(v) => v,
        Err(e) => return err(e),
    };
    let normalized_image_mime = match borrow_optional(normalized_image_mime) {
        Ok(v) => v,
        Err(e) => return err(e),
    };
    if bytes_len > MAX_FILE_BYTES {
        return err("attachment exceeds 20 MiB");
    }
    if normalized_image_len > MAX_FILE_BYTES {
        return err("normalized image exceeds 20 MiB");
    }
    if derived_text.is_some_and(|s| s.len() > MAX_FILE_BYTES) {
        return err("prepared text exceeds 20 MiB");
    }
    if (normalized_image_mime.is_some()) != (normalized_image_len > 0)
        || (normalized_image_len > 0 && normalized_image.is_null())
        || (normalized_image_mime.is_none() && !normalized_image.is_null())
    {
        return err("normalized image MIME type and bytes must be provided together");
    }
    let Some(bytes) = borrow_bytes(bytes, bytes_len) else {
        return err("invalid attachment byte pointer or length");
    };
    let normalized_image_bytes = if normalized_image_mime.is_some() {
        let Some(data) = borrow_bytes(normalized_image, normalized_image_len) else {
            return err("invalid normalized image byte pointer or length");
        };
        Some(data)
    } else {
        None
    };

    match catch_unwind(AssertUnwindSafe(|| {
        engine.session.import_attachment(
            name,
            media_type,
            bytes,
            derived_text,
            normalized_image_mime.zip(normalized_image_bytes),
        )
    })) {
        Ok(Ok(a)) => {
            out(serde_json::json!({"ok":true,"attachment":attachment_json(&a)}).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in import_attachment"),
    }
}

/// List this session's staged, sent, and deleted attachment metadata.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_attachments(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.list_attachments())) {
        Ok(Ok(rows)) => {
            let attachments: Vec<_> = rows.iter().map(attachment_json).collect();
            out(serde_json::json!({"ok":true,"attachments":attachments}).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in list_attachments"),
    }
}

/// Tombstone an attachment owned by this session.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_delete_attachment(
    e: *const ChorusEngine,
    attachment_id: i64,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        engine.session.delete_attachment(attachment_id)
    })) {
        Ok(Ok(())) => out(serde_json::json!({"ok":true}).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in delete_attachment"),
    }
}

// ---- turns ---------------------------------------------------------

#[derive(Serialize)]
struct TurnJson {
    ok: bool,
    user_seq: i64,
    agent_event_count: usize,
    message: String,
    context_used: Option<i64>,
    context_window: Option<i64>,
    stop_reason: String,
}

#[derive(Serialize)]
struct AttachmentJson<'a> {
    id: i64,
    name: &'a str,
    media_type: &'a str,
    size: i64,
    status: &'a str,
    readable: bool,
    event_seq: Option<i64>,
}

fn attachment_json(a: &Attachment) -> AttachmentJson<'_> {
    let readable = a.status != "deleted"
        && (a.prepared_hash.is_some()
            || a.media_type.starts_with("image/")
            || a.media_type.starts_with("text/")
            || a.media_type == "application/json"
            || a.media_type.ends_with("+json")
            || a.media_type.ends_with("+xml"));
    AttachmentJson {
        id: a.id,
        name: &a.name,
        media_type: &a.media_type,
        size: a.size,
        status: &a.status,
        readable,
        event_seq: a.event_seq,
    }
}

fn turn_json(t: chorus_cli::session::TurnReport) -> TurnJson {
    TurnJson {
        ok: true,
        user_seq: t.user_seq,
        agent_event_count: t.agent_seqs.len(),
        message: t.message,
        context_used: t.context_used,
        context_window: t.context_window,
        stop_reason: t.stop_reason,
    }
}

/// Run one turn. `allow` != 0 approves the agent's permission requests.
/// Returns JSON (see `TurnJson` / error shape).
///
/// # Safety
/// `e` must be a live handle; `agent`, `prompt` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_turn(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agent), Some(prompt)) = (borrow(agent), borrow(prompt)) else {
        return err("agent/prompt must be valid UTF-8");
    };
    let policy = Policy::from_level(allow);

    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.run_turn(agent, "openai", prompt, policy)
    }));
    match r {
        Ok(Ok(t)) => out(serde_json::to_string(&TurnJson {
            ok: true,
            user_seq: t.user_seq,
            agent_event_count: t.agent_seqs.len(),
            message: t.message,
            context_used: t.context_used,
            context_window: t.context_window,
            stop_reason: t.stop_reason,
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_turn"),
    }
}

/// Run one turn with a JSON array of session attachment IDs. Existing text-only
/// callers should continue using `chorus_run_turn`.
///
/// # Safety
/// `e` must be live; `agent`, `prompt`, and `attachment_ids_json` must be
/// valid NUL-terminated UTF-8 strings. The IDs argument must encode an array.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_turn_with_attachments(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agent), Some(prompt)) = (borrow(agent), borrow(prompt)) else {
        return err("agent/prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let policy = Policy::from_level(allow);
    match catch_unwind(AssertUnwindSafe(|| {
        engine
            .session
            .run_turn_with_attachments(agent, "openai", prompt, policy, &attachment_ids)
    })) {
        Ok(Ok(t)) => out(serde_json::to_string(&turn_json(t)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_turn_with_attachments"),
    }
}

/// The ask handed to the shell. `agent` is the agent this turn runs on — the
/// one actually asking — so the dialog never names whatever the composer
/// happens to have selected.
fn ask_payload(agent: &str, ask: &chorus_cli::session::PermissionAsk) -> String {
    serde_json::json!({
        "agent": agent, "tool": ask.tool, "kind": ask.kind, "detail": ask.detail,
        // Why this ask is stricter than usual (E2); `null` for an ordinary one.
        "tainted": ask.tainted_by,
    })
    .to_string()
}

/// The callback's answer that also covers the same request for the rest of
/// the session. `1` (or any other non-zero) allows once, `0` denies.
const ALLOW_FOR_SESSION: c_int = 2;

/// Where an answered permission is written down: the open session's thread.
#[derive(Clone)]
struct Thread {
    db: Option<PathBuf>,
    sess: i64,
}

impl Thread {
    fn of(session: &Session) -> Self {
        Thread { db: session.db_path(), sess: session.session_id() }
    }

    /// On a connection of its own: the session's is busy running the turn.
    fn note(&self, kind: &str, agent: &str, title: &str, tool: &str, code: c_int) {
        let Some(store) = self.db.as_deref().and_then(|p| chorus_core::store::Store::open(p).ok()) else {
            return;
        };
        let answer = match code {
            0 => "deny",
            ALLOW_FOR_SESSION => "session",
            _ => "once",
        };
        // A command can be a whole script; the thread needs to name it.
        let title: String = title.chars().take(600).collect();
        chorus_core::journal::note_asked(
            store.conn(),
            self.sess,
            &chorus_core::journal::Asked { kind, agent, title: &title, tool, answer, ..Default::default() },
        );
    }
}

/// Ask the shell unless this session already said "always" to the same
/// request. The grant lives here, not in the shell: the shell only draws.
fn ask_with_grants(
    grants: &mut chorus_cli::session::PermissionGrants,
    agent: &str,
    ask: &chorus_cli::session::PermissionAsk,
    callback: PermissionCallback,
    ctx_usize: usize,
    thread: &Thread,
) -> chorus_cli::session::Permission {
    if grants.allows(ask) {
        return chorus_cli::session::Permission::Allow;
    }
    let mut shown: serde_json::Value = serde_json::from_str(&ask_payload(agent, ask)).unwrap_or_default();
    let phone = {
        let text = |k: &str| shown[k].as_str().unwrap_or_default().to_string();
        let (tool, detail) = (text("tool"), text("detail"));
        let title = if detail.is_empty() { tool } else { detail };
        let on_phone = chorus_daemon::mobile::Ask {
            kind: "permission", agent: agent.into(), title, detail: text("tainted"), ..Default::default()
        };
        PhoneAsk::new(thread, &mut shown, on_phone)
    };
    let c = CString::new(shown.to_string()).unwrap_or_default();
    let code = callback(ctx_usize as *mut std::ffi::c_void, c.as_ptr());
    drop(phone);
    let text = |k: &str| shown[k].as_str().unwrap_or_default();
    let title = if text("detail").is_empty() { text("tool") } else { text("detail") };
    thread.note("permission", agent, title, text("tool"), code);
    match code {
        0 => chorus_cli::session::Permission::Deny,
        ALLOW_FOR_SESSION => {
            grants.grant(ask);
            chorus_cli::session::Permission::Allow
        }
        _ => chorus_cli::session::Permission::Allow,
    }
}

/// A permission callback: given the ask as JSON
/// (`{"agent":"...","tool":"...","kind":"...","detail":"..."}`), return
/// `0` to deny, `1` to allow once, `2` to allow the same request for the
/// rest of the session.
/// Called on the same thread as `chorus_run_turn_interactive` (which the
/// shell already runs off its main thread) — the shell hops to its UI,
/// shows a dialog, and blocks here until the user answers.
pub type PermissionCallback =
    extern "C" fn(ctx: *mut std::ffi::c_void, ask_json: *const c_char) -> c_int;

/// Run one turn, routing every permission request to `callback`.
///
/// # Safety
/// `e` live; `agent`/`prompt` valid UTF-8; `callback` a valid function
/// pointer for the duration of the call; `ctx` whatever the callback expects.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_turn_interactive(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
    callback: PermissionCallback,
    ctx: *mut std::ffi::c_void,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agent), Some(prompt)) = (borrow(agent), borrow(prompt)) else {
        return err("agent/prompt must be valid UTF-8");
    };

    let ctx_usize = ctx as usize; // move a Copy value into the closure
    let thread = Thread::of(&engine.session);
    let asked = thread.clone();
    let grants = &mut engine.grants;
    let mut decide = |ask: &chorus_cli::session::PermissionAsk| {
        ask_with_grants(grants, agent, ask, callback, ctx_usize, &thread)
    };

    engine
        .session
        .set_computer_asker(Some(computer_asker(agent, callback, ctx_usize, asked)));
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine
            .session
            .run_turn_decide(agent, "openai", prompt, &mut decide)
    }));
    engine.session.set_computer_asker(None);
    match r {
        Ok(Ok(t)) => out(serde_json::to_string(&TurnJson {
            ok: true,
            user_seq: t.user_seq,
            agent_event_count: t.agent_seqs.len(),
            message: t.message,
            context_used: t.context_used,
            context_window: t.context_window,
            stop_reason: t.stop_reason,
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_turn_interactive"),
    }
}

/// Interactive turn with a JSON array of session attachment IDs.
///
/// # Safety
/// `e` must be live; strings must be valid NUL-terminated UTF-8; `callback`
/// must be non-null and valid for the duration of this call; `ctx` is owned
/// by the caller.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_turn_interactive_with_attachments(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
    callback: Option<PermissionCallback>,
    ctx: *mut std::ffi::c_void,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agent), Some(prompt)) = (borrow(agent), borrow(prompt)) else {
        return err("agent/prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let Some(callback) = callback else {
        return err("null permission callback");
    };
    let ctx_usize = ctx as usize;
    let thread = Thread::of(&engine.session);
    let asked = thread.clone();
    let grants = &mut engine.grants;
    let mut decide = |ask: &chorus_cli::session::PermissionAsk| {
        ask_with_grants(grants, agent, ask, callback, ctx_usize, &thread)
    };
    engine
        .session
        .set_computer_asker(Some(computer_asker(agent, callback, ctx_usize, asked)));
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.run_turn_decide_with_attachments(
            agent,
            "openai",
            prompt,
            &attachment_ids,
            &mut decide,
        )
    }));
    engine.session.set_computer_asker(None);
    match r {
        Ok(Ok(t)) => out(serde_json::to_string(&turn_json(t)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_turn_interactive_with_attachments"),
    }
}

/// The app's normal turn (see `Session::run_auto`): `agents` is a relay chain
/// (comma-separated names), whatever the agent asks goes to `callback`, and a
/// provider at its limit hands over to the next name. JSON as
/// [`chorus_run_relay`].
///
/// # Safety
/// Same input and callback lifetime requirements as
/// [`chorus_run_turn_interactive_with_attachments`].
#[no_mangle]
pub unsafe extern "C" fn chorus_run_turn_auto(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
    callback: Option<PermissionCallback>,
    ctx: *mut std::ffi::c_void,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let Some(callback) = callback else {
        return err("null permission callback");
    };
    let specs = specs_from_csv(agents);
    let Some(first) = specs.first() else {
        return err("relay needs at least one agent");
    };
    let ctx_usize = ctx as usize;
    let thread = Thread::of(&engine.session);
    engine
        .session
        .set_computer_asker(Some(computer_asker(&first.name, callback, ctx_usize, thread.clone())));
    // The asker outlives this borrow of the engine, so the session's grants
    // move into it for the turn and come back after.
    let grants = std::sync::Arc::new(std::sync::Mutex::new(std::mem::take(&mut engine.grants)));
    let held = grants.clone();
    let ask: chorus_cli::session::AutoAsker = std::sync::Arc::new(move |agent, ask| {
        let mut grants = held.lock().unwrap_or_else(|e| e.into_inner());
        ask_with_grants(&mut grants, agent, ask, callback, ctx_usize, &thread)
    });
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.run_auto(&specs, prompt, &attachment_ids, ask)
    }));
    engine.grants = std::mem::take(&mut *grants.lock().unwrap_or_else(|e| e.into_inner()));
    engine.session.set_computer_asker(None);
    match r {
        Ok(Ok(rr)) => out(serde_json::to_string(&relay_json(rr)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_turn_auto"),
    }
}

// ---- transcript --------------------------------------------------

#[derive(Serialize)]
struct EventJson {
    seq: i64,
    kind: &'static str,
    actor: String,
    body: String,
    model_id: Option<String>,
    cost_usd: Option<f64>,
}

fn events_json(rows: Vec<chorus_cli::session::LabeledEvent>) -> Vec<EventJson> {
    rows.into_iter()
        .map(|(seq, kind, actor, body, model_id, cost_usd)| EventJson {
            seq,
            kind,
            actor,
            body,
            model_id,
            cost_usd,
        })
        .collect()
}

/// The whole session so far as a JSON array of events.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_transcript_json(e: *const ChorusEngine) -> *mut c_char {
    chorus_events_since(e, 0)
}

/// Only the events with `seq` greater than `after` — the delta a UI polls
/// so it pulls just what it hasn't rendered. Pass 0 for the whole session.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_events_since(e: *const ChorusEngine, after: i64) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| engine.session.events_since(after)));
    match r {
        Ok(Ok(rows)) => out(serde_json::to_string(&events_json(rows)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in transcript"),
    }
}

// ---- checkpoints -----------------------------------------------

/// The `{"ok","diff","test_files"}` JSON every working-diff getter returns.
/// `test_files` is the subset of changed paths that are tests, decided here
/// so the shell only draws the label (rule 2.3).
fn diff_json(diff: &str) -> String {
    serde_json::json!({
        "ok": true,
        "diff": diff,
        "test_files": chorus_core::checkpoint::test_files_in_diff(diff),
    })
    .to_string()
}

/// The workspace diff since the session base checkpoint.
/// JSON: {"ok":true,"diff":"...","test_files":["tests/x.rs"],"uncommitted":["src/a.rs"]}
/// `uncommitted` is null when the folder is not a git repo.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_working_diff(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let diff = catch_unwind(AssertUnwindSafe(|| engine.session.working_diff())).unwrap_or_default();
    let left = catch_unwind(AssertUnwindSafe(|| {
        chorus_core::gitflow::uncommitted(Path::new(engine.session.cwd()), &diff)
    }))
    .unwrap_or(None);
    let mut reply: serde_json::Value = serde_json::from_str(&diff_json(&diff)).unwrap_or_default();
    reply["uncommitted"] = serde_json::json!(left);
    out(reply.to_string())
}

/// Take a manual checkpoint. JSON: {"ok":true,"sha":"..."}
///
/// # Safety
/// `e` live; `message` valid NUL-terminated UTF-8 or NULL.
#[no_mangle]
pub unsafe extern "C" fn chorus_snapshot(
    e: *const ChorusEngine,
    message: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let msg = borrow(message).unwrap_or("manual checkpoint");
    match catch_unwind(AssertUnwindSafe(|| engine.session.snapshot(msg))) {
        Ok(Ok(sha)) => out(serde_json::json!({ "ok": true, "sha": sha }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in snapshot"),
    }
}

/// Reject a hunk selection: reverse-apply `patch` (only the rejected
/// hunks) to the workspace. JSON: {"ok":true}
///
/// # Safety
/// `e` live; `patch` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_reject_hunks(
    e: *const ChorusEngine,
    patch: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let Some(patch) = borrow(patch) else {
        return err("patch must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.reject_hunks(patch))) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in reject_hunks"),
    }
}

/// Roll the workspace back to `sha` (empty = the session base). Destructive.
/// JSON: {"ok":true}
///
/// # Safety
/// `e` live; `sha` valid NUL-terminated UTF-8 or NULL.
#[no_mangle]
pub unsafe extern "C" fn chorus_restore(e: *const ChorusEngine, sha: *const c_char) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let sha = borrow(sha).unwrap_or("");
    match catch_unwind(AssertUnwindSafe(|| engine.session.restore_to(sha))) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in restore"),
    }
}

// ---- memory ----------------------------------------------------

/// The memory inspector's data: approved facts + the pending proposal
/// queue. JSON: {"ok":true,"facts":["...", ...],"pending_count":N,
///               "pending":[{"id":N,"scope":N,"text":"...",
///                           "kind":"fact"|"lesson"|"retire","replaces":N|null,
///                           "evidence":"..."|null,"suspicious":bool}, ...]}
/// `pending_count` is the "รอคุณดู N ข้อ" badge; `kind`/`replaces`/`evidence`/
/// `suspicious` are additive (schema v9) and absent-safe for older shells.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_memory_state(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| engine.session.memory_state()));
    match r {
        Ok(Ok((facts, pending))) => {
            // Detail per entry comes from the queue itself; the tuple above
            // stays for its older callers.
            let detail = engine.session.memory_proposals().unwrap_or_default();
            out(serde_json::json!({
                "ok": true,
                "facts": facts,
                "pending_count": pending.len(),
                "pending": pending.iter().map(|(id, scope, text)| {
                    let d = detail.iter().find(|p| p.id == *id);
                    serde_json::json!({
                        "id": id, "scope": scope, "text": text,
                        "kind": d.map_or("fact", |p| p.kind.as_str()),
                        "replaces": d.and_then(|p| p.replaces),
                        "evidence": d.and_then(|p| p.evidence.clone()),
                        "suspicious": d.is_some_and(|p| p.suspicious),
                    })
                }).collect::<Vec<_>>(),
            })
            .to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in memory_state"),
    }
}

/// Approve (`decision` != 0) or reject a proposal by id. JSON: {"ok":true}
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_memory_review(
    e: *const ChorusEngine,
    proposal_id: i64,
    approve: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.review_proposal(proposal_id, approve != 0)
    }));
    match r {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in memory_review"),
    }
}

/// # Safety
/// Live engine and a NUL-terminated UTF-8 database path, on the engine queue.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_global_memory(e: *mut ChorusEngine, path: *const c_char) -> *mut c_char {
    let (Some(engine), Some(path)) = (e.as_mut(), borrow(path)) else {
        return err("invalid engine or path");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.set_global_memory(std::path::Path::new(path)))) {
        Ok(Ok(())) => out(r#"{"ok":true}"#.into()),
        Ok(Err(error)) => err(error),
        Err(_) => err("panic in set_global_memory"),
    }
}

/// # Safety
/// Called on the engine queue. A live engine is required for project actions.
/// The optional personal path and required JSON must be valid C strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_memory_center(
    e: *const ChorusEngine,
    personal_path: *const c_char,
    action_json: *const c_char,
) -> *mut c_char {
    let Some(json) = borrow(action_json) else { return err("invalid action") };
    match catch_unwind(AssertUnwindSafe(|| {
        let Ok(action) = serde_json::from_str(json) else { return err("invalid memory action") };
        let global = !personal_path.is_null();
        let change = if let Some(engine) = e.as_ref() {
            engine.session.memory_center(global, action).map_err(|error| error.to_string())
        } else if let Some(path) = borrow(personal_path) {
            chorus_core::Store::open(std::path::Path::new(path))
                .and_then(|store| chorus_core::memory_center::apply(store.conn(), 0, action))
                .map_err(|error| error.to_string())
        } else {
            return err("no active project");
        };
        match change {
            Ok(change) => out(serde_json::json!({"ok": true, "entries": change.entries, "added": change.added}).to_string()),
            Err(error) => err(error),
        }
    })) {
        Ok(result) => result,
        Err(_) => err("panic in memory_center"),
    }
}

/// # Safety
/// The optional T3 database path must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_memory_scan(t3_path: *const c_char) -> *mut c_char {
    let path = borrow(t3_path).map(std::path::Path::new);
    match catch_unwind(|| chorus_core::memory_scan::scan(&chorus_cli::accounts::session_roots(), path)) {
        Ok(scan) => out(serde_json::json!({"ok": true, "scan": scan}).to_string()),
        Err(_) => err("อ่านประวัติแชตไม่ได้"),
    }
}

/// # Safety
/// Live engine, with an agent ID and prompt as NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_memory_review(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
) -> *mut c_char {
    chorus_run_memory_team(e, agent, prompt, c"[]".as_ptr())
}

/// # Safety
/// Live engine and NUL-terminated UTF-8 strings, including a JSON array of account ids.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_memory_team(
    e: *mut ChorusEngine,
    agent: *const c_char,
    prompt: *const c_char,
    accounts: *const c_char,
) -> *mut c_char {
    let Some(workers) = borrow(accounts).and_then(|v| serde_json::from_str::<Vec<String>>(v).ok()) else {
        return err("invalid memory accounts");
    };
    let (Some(engine), Some(agent), Some(prompt)) = (e.as_mut(), borrow(agent), borrow(prompt)) else {
        return err("invalid memory review request");
    };
    let specs = specs_from_csv(agent);
    let [spec] = specs.as_slice() else { return err("memory review requires one agent") };
    match catch_unwind(AssertUnwindSafe(|| engine.session.run_memory_team(spec, prompt, &workers))) {
        Ok(Ok(turn)) => out(serde_json::to_string(&turn_json(turn)).unwrap()),
        Ok(Err(error)) => err(format!("{error:#}")),
        Err(_) => err("panic in memory review"),
    }
}

// ---- handoff ----------------------------------------------------

#[derive(Serialize)]
struct HandoffJson {
    ok: bool,
    handoff_seq: i64,
    from: String,
    to: String,
    brief_markdown: String,
    brief_json: String,
    echo_back: String,
    stop_reason: String,
}

/// Hand the session to `to`, building the brief from the ledger. `goal` is
/// required; `done_json` / `pending_json` are JSON string arrays (or NULL).
///
/// # Safety
/// `e` live; string args valid NUL-terminated UTF-8 or NULL where allowed.
#[no_mangle]
pub unsafe extern "C" fn chorus_handoff(
    e: *mut ChorusEngine,
    to: *const c_char,
    reason: *const c_char,
    goal: *const c_char,
    done_json: *const c_char,
    pending_json: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(to), Some(goal)) = (borrow(to), borrow(goal)) else {
        return err("to/goal must be valid UTF-8");
    };
    let reason = parse_reason(borrow(reason).unwrap_or("manual"));
    let done = parse_str_array(borrow(done_json));
    let pending = parse_str_array(borrow(pending_json));
    let policy = Policy::from_level(allow);

    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.handoff(
            to,
            "openai",
            reason,
            goal,
            done,
            pending,
            Vec::new(),
            String::new(),
            policy,
        )
    }));
    match r {
        Ok(Ok(h)) => out(serde_json::to_string(&HandoffJson {
            ok: true,
            handoff_seq: h.handoff_seq,
            from: h.from,
            to: h.to,
            brief_markdown: h.brief.render_markdown(),
            brief_json: h.brief.to_json(),
            echo_back: h.echo_back,
            stop_reason: h.stop_reason,
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in handoff"),
    }
}

// ---- relay + compare --------------------------------------------

fn specs_from_csv(csv: &str) -> Vec<chorus_cli::session::AgentSpec> {
    csv.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|name| {
            let provider = if name.contains("claude") {
                "anthropic"
            } else if name.contains("gemini")
                || name.contains("antigravity")
                || name.contains("agy")
            {
                "google"
            } else {
                "openai"
            };
            chorus_cli::session::AgentSpec::new(name, provider)
        })
        .collect()
}

#[derive(Serialize)]
struct RelayJson {
    ok: bool,
    answered_by: String,
    message: String,
    context_used: Option<i64>,
    context_window: Option<i64>,
    stop_reason: String,
    handoffs: Vec<[String; 3]>,
}

fn relay_json(rr: chorus_cli::session::RelayReport) -> RelayJson {
    RelayJson {
        ok: true,
        answered_by: rr.answered_by,
        message: rr.turn.message,
        context_used: rr.turn.context_used,
        context_window: rr.turn.context_window,
        stop_reason: rr.turn.stop_reason,
        handoffs: rr
            .handoffs
            .into_iter()
            .map(|(f, t, why)| [f, t, why.as_phrase().to_string()])
            .collect(),
    }
}

/// Run one turn against a relay chain (`agents` = comma-separated names).
///
/// # Safety
/// `e` live; `agents`, `prompt` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_relay(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let specs = specs_from_csv(agents);
    if specs.is_empty() {
        return err("relay needs at least one agent");
    }
    let policy = Policy::from_level(allow);

    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.run_relay(&specs, prompt, policy)
    }));
    match r {
        Ok(Ok(rr)) => out(serde_json::to_string(&relay_json(rr)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_relay"),
    }
}

/// Run a relay chain with session attachment IDs encoded as a JSON array.
///
/// # Safety
/// `e` must be live; `agents`, `prompt`, and `attachment_ids_json` must be
/// valid NUL-terminated UTF-8 strings; IDs must be a JSON integer array.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_relay_with_attachments(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let specs = specs_from_csv(agents);
    if specs.is_empty() {
        return err("relay needs at least one agent");
    }
    let policy = Policy::from_level(allow);
    match catch_unwind(AssertUnwindSafe(|| {
        engine
            .session
            .run_relay_with_attachments(&specs, prompt, policy, &attachment_ids)
    })) {
        Ok(Ok(rr)) => out(serde_json::to_string(&relay_json(rr)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_relay_with_attachments"),
    }
}

/// Plan mode: a read-only relay turn that answers with a plan (see
/// `Session::run_plan_with_attachments`). No `allow`: a plan turn is
/// read-only whatever the composer's permission says. Same JSON as
/// `chorus_run_relay_with_attachments`.
///
/// # Safety
/// `e` must be live; `agents`, `prompt`, and `attachment_ids_json` must be
/// valid NUL-terminated UTF-8 strings; IDs must be a JSON integer array.
#[no_mangle]
pub unsafe extern "C" fn chorus_run_plan_with_attachments(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let specs = specs_from_csv(agents);
    if specs.is_empty() {
        return err("plan needs at least one agent");
    }
    match catch_unwind(AssertUnwindSafe(|| {
        engine
            .session
            .run_plan_with_attachments(&specs, prompt, &attachment_ids)
    })) {
        Ok(Ok(rr)) => out(serde_json::to_string(&relay_json(rr)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_plan_with_attachments"),
    }
}

/// Computer use on/off for the open session (Settings). Off by default.
///
/// # Safety
/// `e` must be live or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_computer_use(e: *mut ChorusEngine, on: c_int) {
    if let Some(engine) = e.as_mut() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            engine.session.set_computer_use(on != 0)
        }));
    }
}

/// Hear each step an agent takes inside an app (the `app` MCP tool), to draw
/// where it is working: `{"event":"act","agent","app","what","x","y"}` with x, y
/// in screen points from the top left (absent for menus and keys), then
/// `{"event":"end"}` when the turn is over. Called on a background thread; the
/// string is valid only during the call. Null `cb` stops it.
///
/// # Safety
/// `ctx` must stay valid until the callback is replaced or cleared.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_app_control_callback(
    cb: Option<extern "C" fn(*mut std::ffi::c_void, *const c_char)>,
    ctx: *mut std::ffi::c_void,
) {
    let ctx = ctx as usize;
    chorus_core::app_control::set_observer(cb.map(|cb| -> chorus_core::app_control::Observer {
        std::sync::Arc::new(move |json: &str| {
            let Ok(c) = CString::new(json) else { return };
            cb(ctx as *mut std::ffi::c_void, c.as_ptr());
        })
    }));
}

static OUTSIDE: std::sync::Mutex<Option<chorus_core::outside::Outside>> = std::sync::Mutex::new(None);

/// Let paired agents outside Chorus use apps (`chorus_core::outside`). Call
/// once at launch. `cb` gets the same JSON as a computer-use permission ask,
/// plus `"outside":true`, on a background thread: block, return non-zero to
/// allow. Returns the same JSON as `chorus_outside_json("list")`.
///
/// # Safety
/// `ctx` must stay valid for the life of the process.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_outside_start(cb: PermissionCallback, ctx: *mut std::ffi::c_void) -> *mut c_char {
    let ctx = ctx as usize;
    let ask: chorus_core::outside::Ask = std::sync::Arc::new(move |agent: &str, what: &str| {
        let payload = serde_json::json!({
            "agent": agent, "tool": "computer", "kind": "computer", "detail": what, "outside": true
        });
        let c = CString::new(payload.to_string()).unwrap_or_default();
        cb(ctx as *mut std::ffi::c_void, c.as_ptr()) != 0
    });
    let r = catch_unwind(AssertUnwindSafe(|| {
        let path = chorus_core::outside::default_path().ok_or("no home directory")?;
        let o = chorus_core::outside::Outside::start(path, chorus_core::outside::port(), ask).map_err(|e| e.to_string())?;
        *OUTSIDE.lock().unwrap_or_else(|p| p.into_inner()) = Some(o);
        Ok::<_, String>(())
    }));
    match r {
        Ok(Ok(())) => outside_reply(|_| Ok(serde_json::json!({}))),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in outside_start"),
    }
}

/// `op`: `list` | `pair` (`arg` = the agent's name) | `remove` (`arg` = id) |
/// `stop` (take back every permission outside agents hold). JSON:
/// `{ok, port, agents:[{id,name}], problem, setup:[{label,text}]}`; `setup`
/// comes only from `pair` and holds the token — show it once, never store it.
/// `problem` says why the port is not open.
///
/// # Safety
/// `op` and `arg` must be NUL-terminated UTF-8 (`arg` may be null).
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_outside_json(op: *const c_char, arg: *const c_char) -> *mut c_char {
    let (op, arg) = (borrow(op).unwrap_or_default(), borrow(arg).unwrap_or_default());
    outside_reply(|o| match op {
        "list" => Ok(serde_json::json!({})),
        "pair" => {
            let (_, token) = o.pair(arg).map_err(|e| e.to_string())?;
            let setup: Vec<_> = chorus_core::outside::setup(o.port(), &token)
                .into_iter()
                .map(|(label, text)| serde_json::json!({ "label": label, "text": text }))
                .collect();
            Ok(serde_json::json!({ "setup": setup }))
        }
        "remove" => o.remove(arg).map(|_| serde_json::json!({})).map_err(|e| e.to_string()),
        "stop" => {
            o.stop_all();
            Ok(serde_json::json!({}))
        }
        _ => Err("unknown op".into()),
    })
}

fn outside_reply(
    f: impl FnOnce(&chorus_core::outside::Outside) -> Result<serde_json::Value, String>,
) -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(|| {
        let guard = OUTSIDE.lock().unwrap_or_else(|p| p.into_inner());
        let o = guard.as_ref().ok_or("outside agents are not started")?;
        let mut v = f(o)?;
        v["ok"] = true.into();
        v["port"] = o.port().into();
        v["problem"] = o.listen().err().map(|e| e.to_string()).into();
        v["agents"] = o.list().iter().map(|p| serde_json::json!({ "id": p.id, "name": p.name })).collect();
        Ok::<_, String>(v)
    }));
    match r {
        Ok(Ok(v)) => out(v.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in outside agents"),
    }
}

/// Answers `chorus_ask_user`: given the question as JSON
/// (`{"agent":"...","question":"...","options":[...],"allow_other":bool}`),
/// write the answer as NUL-terminated UTF-8 into `answer` (at most `cap`
/// bytes, NUL included) and return non-zero, or return `0` when the person
/// closed the question. Called on an MCP server thread — block while asking.
pub type QuestionCallback = extern "C" fn(
    ctx: *mut std::ffi::c_void,
    question_json: *const c_char,
    answer: *mut c_char,
    cap: usize,
) -> c_int;

/// Room for `ask_user::MAX_ANSWER` characters of any script, plus the NUL.
const ANSWER_CAP: usize = chorus_core::ask_user::MAX_ANSWER * 4 + 1;

/// Who answers agents' questions in the open session; `NULL` removes it.
/// Call again after every open/reopen — it is tied to the session.
///
/// # Safety
/// `e` must be live or null; `callback` and `ctx` must stay valid until
/// replaced or removed.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_question_callback(
    e: *mut ChorusEngine,
    callback: Option<QuestionCallback>,
    ctx: *mut std::ffi::c_void,
) {
    let Some(engine) = e.as_mut() else {
        return;
    };
    let ctx_usize = ctx as usize;
    let thread = Thread::of(&engine.session);
    let asker = callback.map(|cb| -> chorus_core::ask_user::Asker {
        std::sync::Arc::new(move |q: &chorus_core::ask_user::Question| {
            let mut payload = serde_json::to_value(q).unwrap_or_default();
            let on_phone = chorus_daemon::mobile::Ask {
                kind: "question",
                agent: payload_text(&payload, "agent"),
                title: q.question.clone(),
                detail: payload_text(&payload, "reason"),
                options: q.options.clone(),
                allow_other: q.allow_other,
            };
            let _phone = PhoneAsk::new(&thread, &mut payload, on_phone);
            let c = CString::new(payload.to_string()).unwrap_or_default();
            let mut buf = vec![0u8; ANSWER_CAP];
            let answered = cb(
                ctx_usize as *mut std::ffi::c_void,
                c.as_ptr(),
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            );
            if answered == 0 {
                return None;
            }
            buf[ANSWER_CAP - 1] = 0; // whatever the shell wrote, it ends here
            let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
            Some(String::from_utf8_lossy(&buf[..end]).into_owned())
        })
    });
    let _ = catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_question_asker(asker)
    }));
}

fn payload_text(v: &serde_json::Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// Calls a shell callback that fills `buf` with NUL-terminated UTF-8 and
/// returns a non-zero code. `None` = the shell returned `0` (dismissed).
/// The buffer is wiped before it is dropped: it may have held a secret.
fn call_text_callback(
    cb: extern "C" fn(*mut std::ffi::c_void, *const c_char, *mut c_char, usize) -> c_int,
    ctx: usize,
    payload: &str,
    cap: usize,
) -> Option<(c_int, String)> {
    let c = CString::new(payload).unwrap_or_default();
    let mut buf = vec![0u8; cap];
    let code = cb(
        ctx as *mut std::ffi::c_void,
        c.as_ptr(),
        buf.as_mut_ptr() as *mut c_char,
        buf.len(),
    );
    let text = if code == 0 {
        None
    } else {
        buf[cap - 1] = 0; // whatever the shell wrote, it ends here
        let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
        Some((code, String::from_utf8_lossy(&buf[..end]).into_owned()))
    };
    for b in buf.iter_mut() {
        // Volatile so the wipe is not optimised away.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    text
}

/// Takes in a credential for `chorus_request_secret`: given the request as
/// JSON (`{"agent":"…","name":"STRIPE_API_KEY","reason":"…"}`), write the
/// value as NUL-terminated UTF-8 into `value` (at most `cap` bytes, NUL
/// included) and return how long to keep it — `1` this run only, `2` this
/// project, `3` every project — or return `0` when the person cancelled.
/// The value goes straight to the Keychain; it is never returned to the
/// agent or written to the ledger. Called on an MCP server thread.
pub type SecretCallback = extern "C" fn(
    ctx: *mut std::ffi::c_void,
    request_json: *const c_char,
    value: *mut c_char,
    cap: usize,
) -> c_int;

/// Who types in credentials for agents in the open session; `NULL` removes
/// it. Call again after every open/reopen — it is tied to the session.
///
/// # Safety
/// `e` must be live or null; `callback` and `ctx` must stay valid until
/// replaced or removed.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_secret_callback(
    e: *mut ChorusEngine,
    callback: Option<SecretCallback>,
    ctx: *mut std::ffi::c_void,
) {
    let Some(engine) = e.as_mut() else {
        return;
    };
    let ctx_usize = ctx as usize;
    let thread = Thread::of(&engine.session);
    let asker = callback.map(|cb| -> chorus_core::request_secret::Asker {
        std::sync::Arc::new(move |req: &chorus_core::request_secret::Request| {
            use chorus_core::request_secret::{Answer, Remember, MAX_VALUE};
            let mut payload = serde_json::to_value(req).unwrap_or_default();
            let on_phone = chorus_daemon::mobile::Ask {
                kind: "secret", agent: payload_text(&payload, "agent"), title: payload_text(&payload, "name"), detail: payload_text(&payload, "reason"), ..Default::default()
            };
            let _phone = PhoneAsk::new(&thread, &mut payload, on_phone);
            let payload = payload.to_string();
            let (code, value) = call_text_callback(cb, ctx_usize, &payload, MAX_VALUE * 4 + 1)?;
            let remember = match code {
                2 => Remember::Project,
                3 => Remember::All,
                _ => Remember::Once,
            };
            Some(Answer { value, remember })
        })
    });
    let _ = catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_secret_asker(asker)
    }));
}

/// Answers `chorus_offer_variants`: given the offer as JSON
/// (`{"agent","title","variants":[{"label","kind":"image"|"url","target","note"}],"recommended"}`),
/// write the choice as JSON
/// (`{"chosen":1|null,"comments":[{"variant":0,"x":0.4,"y":0.2,"text":"…"}],"note":"…"}`)
/// into `answer` (NUL-terminated, at most `cap` bytes) and return non-zero,
/// or return `0` when the person closed the card. Called on an MCP server thread.
pub type VariantsCallback = extern "C" fn(
    ctx: *mut std::ffi::c_void,
    offer_json: *const c_char,
    answer: *mut c_char,
    cap: usize,
) -> c_int;

/// Room for twenty 500-character comments in any script, with the JSON around them.
const VARIANTS_ANSWER_CAP: usize = 64 * 1024;

/// Who picks between an agent's variants in the open session; `NULL` removes
/// it. Call again after every open/reopen.
///
/// # Safety
/// `e` must be live or null; `callback` and `ctx` must stay valid until
/// replaced or removed.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_variants_callback(
    e: *mut ChorusEngine,
    callback: Option<VariantsCallback>,
    ctx: *mut std::ffi::c_void,
) {
    let Some(engine) = e.as_mut() else {
        return;
    };
    let ctx_usize = ctx as usize;
    let thread = Thread::of(&engine.session);
    let asker = callback.map(|cb| -> chorus_core::variants::Asker {
        std::sync::Arc::new(move |offer: &chorus_core::variants::Offer| {
            let mut payload = serde_json::to_value(offer).unwrap_or_default();
            let on_phone = chorus_daemon::mobile::Ask {
                kind: "variants", agent: payload_text(&payload, "agent"), title: payload_text(&payload, "title"), detail: String::new(), ..Default::default()
            };
            let _phone = PhoneAsk::new(&thread, &mut payload, on_phone);
            let payload = payload.to_string();
            let (_, json) = call_text_callback(cb, ctx_usize, &payload, VARIANTS_ANSWER_CAP)?;
            // A shell that answers with something unreadable counts as a dismissal.
            serde_json::from_str::<chorus_core::variants::Choice>(&json).ok()
        })
    });
    let _ = catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_variants_asker(asker)
    }));
}

/// Does one thing in the shell's browser for an agent's `browser` tool.
/// `request_json` and what comes back are described at
/// `chorus_core::browser::Driver`. Return a `malloc`ed NUL-terminated string,
/// which is freed here, or `NULL` when there is no browser any more. Called on
/// an MCP server thread, one call at a time per session.
pub type BrowserCallback =
    extern "C" fn(ctx: *mut std::ffi::c_void, request_json: *const c_char) -> *mut c_char;

extern "C" {
    fn free(p: *mut std::ffi::c_void);
}

/// The browser agents in the open session use; `NULL` removes it. Call again
/// after every open/reopen.
///
/// # Safety
/// `e` must be live or null; `callback` and `ctx` must stay valid until
/// replaced or removed.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_browser_callback(
    e: *mut ChorusEngine,
    callback: Option<BrowserCallback>,
    ctx: *mut std::ffi::c_void,
) {
    let Some(engine) = e.as_mut() else {
        return;
    };
    let ctx_usize = ctx as usize;
    let driver = callback.map(|cb| -> chorus_core::browser::Driver {
        std::sync::Arc::new(move |req: &serde_json::Value| {
            let c = CString::new(req.to_string()).ok()?;
            let out = cb(ctx_usize as *mut std::ffi::c_void, c.as_ptr());
            // The request may have carried a secret to fill in.
            let mut sent = c.into_bytes();
            for b in sent.iter_mut() {
                std::ptr::write_volatile(b, 0);
            }
            if out.is_null() {
                return None;
            }
            let reply = serde_json::from_slice(std::ffi::CStr::from_ptr(out).to_bytes()).ok();
            free(out as *mut std::ffi::c_void);
            reply
        })
    });
    let _ = catch_unwind(AssertUnwindSafe(|| engine.session.set_browser(driver)));
}

/// The script every page of that browser runs before its own: it reports
/// console and requests. Static; do not free.
#[no_mangle]
pub extern "C" fn chorus_browser_page_script() -> *const c_char {
    static SCRIPT: std::sync::OnceLock<CString> = std::sync::OnceLock::new();
    SCRIPT.get_or_init(|| CString::new(chorus_core::browser::RECORDER).unwrap_or_default()).as_ptr()
}

/// Claude uses the user's own Chrome through the Claude in Chrome extension
/// for the open session's next turns (Settings). Off by default.
///
/// # Safety
/// `e` must be live or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_claude_chrome(e: *mut ChorusEngine, on: c_int) {
    if let Some(engine) = e.as_mut() {
        engine.session.set_claude_chrome(on != 0);
    }
}

/// Allow Claude Code's own auto memory for the open session's next turns
/// instead of switching it off (Settings). Off by default: Chorus memory is
/// the single source.
///
/// # Safety
/// `e` must be live or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_claude_auto_memory(e: *mut ChorusEngine, on: c_int) {
    if let Some(engine) = e.as_mut() {
        engine.session.set_claude_auto_memory(on != 0);
    }
}

/// Every folder of the session's project, as a JSON array of paths. Agents
/// are told about the ones other than the working directory every turn, and
/// the sandbox lets them write there like in the working directory.
/// `{"ok":true,"folders":[…]}` (the ones kept) or `{"error":…}`; free with
/// `chorus_string_free`.
///
/// # Safety
/// `e` must be live or null; `json` a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_project_folders(
    e: *mut ChorusEngine,
    json: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(json) = borrow(json) else {
        return err("folders must be valid UTF-8");
    };
    let folders: Vec<std::path::PathBuf> = match serde_json::from_str(json) {
        Ok(f) => f,
        Err(e) => return err(format!("folders: {e}")),
    };
    match catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_project_folders(&folders);
        engine.session.project_folders().to_vec()
    })) {
        Ok(kept) => out(serde_json::json!({ "ok": true, "folders": kept }).to_string()),
        Err(_) => err("panic in set_project_folders"),
    }
}

/// Hide `.env*` and key files from the agent's sandbox; Chorus passes the
/// project `.env` as environment instead (Settings). On by default.
///
/// # Safety
/// `e` must be live or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_hide_secret_files(e: *mut ChorusEngine, on: c_int) {
    if let Some(engine) = e.as_mut() {
        engine.session.set_hide_secret_files(on != 0);
    }
}

/// `[{"name","kind","fingerprint"}]` — the secrets Chorus remembers. Never
/// a value. The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub extern "C" fn chorus_secrets_json() -> *mut c_char {
    match catch_unwind(|| chorus_core::secrets::user_vault().list()) {
        Ok(list) => out(serde_json::to_string(&list).unwrap_or_default()),
        Err(_) => err("panic in secrets_json"),
    }
}

/// Forget one remembered secret (Keychain item and name). `{"ok":true}` or
/// `{"error":…}`; free with `chorus_string_free`.
///
/// # Safety
/// `name` must be a valid C string or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_secret_forget(name: *const c_char) -> *mut c_char {
    let Some(name) = borrow(name) else {
        return err("name is required");
    };
    let name = name.trim_start_matches('$').to_string();
    match catch_unwind(move || chorus_core::secrets::user_vault().forget(&name)) {
        Ok(Ok(())) => out(r#"{"ok":true}"#.to_string()),
        Ok(Err(e)) => err(&e),
        Err(_) => err("panic in secret_forget"),
    }
}

/// `{"supported":b,"screen_recording":b,"accessibility":b}` — what macOS has
/// granted this process. With `request` != 0, first shows the Screen
/// Recording prompt (macOS only shows it once per app).
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub extern "C" fn chorus_computer_permissions_json(request: c_int) -> *mut c_char {
    match catch_unwind(|| {
        if request != 0 {
            chorus_core::computer::request_screen_recording();
        }
        chorus_core::computer::permissions()
    }) {
        Ok(p) => out(serde_json::to_string(&p).unwrap_or_default()),
        Err(_) => err("panic in computer_permissions"),
    }
}

/// During an interactive turn, computer actions are asked through the same
/// callback as file permissions: one dialog, one place to say no.
fn computer_asker(
    agent: &str,
    callback: PermissionCallback,
    ctx_usize: usize,
    thread: Thread,
) -> chorus_core::computer::Asker {
    let agent = agent.to_string();
    std::sync::Arc::new(move |what: &str| {
        let mut payload = serde_json::json!({
            "agent": agent, "tool": "computer", "kind": "computer", "detail": what
        });
        let on_phone = chorus_daemon::mobile::Ask {
            kind: "permission", agent: agent.clone(), title: what.into(), detail: "ใช้แอปบน Mac".into(), ..Default::default()
        };
        let phone = PhoneAsk::new(&thread, &mut payload, on_phone);
        let c = std::ffi::CString::new(payload.to_string()).unwrap_or_default();
        let code = callback(ctx_usize as *mut std::ffi::c_void, c.as_ptr());
        drop(phone);
        thread.note("computer", &agent, what, "", code);
        code != 0
    })
}

/// Rewind to just before the user's message `seq` (see
/// `Session::rewind_before`). `code` restores the workspace files as they
/// were when it was sent; `conversation` continues the chat in a fork that
/// ends right before it. Returns `{ok, session_id, text, code_restored,
/// backup}` — the shell opens `session_id` and offers `text` again.
///
/// # Safety
/// `e` must be live or null.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_rewind_before_json(
    e: *mut ChorusEngine,
    seq: i64,
    code: c_int,
    conversation: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        engine
            .session
            .rewind_before(seq, code != 0, conversation != 0)
    })) {
        Ok(Ok(r)) => {
            let mut v = serde_json::to_value(&r).unwrap_or_default();
            v["ok"] = serde_json::Value::Bool(true);
            out(v.to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in rewind_before"),
    }
}

/// The message the shell sends, with the user's own permission, when they
/// approve a plan. Kept in Rust so the shell holds no prompt text.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub extern "C" fn chorus_plan_approved_prompt() -> *mut c_char {
    out(chorus_cli::session::PLAN_APPROVED_PROMPT.to_string())
}

#[derive(Serialize)]
struct OrchestraJson {
    ok: bool,
    answered_by: String,
    message: String,
    context_used: Option<i64>,
    context_window: Option<i64>,
    stop_reason: String,
    handoffs: Vec<[String; 3]>,
    /// The chain the orchestrator led with, as `agent · model` pairs.
    lead: Vec<[String; 2]>,
}

/// Run one orchestra-mode turn. Rust decides who leads (`primary`, then
/// `backup`; `""` = defaults), runs the orchestrator read-only whatever
/// `allow` says, and caps its children by `allow` and the three caps
/// (`max_concurrency` 1–8, `max_children`, `max_minutes` of wall time).
///
/// # Safety
/// `e` live; `prompt`, `attachment_ids_json` (a JSON integer array),
/// `primary`, `backup` valid NUL-terminated UTF-8.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn chorus_run_orchestra(
    e: *mut ChorusEngine,
    prompt: *const c_char,
    attachment_ids_json: *const c_char,
    primary: *const c_char,
    backup: *const c_char,
    max_concurrency: c_int,
    max_children: c_int,
    max_minutes: c_int,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(prompt) = borrow(prompt) else {
        return err("prompt must be valid UTF-8");
    };
    let attachment_ids = match borrow_attachment_ids(attachment_ids_json) {
        Ok(ids) => ids,
        Err(e) => return err(e),
    };
    let primary = borrow(primary).unwrap_or("");
    let backup = borrow(backup).unwrap_or("");
    let caps = chorus_core::agent_control::OrchestraCaps {
        max_concurrency: max_concurrency.max(1) as usize,
        max_children: max_children.max(1) as usize,
        max_wall_time_secs: (max_minutes.max(1) as u64) * 60,
    };
    let policy = Policy::from_level(allow);
    match catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_orchestra_caps(caps);
        engine
            .session
            .run_orchestrator_turn(prompt, &attachment_ids, primary, backup, policy)
    })) {
        Ok(Ok(r)) => out(serde_json::to_string(&OrchestraJson {
            ok: true,
            answered_by: r.relay.answered_by,
            message: r.relay.turn.message,
            context_used: r.relay.turn.context_used,
            context_window: r.relay.turn.context_window,
            stop_reason: r.relay.turn.stop_reason,
            handoffs: r
                .relay
                .handoffs
                .into_iter()
                .map(|(f, t, why)| [f, t, why.as_phrase().to_string()])
                .collect(),
            lead: r.lead.into_iter().map(|l| [l.agent, l.model]).collect(),
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in run_orchestra"),
    }
}

#[derive(Serialize)]
struct CompareJson {
    ok: bool,
    branches: Vec<CompareBranchJson>,
    /// Present when the compare was judged (additive).
    #[serde(skip_serializing_if = "Option::is_none")]
    verdict: Option<chorus_cli::session::judge::Verdict>,
}
#[derive(Serialize)]
struct CompareBranchJson {
    agent: String,
    session_id: i64,
    message: String,
    stop_reason: String,
    error: Option<String>,
    diff: String,
    elapsed_ms: u64,
    context_used: Option<i64>,
    cost_usd: Option<f64>,
    worktree: Option<String>,
    worktree_branch: Option<String>,
    /// Evidence and rank when the compare was scored (additive).
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<chorus_cli::session::judge::LaneScore>,
}

/// Compare mode: fork per agent, run `prompt` on each, return each branch.
///
/// # Safety
/// `e` live; `agents`, `prompt` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_compare(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    allow: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let specs = specs_from_csv(agents);
    if specs.len() < 2 {
        return err("compare needs at least two agents");
    }
    let policy = Policy::from_level(allow);

    let lanes: Vec<chorus_cli::session::Lane> =
        specs.into_iter().map(chorus_cli::session::Lane::single).collect();
    compare_run(engine, &lanes, prompt, policy, &chorus_cli::session::CompareOptions::default())
}

fn compare_run(
    engine: &mut ChorusEngine,
    lanes: &[chorus_cli::session::Lane],
    prompt: &str,
    policy: Policy,
    opts: &chorus_cli::session::CompareOptions,
) -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.compare_with(lanes, prompt, policy, opts)
    }));
    match r {
        Ok(Ok(report)) => out(serde_json::to_string(&CompareJson {
            ok: true,
            verdict: report.verdict,
            branches: report
                .branches
                .into_iter()
                .map(|b| {
                    let (message, stop_reason, error) = match b.result {
                        Ok((m, r)) => (m, r, None),
                        Err(e) => (String::new(), String::new(), Some(format!("{e:#}"))),
                    };
                    CompareBranchJson {
                        agent: b.agent,
                        session_id: b.session_id,
                        message,
                        stop_reason,
                        error,
                        diff: b.diff,
                        elapsed_ms: b.elapsed_ms,
                        context_used: b.context_used,
                        cost_usd: b.cost_usd,
                        worktree: b.worktree,
                        worktree_branch: b.worktree_branch,
                        score: b.score,
                    }
                })
                .collect(),
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in compare"),
    }
}

/// Compare mode with scoring and judging (gap map E4, F6). `agents` is a CSV;
/// an entry ending `+orchestra` runs as an orchestra lead. `options_json` is
/// `{"score":bool,"judge":bool,"discriminating_test":bool,"judge_agent":"..."}`
/// or NULL for a plain compare. JSON as [`chorus_compare`], plus `score` per
/// branch and a `verdict` when judged.
///
/// # Safety
/// `e` live; `agents`, `prompt` valid NUL-terminated UTF-8; `options_json` null or the same.
#[no_mangle]
pub unsafe extern "C" fn chorus_compare_ex(
    e: *mut ChorusEngine,
    agents: *const c_char,
    prompt: *const c_char,
    allow: c_int,
    options_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agents), Some(prompt)) = (borrow(agents), borrow(prompt)) else {
        return err("agents/prompt must be valid UTF-8");
    };
    let opts: chorus_cli::session::CompareOptions = match borrow(options_json) {
        Some(j) if !j.trim().is_empty() => match serde_json::from_str(j) {
            Ok(o) => o,
            Err(e) => return err(format!("bad options: {e}")),
        },
        _ => Default::default(),
    };
    let lanes = chorus_cli::session::judge::lanes_from_csv(agents, |n| {
        chorus_cli::orchestra::provider_for(n).to_string()
    });
    if lanes.len() < 2 {
        return err("compare needs at least two lanes");
    }
    compare_run(engine, &lanes, prompt, Policy::from_level(allow), &opts)
}

/// Stored compare results for the router, newest first, with per
/// (agent, mode) totals. JSON: `{"ok":true,"results":[...],"stats":[...]}`.
///
/// # Safety
/// `e` must be a live engine.
#[no_mangle]
pub unsafe extern "C" fn chorus_compare_results_json(e: *mut ChorusEngine, limit: c_int) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::session::judge::compare_results(engine.session.store(), limit.max(1) as usize)
    }));
    match r {
        Ok(Ok(rows)) => {
            let stats = chorus_cli::session::judge::lane_stats(&rows);
            out(serde_json::json!({ "ok": true, "results": rows, "stats": stats }).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in compare results"),
    }
}

/// Turn the cross-provider review on: after a turn that changed files,
/// `reviewer` (an agent of another provider) checks the change against
/// `criteria_json` (a JSON string array, may be empty) and answers into the
/// ledger. A NULL or empty `reviewer` turns it off.
///
/// # Safety
/// `reviewer` and `criteria_json` must be null or valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_cross_review(
    e: *mut ChorusEngine,
    reviewer: *const c_char,
    criteria_json: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let review = borrow(reviewer).map(str::trim).filter(|r| !r.is_empty()).map(|name| {
        let spec = specs_from_csv(name).into_iter().next();
        spec.map(|spec| {
            chorus_cli::session::CrossReview::new(spec, parse_str_array(borrow(criteria_json)))
        })
    });
    engine.session.set_cross_review(review.flatten());
    out(serde_json::json!({ "ok": true }).to_string())
}

fn parse_str_array(s: Option<&str>) -> Vec<String> {
    s.and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        .unwrap_or_default()
}

fn parse_reason(s: &str) -> HandoffReason {
    match s.replace(['-', ' '], "_").to_lowercase().as_str() {
        "rate_limit" => HandoffReason::RateLimit,
        "quota_exhausted" | "quota" => HandoffReason::QuotaExhausted,
        "context_exhausted" | "context" => HandoffReason::ContextExhausted,
        "user_requested" | "user" => HandoffReason::UserRequested,
        "failover" => HandoffReason::Failover,
        _ => HandoffReason::Manual,
    }
}

/// Kill the running agent and its process tree. For app quit.
#[no_mangle]
pub extern "C" fn chorus_shutdown() {
    chorus_cli::shutdown();
}

/// System monitor: one typed JSON request in, JSON out (see
/// `chorus_daemon::monitor::Request`): `snapshot`, `stop`, `wait_exit`,
/// `disk`, `preview`, `apply`. `e` may be NULL. The checkpoint base of every
/// open session is protected from a checkpoint prune. Blocking — the
/// shell calls it off the main thread, never on the turn queue's engine
/// work (snapshots touch no SQLite).
///
/// # Safety
/// `e` must be NULL or a live engine; `request` a valid UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_monitor_json(
    e: *const ChorusEngine,
    request: *const c_char,
) -> *mut c_char {
    let Some(request) = borrow(request) else {
        return err("request must be valid UTF-8");
    };
    if let Some(e) = e.as_ref() {
        e.open.set(e.session.checkpoint_base());
    }
    let protect: Vec<String> = open_bases().values().cloned().collect();
    match catch_unwind(AssertUnwindSafe(|| {
        let req: chorus_daemon::monitor::Request =
            serde_json::from_str(request).map_err(|e| e.to_string())?;
        chorus_daemon::monitor::handle(req, &protect)
    })) {
        Ok(Ok(v)) => out(serde_json::json!({ "ok": true, "result": v }).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in monitor"),
    }
}

/// Stop one session: the turn it is running or waiting to run, and its
/// children. Other sessions keep working. Safe to call from any thread; needs
/// no engine handle and never waits for one.
/// JSON: {"ok":true,"was_running":bool}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_cancel_session(
    db_path: *const c_char,
    session_id: i64,
) -> *mut c_char {
    let Some(db) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::stop_session(std::path::Path::new(db), session_id)
    })) {
        Ok(Ok(was)) => out(serde_json::json!({ "ok": true, "was_running": was }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in cancel_session"),
    }
}

/// How many turns may run at the same time; the rest wait with status
/// `queued`. `n` <= 0 restores the default for this machine's memory.
/// JSON: {"ok":true,"limit":N,"default":N}
#[no_mangle]
pub extern "C" fn chorus_set_turn_limit(n: i64) -> *mut c_char {
    default_turn_limit();
    let default = chorus_cli::turns::default_limit();
    chorus_cli::turns::set_limit(usize::try_from(n).ok().filter(|n| *n > 0).unwrap_or(default));
    out(serde_json::json!({
        "ok": true, "limit": chorus_cli::turns::limit(), "default": default,
    })
    .to_string())
}

/// Stop every turn running right now, in every session.
/// Safe to call from any thread, with or without a live engine.
/// JSON: {"ok":true,"was_running":bool}
#[no_mangle]
pub extern "C" fn chorus_cancel() -> *mut c_char {
    out(serde_json::json!({ "ok": true, "was_running": chorus_cli::cancel_active() }).to_string())
}

/// Point this session's memory (facts + approve queue + MCP `memory_propose`)
/// at a shared project store. The folder's own facts are copied in once.
/// JSON: {"ok":true}
///
/// # Safety
/// `e` must be a live handle; `path` a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_memory_db(
    e: *mut ChorusEngine,
    path: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(path) = borrow(path) else {
        return err("path must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_memory_db(std::path::Path::new(path))
    })) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in set_memory_db"),
    }
}

/// Live signals from every running turn. `cb(ctx, json)` is called on the
/// turn's own thread with one push:
/// `{"store":"…","session_id":N,"seq":N,"kind":"…","text":"…"}` (`store` =
/// the ledger's canonical path; session ids repeat across ledgers) where kind is
/// `thought` | `message` | `tool` (`title\tkind`) | `tool_title` (`old\tnew`) | `tool_done` (`status\ttitle`) | `usage`
/// (`used\tsize`) | `events` (the ledger reaches `seq`; pull the delta) |
/// `status` (`queued` | `running` | `idle` | `failed`). `seq` is the newest ledger seq
/// the session is known to have. The string is valid only during the call.
/// Pass a null `cb` to stop. Signals only: the ledger is the record, and a
/// dropped push is recovered by the next `chorus_reader_events_since`.
///
/// # Safety
/// `ctx` must stay valid until the callback is replaced or cleared.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_push_callback(
    cb: Option<extern "C" fn(*mut std::ffi::c_void, *const c_char)>,
    ctx: *mut std::ffi::c_void,
) {
    let Some(cb) = cb else {
        chorus_cli::set_push_sink(None);
        return;
    };
    let ctx = ctx as usize;
    chorus_cli::set_push_sink(Some(Box::new(move |p: &chorus_cli::Push| {
        if let Some(m) = MOBILE.get() {
            m.push(p.store, p.session_id, p.kind, p.text);
        }
        let json = push_json(p);
        let Ok(c) = CString::new(json) else { return };
        cb(ctx as *mut std::ffi::c_void, c.as_ptr());
    })));
}

fn push_json(p: &chorus_cli::Push) -> String {
    serde_json::json!({
        "store": p.store,
        "session_id": p.session_id,
        "seq": p.seq,
        "kind": p.kind,
        "text": p.text,
    })
    .to_string()
}

// ---- read-only second handle ------------------------------------------

/// A read-only handle onto one session. The shell keeps it beside the engine
/// handle and uses it on its own thread: it never writes, so it never needs
/// the engine's serial queue that a running turn holds (CLAUDE.md 7.7).
pub struct ChorusReader {
    reader: chorus_cli::session::SessionReader,
}

/// Open the read-only twin of `e`'s session. Call it on the engine's queue
/// right after opening `e` (it reads the session's paths); afterwards the
/// reader is independent. Returns `NULL` on failure (e.g. in-memory store).
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_open(e: *const ChorusEngine) -> *mut ChorusReader {
    let Some(engine) = e.as_ref() else {
        return std::ptr::null_mut();
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.reader())) {
        Ok(Ok(reader)) => Box::into_raw(Box::new(ChorusReader { reader })),
        _ => std::ptr::null_mut(),
    }
}

/// # Safety
/// `r` must come from `chorus_reader_open` and not be freed before.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_free(r: *mut ChorusReader) {
    if !r.is_null() {
        drop(Box::from_raw(r));
    }
}

/// Events with seq > `after`; same JSON array as `chorus_events_since`.
///
/// # Safety
/// `r` must be a live reader.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_events_since(
    r: *const ChorusReader,
    after: i64,
) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    match catch_unwind(AssertUnwindSafe(|| r.reader.events_since(after))) {
        Ok(Ok(rows)) => out(serde_json::to_string(&events_json(rows)).unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in reader_events_since"),
    }
}

/// Same JSON as `chorus_session_usage`, read mid-turn.
///
/// # Safety
/// `r` must be a live reader.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_usage(r: *const ChorusReader) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    match catch_unwind(AssertUnwindSafe(|| r.reader.usage())) {
        Ok(Ok(u)) => out(serde_json::json!({ "ok": true, "usage": u }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in reader_usage"),
    }
}

/// Same JSON as `chorus_working_diff`, staged in a private index so it can
/// run while the turn snapshots. JSON: {"ok":true,"diff":"..."}
///
/// # Safety
/// `r` must be a live reader.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_working_diff(r: *const ChorusReader) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    let diff = catch_unwind(AssertUnwindSafe(|| r.reader.working_diff())).unwrap_or_default();
    out(diff_json(&diff))
}

/// Mark reviewed: snapshot shadow repo as new baseline. JSON: {"ok":true,"base":"..."}
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_mark_reviewed(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| engine.session.mark_reviewed()));
    engine.open.set(engine.session.checkpoint_base());
    match r {
        Ok(Ok(base)) => out(serde_json::json!({ "ok": true, "base": base }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in mark_reviewed"),
    }
}

/// Check if user committed between turns; advances baseline. JSON: {"ok":true,"moved":bool}
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_check_user_commit(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let r = catch_unwind(AssertUnwindSafe(|| engine.session.check_user_commit()));
    engine.open.set(engine.session.checkpoint_base());
    match r {
        Ok(Ok(moved)) => out(serde_json::json!({ "ok": true, "moved": moved }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in check_user_commit"),
    }
}

/// Scoped working diff on engine handle.
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// `scope` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_working_diff_scoped(
    e: *const ChorusEngine,
    scope: *const c_char,
    include_projected: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let scope_str = borrow(scope).unwrap_or("session");
    let inc = include_projected != 0;
    let diff = catch_unwind(AssertUnwindSafe(|| {
        engine.session.working_diff_scoped(scope_str, inc)
    }))
    .unwrap_or_default();
    out(diff_json(&diff))
}

/// Scoped working diff on reader handle.
///
/// # Safety
/// `r` must be null or a live reader from `chorus_reader_open`.
/// `scope` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_working_diff_scoped(
    r: *const ChorusReader,
    scope: *const c_char,
    include_projected: c_int,
) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    let scope_str = borrow(scope).unwrap_or("session");
    let inc = include_projected != 0;
    let diff = catch_unwind(AssertUnwindSafe(|| {
        r.reader.working_diff_scoped(scope_str, inc)
    }))
    .unwrap_or_default();
    out(diff_json(&diff))
}

/// File diff stats report: fast numstat path on reader.
///
/// # Safety
/// `r` must be null or a live reader from `chorus_reader_open`.
/// `scope` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_diff_stats(
    r: *const ChorusReader,
    scope: *const c_char,
    include_projected: c_int,
) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    let scope_str = borrow(scope).unwrap_or("session");
    let inc = include_projected != 0;
    match catch_unwind(AssertUnwindSafe(|| r.reader.diff_stats(scope_str, inc))) {
        Ok(Ok(report)) => out(serde_json::to_string(
            &serde_json::json!({ "ok": true, "report": report }),
        )
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in reader_diff_stats"),
    }
}

/// Single file diff on reader.
///
/// # Safety
/// `r` must be null or a live reader from `chorus_reader_open`.
/// `scope` and `path` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_reader_file_diff(
    r: *const ChorusReader,
    scope: *const c_char,
    path: *const c_char,
) -> *mut c_char {
    let Some(r) = r.as_ref() else {
        return err("null reader");
    };
    let scope_str = borrow(scope).unwrap_or("session");
    let Some(path_str) = borrow(path) else {
        return err("null path");
    };
    match catch_unwind(AssertUnwindSafe(|| r.reader.file_diff(scope_str, path_str))) {
        Ok(Ok(diff)) => out(serde_json::json!({ "ok": true, "diff": diff }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in reader_file_diff"),
    }
}

/// How many events still have no stored summary rungs. The shell polls this
/// to decide whether a background compaction pass is worth running.
/// JSON: {"ok":true,"pending":N}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_uncompacted(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.uncompacted_count())) {
        Ok(Ok(n)) => out(serde_json::json!({ "ok": true, "pending": n }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in uncompacted"),
    }
}

/// Fill in up to `limit` missing summary rungs (the warm tier).
///
/// **Call this off the UI thread and off the turn path.** It is allowed to be
/// slow — it may run a local model per event — which is exactly why context
/// assembly never does this work itself.
/// JSON: {"ok":true,"compacted":N,"remaining":N,"model":"…"}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_compact(e: *const ChorusEngine, limit: i32) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let limit = if limit <= 0 { 200 } else { limit as usize };
    match catch_unwind(AssertUnwindSafe(|| engine.session.compact(limit))) {
        Ok(Ok(r)) => out(serde_json::json!({
            "ok": true,
            "compacted": r.compacted,
            "remaining": r.remaining,
            "model": r.model,
            "took_ms": r.took_ms,
            // True when the pass stopped on the clock rather than finishing.
            // Not an error: it is how a slow summariser is meant to behave.
            "hit_budget": r.hit_budget,
            // What the learning pass queued for review (additive).
            "lessons": r.learned.lessons,
            "retirements": r.learned.retirements,
        })
        .to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in compact"),
    }
}

/// The task-state tier for this session — goal, done, pending, constraints.
/// JSON: {"ok":true,"goal":"…","done":[…],"pending":[…],"constraints":[…],"text":"…"}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_task_state(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.task_state())) {
        Ok(Ok(t)) => out(serde_json::json!({
            "ok": true,
            "goal": t.goal,
            "done": t.done,
            "pending": t.pending,
            "constraints": t.constraints,
            "text": t.render(),
        })
        .to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in task_state"),
    }
}

/// Turns of this session that read something from outside the project
/// (web, an imported session, a file outside its folders), derived from their
/// tool calls in the ledger. JSON: {"ok":true,"turns":[{"user_seq":N,
/// "last_seq":N,"label":"อ่านของภายนอกแล้ว · เว็บ","sources":["web"]}]}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_turn_taints_json(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.turn_taints())) {
        Ok(Ok(turns)) => out(serde_json::json!({"ok": true, "turns": turns}).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in turn_taints"),
    }
}

/// The last usage stored for this session, to seed the context meter on
/// reopen. JSON: {"ok":true,"usage":null | {"context_used":N|null,
/// "context_window":N|null,"tokens_in":N,"tokens_out":N,"cost_usd":X|null,
/// "updated_ms":N}}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_session_usage(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.usage())) {
        Ok(Ok(u)) => out(serde_json::json!({ "ok": true, "usage": u }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in session_usage"),
    }
}

/// The context Chorus would hand an agent right now, assembled from the
/// ledger exactly as a real turn would.
///
/// This is the app's honesty surface: it is not a description of what the
/// agent sees, it *is* what the agent sees. JSON:
/// {"ok":true,"text":"…","tokens":N,"budget":N}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_assembled_context(
    e: *const ChorusEngine,
    budget: i64,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let budget = if budget <= 0 { 120_000 } else { budget };
    match catch_unwind(AssertUnwindSafe(|| engine.session.assemble_context(budget))) {
        Ok(Ok(text)) => {
            use chorus_core::tokens::{CachedCounter, HeuristicCounter, TokenCounter};
            let tokens = CachedCounter::new(HeuristicCounter).count(&text);
            out(serde_json::json!({
                "ok": true, "text": text, "tokens": tokens, "budget": budget
            })
            .to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in assembled_context"),
    }
}

/// The context inspector's data: what the agent saw this turn (tokens per
/// tier, which turns were demoted or dropped and why, memory facts with their
/// relevance score, code items kept/repeated/replaced) and, when `target` is
/// an agent name, what that agent would get if the user switched to it now
/// (its first message and the context at its window).
///
/// Read-only: unlike a real turn it does not bump memory usage counters, and
/// it makes no model or network call. `target` may be null or `""`.
///
/// JSON: {"ok":true,"inspection":{budget,text,tokens,report:{budget,
/// total_tokens,tiers[],conversation{},memory[],code[]},target?:{…}}}
///
/// # Safety
/// `e` must be a live handle; `target` null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_context_inspect(
    e: *const ChorusEngine,
    budget: i64,
    target: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    let budget = if budget <= 0 { 120_000 } else { budget };
    let target = borrow(target).unwrap_or("").to_string();
    match catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::inspector::inspect(&engine.session, budget, &target, None)
    })) {
        Ok(Ok(i)) => out(serde_json::json!({ "ok": true, "inspection": i }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in context_inspect"),
    }
}

// ---- session picker + agent inventory ---------------------------

#[derive(Serialize)]
struct SessionSummaryJson {
    id: i64,
    title: String,
    cwd: String,
    started_ms: i64,
    last_ms: i64,
    events: i64,
    agents: Vec<String>,
    goal: String,
    forked_from: Option<i64>,
    cost_usd: Option<f64>,
    copy: bool,
}

/// Every session in `db_path`, newest activity first — the shell's session
/// picker. Does not need (or open) a `ChorusEngine`: this is a store-level
/// query, one connection for however many sessions exist.
/// JSON: {"ok":true,"sessions":[{"id":N,"title":"...","cwd":"...",
///        "started_ms":N,"last_ms":N,"events":N,"agents":["..."],
///        "goal":"...","forked_from":N|null,"cost_usd":X|null}, ...]}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_sessions(db_path: *const c_char) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| chorus_cli::session::list_sessions(&db)));
    match r {
        Ok(Ok(rows)) => {
            let sessions: Vec<SessionSummaryJson> = rows
                .into_iter()
                .map(|s| SessionSummaryJson {
                    id: s.id,
                    title: s.title,
                    cwd: s.cwd,
                    started_ms: s.started_ms,
                    last_ms: s.last_ms,
                    events: s.events,
                    agents: s.agents,
                    goal: s.goal,
                    forked_from: s.forked_from,
                    cost_usd: s.cost_usd,
                    copy: s.copy,
                })
                .collect();
            out(serde_json::json!({ "ok": true, "sessions": sessions }).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in list_sessions"),
    }
}

#[derive(Serialize)]
struct ModelChoiceJson {
    id: String,
    label: String,
    is_default: bool,
}

#[derive(Serialize)]
struct AgentInfoJson {
    id: String,
    label: String,
    models: Vec<ModelChoiceJson>,
    auth: &'static str,
    model_source: &'static str,
    hint: String,
    detail: String,
    missing_tool: Option<String>,
}

fn agent_info_json(a: chorus_cli::agents::AgentInfo) -> AgentInfoJson {
    AgentInfoJson {
        id: a.id,
        label: a.label,
        models: a
            .models
            .into_iter()
            .map(|m| ModelChoiceJson {
                id: m.id,
                label: m.label,
                is_default: m.is_default,
            })
            .collect(),
        auth: a.auth.as_str(),
        model_source: a.model_source.as_str(),
        hint: a.hint,
        detail: a.detail,
        missing_tool: a.missing_tool,
    }
}

/// Pin the model an agent should run, by the id it reports itself
/// (`chorus_list_agents` → `models[].id`). Empty `model` clears the pin.
///
/// Session-scoped and applied when the next turn opens its ACP session, so
/// calling it between turns is enough — and calling it *is* required: without
/// it a model picker only changes a label.
///
/// # Safety
/// `agent` and `model` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_model(
    e: *mut ChorusEngine,
    agent: *const c_char,
    model: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let (Some(agent), Some(model)) = (borrow(agent), borrow(model)) else {
        return err("agent/model must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.set_model(agent, model);
    }));
    match r {
        Ok(()) => out(serde_json::json!({ "ok": true }).to_string()),
        Err(_) => err("panic in set_model"),
    }
}

/// Start `agent`'s bridge in the background so the next turn skips npx,
/// `initialize` and `session/new`, in the mode `chorus_run_turn_auto` uses. Cheap and best-effort: call it when a
/// session opens, the model picker changes, or the user starts typing.
///
/// # Safety
/// `agent` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_prewarm(
    e: *mut ChorusEngine,
    agent: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(agent) = borrow(agent) else {
        return err("agent must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.prewarm(agent);
    }));
    match r {
        Ok(()) => out(serde_json::json!({ "ok": true }).to_string()),
        Err(_) => err("panic in prewarm"),
    }
}

/// Where the ledger for project `folder` lives (`…/Application Support/Chorus/projects/…`),
/// moving an old `<folder>/.chorus/store.db` there on first call. Returns
/// `{"ok":true,"path":"…"}`.
///
/// # Safety
/// `folder` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_project_store_path(folder: *const c_char) -> *mut c_char {
    let Some(folder) = borrow(folder) else {
        return err("folder must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_core::project_data::store_path(std::path::Path::new(folder))
    }));
    match r {
        Ok(p) => out(serde_json::json!({ "ok": true, "path": p.to_string_lossy() }).to_string()),
        Err(_) => err("panic in project_store_path"),
    }
}

/// Presets chosen this run, by store and session id (every project's store
/// numbers its sessions from 1). The Swift shell opens a fresh
/// engine handle on every session switch, so the choice has to outlive the
/// handle; it does not outlive the process (no schema for it yet).
type RoutePresets = std::collections::HashMap<(String, i64), RoutePreset>;

fn route_presets() -> &'static std::sync::Mutex<RoutePresets> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<RoutePresets>> = std::sync::OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn remembered_preset(s: &Session) -> Option<RoutePreset> {
    route_presets().lock().ok()?.get(&(s.store_key(), s.session_id())).copied()
}

fn preset_json(current: Option<RoutePreset>) -> String {
    let hint = |p: RoutePreset| match p {
        RoutePreset::Economy => "ใช้รุ่นและระดับคิดต่ำกว่าปกติหนึ่งขั้น เมื่ออยากประหยัดโควตา",
        RoutePreset::Balanced => "เลือกตามความยากของงาน ถ้าเสมอกันเลือกตัวที่ถูกกว่า",
        RoutePreset::Max => "ใช้รุ่นและระดับคิดสูงกว่าปกติหนึ่งขั้น อย่างน้อยรุ่นกลาง",
    };
    let presets: Vec<_> = RoutePreset::ALL
        .into_iter()
        .map(|p| serde_json::json!({ "id": p.as_str(), "label": p.label(), "hint": hint(p) }))
        .collect();
    serde_json::json!({
        "ok": true,
        "preset": current.map(RoutePreset::as_str),
        "label": current.map(RoutePreset::label),
        "presets": presets,
    })
    .to_string()
}

/// The session's route preset, or `null` when it was never set in this
/// run (the shell then applies its Settings default with
/// `chorus_set_route_preset`). Also lists every preset with its Thai label
/// and one-line hint, so the menu draws from here.
/// JSON: {"ok":true,"preset":"balanced"|null,"label":"สมดุล"|null,
///        "presets":[{"id","label","hint"}, ...]}
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_route_preset(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    out(preset_json(remembered_preset(&engine.session)))
}

/// Set the session's route preset (`economy` | `balanced` | `max`).
/// Unknown names are an error rather than a silent Balanced.
/// JSON: same shape as `chorus_route_preset`.
///
/// # Safety
/// `e` must be a live engine handle; `preset` a valid UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_route_preset(
    e: *mut ChorusEngine,
    preset: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(preset) = borrow(preset).and_then(RoutePreset::parse) else {
        return err("preset must be economy, balanced or max");
    };
    engine.session.set_route_preset(preset);
    let key = (engine.session.store_key(), engine.session.session_id());
    if let Ok(mut map) = route_presets().lock() {
        map.insert(key, preset);
    }
    out(preset_json(Some(preset)))
}

/// Every skill an agent in this workspace could see, grouped by where it lives:
/// `chorus` (`.chorus/skills`, projected to every agent), `project`
/// (`.claude/skills`, `.agents/skills`), and the user-global roots — `agents`
/// (`~/.agents/skills`), `user` (`~/.claude/skills`), `codex`, `gemini`.
/// See [`chorus_core::skills::visible_roots`]. Read-only.
/// Each also carries `scripts`, `findings` and a `badge` from the script scan
/// (`skill_scan`). JSON: {"ok":true,"skills":[{"name","description","path","source","scripts","findings","badge"}]}
///
/// # Safety
/// `cwd` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_skills(cwd: *const c_char) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        chorus_core::skills::list_visible(std::path::Path::new(cwd), home.as_deref())
            .into_iter()
            .map(|s| {
                // G4: attached scripts and what in them looks dangerous.
                let scan = chorus_core::skill_scan::scan_dir(&s.dir);
                serde_json::json!({
                    "name": s.name, "description": s.description,
                    "path": s.dir.join("SKILL.md").to_string_lossy(), "source": s.source,
                    "scripts": scan.scripts, "findings": scan.findings, "badge": scan.badge(),
                })
            })
            .collect::<Vec<_>>()
    }));
    match r {
        Ok(skills) => out(serde_json::json!({ "ok": true, "skills": skills }).to_string()),
        Err(_) => err("panic in list_skills"),
    }
}

/// Every account of every agent with what is known about its usage: Codex's
/// own 5-hour/weekly percentages, and for Claude the last limit it hit.
/// JSON: {"ok":true,"accounts":[{name,agent,account,dir,ready,login,rate_limits,hit,quota_note,label?,icon?,color?}]}
#[no_mangle]
pub extern "C" fn chorus_usage_report() -> *mut c_char {
    match catch_unwind(chorus_cli::limits::usage_report) {
        Ok(rows) => out(serde_json::json!({ "ok": true, "accounts": rows }).to_string()),
        Err(_) => err("panic in usage_report"),
    }
}

/// Add an extra account (`name` = a-z0-9-_) for `agent`. Creates its config
/// dir; the user then logs in with the returned command.
/// JSON: {"ok":true,"dir":"…","login":"…"}
///
/// # Safety
/// `agent` and `name` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_add_account(
    agent: *const c_char,
    name: *const c_char,
) -> *mut c_char {
    let (Some(agent), Some(name)) = (borrow(agent), borrow(name)) else {
        return err("agent/name must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| chorus_cli::accounts::add(agent, name))) {
        Ok(Ok(dir)) => out(serde_json::json!({
            "ok": true,
            "dir": dir.to_string_lossy(),
            "login": chorus_cli::accounts::login_command(agent, Some(name)),
        })
        .to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in add_account"),
    }
}

/// Create an account from a look: `spec` = {"label","icon","color","slug"?}.
/// The directory name comes from `slug` (else the label's ASCII part) and is
/// made unique; the label can be any language. JSON: {"ok":true,"name":"work",
/// "dir":"…","login":"…"}
///
/// # Safety
/// `agent` and `spec` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_create_account(
    agent: *const c_char,
    spec: *const c_char,
) -> *mut c_char {
    let (Some(agent), Some(spec)) = (borrow(agent), borrow(spec)) else {
        return err("agent/spec must be valid UTF-8");
    };
    #[derive(serde::Deserialize)]
    struct Spec {
        slug: Option<String>,
        #[serde(flatten)]
        look: chorus_cli::accounts::Meta,
    }
    let Ok(spec) = serde_json::from_str::<Spec>(spec) else {
        return err("spec is not valid JSON");
    };
    match catch_unwind(AssertUnwindSafe(|| -> Result<(String, std::path::PathBuf), String> {
        let name = chorus_cli::accounts::free_name(agent, spec.slug.as_deref(), spec.look.label.as_deref());
        let dir = chorus_cli::accounts::add(agent, &name).map_err(|e| format!("{e:#}"))?;
        chorus_cli::accounts::set_meta(agent, Some(&name), spec.look).map_err(|e| format!("{e:#}"))?;
        Ok((name, dir))
    })) {
        Ok(Ok((name, dir))) => out(serde_json::json!({
            "ok": true,
            "name": name,
            "dir": dir.to_string_lossy(),
            "login": chorus_cli::accounts::login_command(agent, Some(&name)),
        })
        .to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in create_account"),
    }
}

/// The app's Login button. `action` = `start` (the CLI opens the provider's
/// page), `status`, `code` (`code` = what the page showed; it goes to the CLI
/// only) or `cancel`. `name` is empty for the CLI's own login.
/// JSON: {"ok":true,"login":null|{"phase":"starting"|"waiting"|"done"|"failed",
/// "url","wants_code","error"}}
///
/// # Safety
/// Every pointer must be a valid NUL-terminated UTF-8 string; `code` may be NULL.
#[no_mangle]
pub unsafe extern "C" fn chorus_login(
    agent: *const c_char,
    name: *const c_char,
    action: *const c_char,
    code: *const c_char,
) -> *mut c_char {
    use chorus_cli::login;
    let (Some(agent), Some(name), Some(action)) = (borrow(agent), borrow(name), borrow(action)) else {
        return err("agent/name/action must be valid UTF-8");
    };
    let account = (!name.is_empty()).then_some(name);
    let code = if code.is_null() { None } else { borrow(code) };
    match catch_unwind(AssertUnwindSafe(|| -> Result<Option<login::Status>, String> {
        match action {
            "start" => login::start(agent, account).map_err(|e| format!("{e:#}"))?,
            "status" => {}
            "code" => login::submit_code(agent, account, code.unwrap_or_default()).map_err(|e| format!("{e:#}"))?,
            "cancel" => login::cancel(agent, account),
            other => return Err(format!("unknown login action {other}")),
        }
        Ok(login::status(agent, account))
    })) {
        Ok(Ok(status)) => out(serde_json::json!({ "ok": true, "login": status }).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in login"),
    }
}

/// Change an account's name / icon / colour. `name` is the directory name
/// (`work`), or empty for the CLI's own login. `look` = {"label","icon",
/// "color"}; missing fields are cleared. JSON: {"ok":true}
///
/// # Safety
/// `agent`, `name` and `look` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_account_look(
    agent: *const c_char,
    name: *const c_char,
    look: *const c_char,
) -> *mut c_char {
    let (Some(agent), Some(name), Some(look)) = (borrow(agent), borrow(name), borrow(look)) else {
        return err("arguments must be valid UTF-8");
    };
    let Ok(look) = serde_json::from_str::<chorus_cli::accounts::Meta>(look) else {
        return err("look is not valid JSON");
    };
    let account = (!name.is_empty()).then_some(name);
    match catch_unwind(AssertUnwindSafe(|| chorus_cli::accounts::set_meta(agent, account, look))) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in set_account_look"),
    }
}

/// Remove an extra account and its config dir (its login). JSON: {"ok":true}
///
/// # Safety
/// `agent` and `name` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_remove_account(
    agent: *const c_char,
    name: *const c_char,
) -> *mut c_char {
    let (Some(agent), Some(name)) = (borrow(agent), borrow(name)) else {
        return err("agent/name must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::accounts::remove(agent, name)
    })) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in remove_account"),
    }
}

/// Rename a session. JSON: {"ok":true}
///
/// # Safety
/// `db_path` and `title` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_rename_session(
    db_path: *const c_char,
    id: i64,
    title: *const c_char,
) -> *mut c_char {
    let (Some(db), Some(title)) = (borrow(db_path), borrow(title)) else {
        return err("db_path/title must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::session::rename_session(&PathBuf::from(db), id, title)
    })) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in rename_session"),
    }
}

/// Delete a session and its events, and the copy of the project it worked in.
/// Refused if another session forked from it, or — unless `force` — while the
/// copy holds work the project does not have (`chorus_unmerged_files`). Close
/// the session first if it is open. JSON: {"ok":true}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_delete_session(db_path: *const c_char, id: i64, force: i32) -> *mut c_char {
    let Some(db) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::session::delete_session(&PathBuf::from(db), id, force != 0)
    })) {
        Ok(Ok(())) => out(serde_json::json!({ "ok": true }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in delete_session"),
    }
}

/// Files that would be lost with session `id`: work in its own copy of the
/// project that was never merged. JSON: {"ok":true,"files":["..."]}
///
/// # Safety
/// `db_path` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_unmerged_files(db_path: *const c_char, id: i64) -> *mut c_char {
    let Some(db) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| chorus_cli::session::unmerged_files(Path::new(db), id)));
    match r {
        Ok(Ok(files)) => out(serde_json::json!({ "ok": true, "files": files }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in unmerged_files"),
    }
}

/// Where this session works. `project` is the project folder when the session
/// has its own copy of it, else null.
/// JSON: {"ok":true,"cwd":"...","project":"..."|null}
///
/// # Safety
/// `e` must be a live handle from `chorus_engine_open`/`_reopen`.
#[no_mangle]
pub unsafe extern "C" fn chorus_session_place(e: *const ChorusEngine) -> *mut c_char {
    let Some(e) = e.as_ref() else { return err("null engine") };
    let s = &e.session;
    out(serde_json::json!({ "ok": true, "cwd": s.cwd(), "project": s.copy_of() }).to_string())
}

/// What the copy at `cwd` has that its project does not. Takes no handle:
/// it only reads, so it may run beside a turn.
/// JSON: {"ok":true,"files":[...],"left_out":[...],"conflicts":[...]}
///
/// # Safety
/// `cwd` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_copy_status(cwd: *const c_char) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| chorus_core::session_copy::status(Path::new(cwd)))) {
        Ok(Ok(s)) => out(serde_json::json!({
            "ok": true, "files": s.files, "left_out": s.left_out, "conflicts": s.conflicts,
        })
        .to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in copy_status"),
    }
}

/// Bring the session's copy into its project as uncommitted edits. `conflict`
/// means both sides changed `files` and the project was not touched.
/// JSON: {"ok":true,"result":"merged"|"nothing"|"conflict","files":[...]}
///
/// # Safety
/// `e` must be a live handle, used from one thread at a time.
#[no_mangle]
pub unsafe extern "C" fn chorus_copy_merge(e: *mut ChorusEngine) -> *mut c_char {
    use chorus_core::session_copy::Merge;
    let Some(e) = e.as_mut() else { return err("null engine") };
    match catch_unwind(AssertUnwindSafe(|| e.session.merge_copy())) {
        Ok(Ok(m)) => {
            let (result, files) = match m {
                Merge::Nothing => ("nothing", Vec::new()),
                Merge::Merged(f) => ("merged", f),
                Merge::Conflict(f) => ("conflict", f),
            };
            out(serde_json::json!({ "ok": true, "result": result, "files": files }).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in copy_merge"),
    }
}

/// Put the project's side of a conflict into the copy, for the agent to settle
/// there. `prompt` is the message to send it. No files = nothing conflicts now.
/// JSON: {"ok":true,"files":[...],"prompt":"..."}
///
/// # Safety
/// `e` must be a live handle, used from one thread at a time.
#[no_mangle]
pub unsafe extern "C" fn chorus_copy_take_conflicts(e: *mut ChorusEngine) -> *mut c_char {
    let Some(e) = e.as_mut() else { return err("null engine") };
    match catch_unwind(AssertUnwindSafe(|| e.session.take_conflicts())) {
        Ok(Ok((files, prompt))) => {
            out(serde_json::json!({ "ok": true, "files": files, "prompt": prompt }).to_string())
        }
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in copy_take_conflicts"),
    }
}

/// Ask an agent for its current model list (opens a real ACP session in
/// `cwd`, so it is slow — call off the UI thread) and refresh the cache that
/// `chorus_list_agents` reads. JSON: {"ok":true,"count":N}
///
/// # Safety
/// `agent_id` and `cwd` must be valid NUL-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_refresh_models(
    agent_id: *const c_char,
    cwd: *const c_char,
) -> *mut c_char {
    let (Some(agent_id), Some(cwd)) = (borrow(agent_id), borrow(cwd)) else {
        return err("agent_id/cwd must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::agents::refresh_models(agent_id, std::path::Path::new(cwd))
    }));
    match r {
        Ok(Ok(m)) => out(serde_json::json!({ "ok": true, "count": m.len() }).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in refresh_models"),
    }
}

/// Every agent Chorus knows how to bridge to, with whether it can run right
/// now. Cheap and non-blocking — no login, no network (see `chorus_cli::agents`).
/// JSON: {"ok":true,"agents":[{"id":"...","label":"...",
///        "models":[{"id":"...","label":"...","is_default":true}, ...],
///        "auth":"ok"|"needs_login"|"missing_cli",
///        "model_source":"probed"|"env"|"fallback","hint":"...","detail":"..."}, ...]}
#[no_mangle]
pub extern "C" fn chorus_list_agents() -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(chorus_cli::agents::list_agents));
    match r {
        Ok(agents) => {
            let agents: Vec<AgentInfoJson> = agents.into_iter().map(agent_info_json).collect();
            out(serde_json::json!({ "ok": true, "agents": agents }).to_string())
        }
        Err(_) => err("panic in list_agents"),
    }
}

/// One agent's current runnability, by id ("claude" | "codex"). Same shape
/// as one entry of `chorus_list_agents`.
///
/// # Safety
/// `agent_id` must be a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_auth_status(agent_id: *const c_char) -> *mut c_char {
    let Some(agent_id) = borrow(agent_id) else {
        return err("agent_id must be valid UTF-8");
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_cli::agents::auth_status(agent_id)
    }));
    match r {
        Ok(a) => out(serde_json::to_string(&agent_info_json(a)).unwrap()),
        Err(_) => err("panic in auth_status"),
    }
}

#[derive(Serialize)]
struct HandoffAutoJson {
    ok: bool,
    to: String,
    goal: String,
    echo_back: String,
}

/// One-click handoff: goal/done/pending/constraints all come from the
/// session's own `task_state()` — the caller passes nothing but `to` and a
/// permission `level`. `level` maps through `Policy::from_level`
/// (0 deny · 1 read-only · 2 allow).
/// JSON: {"ok":true,"to":"...","goal":"...","echo_back":"..."}
///
/// # Safety
/// `e` must be a live engine handle; `to` a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_handoff_auto(
    e: *mut ChorusEngine,
    to: *const c_char,
    level: c_int,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(to) = borrow(to) else {
        return err("to must be valid UTF-8");
    };
    let policy = Policy::from_level(level);

    let r = catch_unwind(AssertUnwindSafe(|| {
        engine.session.handoff_auto(to, "openai", policy)
    }));
    match r {
        Ok(Ok(h)) => out(serde_json::to_string(&HandoffAutoJson {
            ok: true,
            to: h.to,
            goal: h.brief.goal.clone(),
            echo_back: h.echo_back,
        })
        .unwrap()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in handoff_auto"),
    }
}

/// Prepare a handoff to agent `to` in the background (the user picked another
/// provider's model in the composer). Builds the brief from the ledger by rules
/// (no model call, no ledger write) and holds it: the next turn to `to` carries
/// it. JSON: `{"ok":true,"to":"…","from":"…","goal":"…","done":[…],"pending":[…],
/// "constraints":[…],"markdown":"…"}`.
///
/// # Safety
/// `e` must be a live engine handle; `to` a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn chorus_prepare_handoff(e: *mut ChorusEngine, to: *const c_char) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(to) = borrow(to) else {
        return err("to must be valid UTF-8");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.prepare_handoff(to))) {
        Ok(Ok(b)) => out(serde_json::json!({
            "ok": true,
            "to": to,
            "from": b.handoff.from,
            "goal": b.goal,
            "done": b.done,
            "pending": b.pending,
            "constraints": b.constraints,
            "markdown": b.render_markdown(),
        })
        .to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in prepare_handoff"),
    }
}

/// Drop the prepared handoff (the user switched back). Always `{"ok":true}`.
///
/// # Safety
/// `e` must be a live engine handle.
#[no_mangle]
pub unsafe extern "C" fn chorus_cancel_handoff(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    engine.session.cancel_prepared_handoff();
    out(serde_json::json!({"ok": true}).to_string())
}

/// Build file tree for workspace with git statuses and agent focus marker.
///
/// # Safety
/// `cwd` and `focus_file` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_file_tree_json(
    cwd: *const c_char,
    focus_file: *const c_char,
    max_depth: c_int,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let focus = borrow(focus_file);
    let depth = if max_depth <= 0 {
        6
    } else {
        max_depth as usize
    };

    let r = catch_unwind(AssertUnwindSafe(|| {
        let tree = chorus_core::file_tree::build_file_tree(Path::new(cwd), focus, depth);
        serde_json::to_string(&serde_json::json!({
            "ok": true,
            "tree": tree
        }))
        .unwrap()
    }));

    match r {
        Ok(s) => out(s),
        Err(_) => err("panic in file_tree_json"),
    }
}

/// Compute Myers aligned diff with spacer lines for side-by-side or unified view.
///
/// # Safety
/// `old_text`, `new_text` and `path` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_aligned_diff_json(
    old_text: *const c_char,
    new_text: *const c_char,
    path: *const c_char,
) -> *mut c_char {
    let old_str = borrow(old_text).unwrap_or("");
    let new_str = borrow(new_text).unwrap_or("");
    let p = borrow(path).unwrap_or("file");

    let r = catch_unwind(AssertUnwindSafe(|| {
        let diff = chorus_core::diff_align::align_file_diff(p, old_str, new_str);
        serde_json::to_string(&serde_json::json!({
            "ok": true,
            "diff": diff
        }))
        .unwrap()
    }));

    match r {
        Ok(s) => out(s),
        Err(_) => err("panic in aligned_diff_json"),
    }
}

/// Add an inline review comment.
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// `path`, `comment` and `snippet` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_add_review_comment(
    e: *mut ChorusEngine,
    path: *const c_char,
    line: c_int,
    comment: *const c_char,
    snippet: *const c_char,
) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let Some(path) = borrow(path) else {
        return err("path must be valid UTF-8");
    };
    let Some(comment) = borrow(comment) else {
        return err("comment must be valid UTF-8");
    };
    let snippet = borrow(snippet);

    let session_id = engine.session.session_id();
    let conn = engine.session.store().conn();

    match chorus_core::review::add_review_comment(
        conn,
        session_id,
        path,
        line as usize,
        comment,
        snippet,
    ) {
        Ok(id) => out(serde_json::json!({"ok": true, "id": id}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// List pending inline review comments for the current session.
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_pending_review_comments(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let session_id = engine.session.session_id();
    let conn = engine.session.store().conn();

    match chorus_core::review::list_pending_comments(conn, session_id) {
        Ok(comments) => out(serde_json::json!({"ok": true, "comments": comments}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Clear pending review comments for the current session.
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_clear_review_comments(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let session_id = engine.session.session_id();
    let conn = engine.session.store().conn();

    match chorus_core::review::clear_pending_comments(conn, session_id) {
        Ok(_) => out(serde_json::json!({"ok": true}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Generate agent steering prompt from pending review comments.
///
/// # Safety
/// `e` must be null or a live handle from `chorus_engine_open`/`_reopen`.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_review_steering_prompt(e: *mut ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_mut() else {
        return err("null engine");
    };
    let session_id = engine.session.session_id();
    let conn = engine.session.store().conn();

    match chorus_core::review::list_pending_comments(conn, session_id) {
        Ok(comments) => {
            let prompt = chorus_core::review::generate_steering_prompt(&comments);
            out(serde_json::json!({"ok": true, "prompt": prompt}).to_string())
        }
        Err(e) => err(format!("{e:#}")),
    }
}

/// Provision an isolated git worktree for an agent.
///
/// # Safety
/// `cwd` and `role` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_create_worktree(
    cwd: *const c_char,
    role: *const c_char,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let role = borrow(role).unwrap_or("agent");

    match chorus_core::worktrees::create_worktree(Path::new(cwd), role) {
        Ok(info) => out(serde_json::json!({"ok": true, "worktree": info}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// List active git worktrees.
///
/// # Safety
/// `cwd` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_worktrees(cwd: *const c_char) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };

    match chorus_core::worktrees::list_active_worktrees(Path::new(cwd)) {
        Ok(worktrees) => out(serde_json::json!({"ok": true, "worktrees": worktrees}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Merge a worktree branch into current workspace.
///
/// # Safety
/// `cwd` and `branch` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_merge_worktree(
    cwd: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let Some(branch) = borrow(branch) else {
        return err("branch must be valid UTF-8");
    };

    match chorus_core::worktrees::merge_worktree(Path::new(cwd), branch) {
        Ok(outcome) => out(serde_json::json!({"ok": true, "outcome": outcome}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Discard and delete an active worktree.
///
/// # Safety
/// `cwd` and `branch` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_remove_worktree(
    cwd: *const c_char,
    branch: *const c_char,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let Some(branch) = borrow(branch) else {
        return err("branch must be valid UTF-8");
    };

    match chorus_core::worktrees::discard_worktree_by_branch(Path::new(cwd), branch) {
        Ok(()) => out(serde_json::json!({"ok": true}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// The total monetary cost of a session in USD from bridge-reported cost,
/// or -1.0 when no cost has been reported.
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_session_cost_usd(db_path: *const c_char, session_id: i64) -> f64 {
    let Some(db) = borrow(db_path) else {
        return -1.0;
    };
    let Ok(store) = chorus_core::Store::open(Path::new(db)) else {
        return -1.0;
    };
    chorus_core::ledger::session_cost_usd(store.conn(), session_id)
        .ok()
        .flatten()
        .unwrap_or(-1.0)
}

fn open_router_store(db_path: Option<&str>) -> std::result::Result<chorus_core::Store, String> {
    let resolved = if let Some(p) = db_path.filter(|p| !p.trim().is_empty()) {
        let path = std::path::PathBuf::from(p);
        if path.is_file() || path.extension().is_some_and(|ext| ext == "db") {
            path
        } else {
            chorus_core::project_data::store_path(&path)
        }
    } else {
        std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join(".chorus/store.db"))
            .ok_or_else(|| "HOME environment variable not set".to_string())?
    };

    if let Some(parent) = resolved.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    chorus_core::Store::open(&resolved).map_err(|e| format!("{e:#}"))
}

/// Instant in-process fast routing decision (<5ms) with learned memory lookup.
/// Only overrides learned under `preset` (null = Balanced) are consulted.
///
/// # Safety
/// `prompt` and `preset` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_route_fast_json(
    prompt: *const c_char,
    preset: *const c_char,
) -> *mut c_char {
    let p = borrow(prompt).unwrap_or("");
    let preset = borrow_preset(preset);
    let store = open_router_store(None).ok();
    let conn = store.as_ref().map(|s| s.conn());
    let decision = chorus_core::local_router::route_task_fast_with_db(conn, p, &[], preset);
    out(serde_json::json!({"ok": true, "decision": decision}).to_string())
}

/// List routes learned by the router flywheel.
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_router_list_learned_json(db_path: *const c_char) -> *mut c_char {
    let path = borrow(db_path);
    let store = match open_router_store(path) {
        Ok(s) => s,
        Err(e) => return err(e),
    };

    match chorus_core::local_router::list_learned_routes(store.conn(), 50) {
        Ok(routes) => out(serde_json::json!({ "ok": true, "routes": routes }).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Record a choice the *user* made, under the preset active at the time
/// (null = Balanced). The router's own picks must not be recorded.
///
/// # Safety
/// `db_path`, `prompt`, `model`, `agent`, `reason` and `preset` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_router_record_learned_json(
    db_path: *const c_char,
    prompt: *const c_char,
    model: *const c_char,
    agent: *const c_char,
    reason: *const c_char,
    preset: *const c_char,
) -> *mut c_char {
    let preset = borrow_preset(preset);
    let path = borrow(db_path);
    let p = borrow(prompt).unwrap_or("");
    let m = borrow(model).unwrap_or("");
    let a = borrow(agent).unwrap_or("");
    let r = borrow(reason).unwrap_or("");

    let store = match open_router_store(path) {
        Ok(s) => s,
        Err(e) => return err(e),
    };

    match chorus_core::local_router::record_route_learning(store.conn(), p, m, a, r, preset) {
        Ok(item) => out(serde_json::json!({ "ok": true, "route": item }).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Clear all learned route history.
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_router_clear_learned_json(db_path: *const c_char) -> *mut c_char {
    let path = borrow(db_path);
    let store = match open_router_store(path) {
        Ok(s) => s,
        Err(e) => return err(e),
    };

    match chorus_core::local_router::clear_learned_routes(store.conn()) {
        Ok(()) => out(serde_json::json!({ "ok": true }).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// Learn screen (L3 + L4 + E6): everything the app has learned and may learn.
///
/// `db_path` is the project's ledger (`<project>/.chorus/store.db`), `cwd` the
/// project folder. JSON: `{"ok":true,"autonomy":"auto|ask|auto_with_tests|off",
/// "drafts":[{name,description,signature,steps,sessions,body}],
/// "outcomes":{cells,counted_turns,min_samples,enabled,steering},
/// "notes":null|"…","notes_enabled":bool}`.
///
/// # Safety
/// `db_path` and `cwd` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_learn_state_json(db_path: *const c_char, cwd: *const c_char) -> *mut c_char {
    let (Some(db), Some(cwd)) = (borrow(db_path), borrow(cwd)) else {
        return err("db_path and cwd are required");
    };
    match catch_unwind(AssertUnwindSafe(|| -> std::result::Result<String, String> {
        let settings = chorus_core::learn::settings_path()
            .map(|p| chorus_core::learn::load_settings(&p))
            .unwrap_or_default();
        let router = open_router_store(None)?;
        let outcomes = chorus_core::outcomes::summary(router.conn()).map_err(|e| format!("{e:#}"))?;
        let ledger = open_router_store(Some(db))?;
        let notes = chorus_core::project_notes::load(ledger.conn(), cwd);
        Ok(serde_json::json!({
            "ok": true,
            "autonomy": settings.autonomy.as_str(),
            "drafts": chorus_core::skill_drafts::list(Path::new(cwd)),
            "outcomes": outcomes,
            "notes": notes,
            "notes_enabled": chorus_core::project_notes::model_from_env().is_some(),
        })
        .to_string())
    })) {
        Ok(Ok(json)) => out(json),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in learn_state"),
    }
}

/// The idle learning pass: score recent turns for the router, queue skill
/// drafts, refresh project notes (only if `CHORUS_SUMMARY_MODEL` is set).
///
/// **Off the engine queue:** it opens its own connections, so run it on a
/// separate queue after the user goes quiet. Bounded by a few seconds, plus
/// one local-model call when notes are enabled.
/// JSON: `{"ok":true,"outcome_turns":N,"new_drafts":["…"],"notes":"…","hit_budget":false}`
///
/// `cwd` may be null: the project is then the one the ledger belongs to
/// (`project_data::workspace_of`).
///
/// # Safety
/// `db_path` and `cwd` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_learn_idle_json(db_path: *const c_char, cwd: *const c_char) -> *mut c_char {
    let Some(db) = borrow(db_path) else {
        return err("db_path is required");
    };
    let Some(cwd) = borrow(cwd)
        .map(PathBuf::from)
        .or_else(|| chorus_core::project_data::workspace_of(Path::new(db)))
    else {
        return err("cannot tell which project this ledger belongs to");
    };
    match catch_unwind(AssertUnwindSafe(|| -> std::result::Result<String, String> {
        let settings = chorus_core::learn::settings_path()
            .map(|p| chorus_core::learn::load_settings(&p))
            .unwrap_or_default();
        let ledger = open_router_store(Some(db))?;
        let router = open_router_store(None)?;
        let report = chorus_core::learn::idle_pass(
            ledger.conn(),
            router.conn(),
            db,
            &cwd,
            &settings,
            std::time::Duration::from_secs(3),
        );
        let mut v = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        v["ok"] = serde_json::Value::Bool(true);
        Ok(v.to_string())
    })) {
        Ok(Ok(json)) => out(json),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in learn_idle"),
    }
}

/// Set how much the app may learn without asking: `auto` (default),
/// `ask`, `auto_with_tests` or `off`. Skill drafts are always reviewed by hand.
///
/// # Safety
/// `mode` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_learn_set_autonomy(mode: *const c_char) -> *mut c_char {
    let Some(mode) = borrow(mode).and_then(chorus_core::learn::Autonomy::parse) else {
        return err("mode must be auto, ask, auto_with_tests or off");
    };
    let Some(path) = chorus_core::learn::settings_path() else {
        return err("HOME environment variable not set");
    };
    match chorus_core::learn::save_settings(&path, &chorus_core::learn::Settings { autonomy: mode }) {
        Ok(()) => out(serde_json::json!({"ok": true, "autonomy": mode.as_str()}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// How often the app may interrupt with a question (`ask_policy`).
/// JSON: `{"ok":true,"children":"lead_first|user","lead":"when_stuck|often"}`.
///
/// # Safety
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_ask_policy_json() -> *mut c_char {
    let p = chorus_core::ask_policy::AskPolicy::current();
    let mut v = serde_json::to_value(p).unwrap_or_default();
    v["ok"] = serde_json::Value::Bool(true);
    out(v.to_string())
}

/// Save the ask policy: `{"children":"lead_first|user","lead":"when_stuck|often"}`.
/// A missing key keeps its default. Takes effect from the next turn.
///
/// # Safety
/// `json` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_ask_policy(json: *const c_char) -> *mut c_char {
    let Some(p) = borrow(json).and_then(|j| serde_json::from_str::<chorus_core::ask_policy::AskPolicy>(j).ok()) else {
        return err("json must be {\"children\":\"lead_first|user\",\"lead\":\"when_stuck|often\"}");
    };
    let Some(path) = chorus_core::ask_policy::AskPolicy::path() else {
        return err("HOME environment variable not set");
    };
    match p.save_to(&path) {
        Ok(()) => {
            let mut v = serde_json::to_value(p).unwrap_or_default();
            v["ok"] = serde_json::Value::Bool(true);
            out(v.to_string())
        }
        Err(e) => err(format!("{e:#}")),
    }
}

/// Accept or reject a queued skill draft. Accepting copies it to
/// `<cwd>/.chorus/skills/<name>/SKILL.md`, where the projector picks it up.
/// `action` is `accept` or `reject`. JSON: `{"ok":true,"path":"…"}` on accept.
///
/// # Safety
/// `cwd`, `name` and `action` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_learn_draft_json(
    cwd: *const c_char,
    name: *const c_char,
    action: *const c_char,
) -> *mut c_char {
    let (Some(cwd), Some(name), Some(action)) = (borrow(cwd), borrow(name), borrow(action)) else {
        return err("cwd, name and action are required");
    };
    let cwd = Path::new(cwd);
    match action {
        "accept" => match chorus_core::skill_drafts::accept(cwd, name) {
            Ok(p) => out(serde_json::json!({"ok": true, "path": p}).to_string()),
            Err(e) => err(format!("{e:#}")),
        },
        "reject" => match chorus_core::skill_drafts::reject(cwd, name) {
            Ok(()) => out(serde_json::json!({"ok": true}).to_string()),
            Err(e) => err(format!("{e:#}")),
        },
        _ => err("action must be accept or reject"),
    }
}

/// Search sessions using SQLite FTS5 / LIKE search.
///
/// # Safety
/// `db_path` and `query` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_search_sessions_json(
    db_path: *const c_char,
    query: *const c_char,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let q = borrow(query).unwrap_or("");

    let store = match chorus_core::Store::open(Path::new(db_path)) {
        Ok(s) => s,
        Err(e) => return err(format!("{e:#}")),
    };

    match chorus_core::search::search_sessions(store.conn(), q, 30) {
        Ok(hits) => out(serde_json::json!({"ok": true, "hits": hits}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// A failed call's `error` in words for the person:
/// `{"ok":true,"text":"…","detail":"…"|null,"retry":bool}`.
///
/// # Safety
/// `raw` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_explain_error(raw: *const c_char) -> *mut c_char {
    let e = chorus_core::plain_error::explain(borrow(raw).unwrap_or(""));
    out(serde_json::json!({"ok": true, "text": e.text, "detail": e.detail, "retry": e.retry}).to_string())
}

/// Sessions other tools left on this machine, newest first. An empty or
/// null `query` lists; anything else searches titles, paths and content.
///
/// # Safety
/// `query` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_external_sessions_json(query: *const c_char, limit: c_int) -> *mut c_char {
    let q = borrow(query).unwrap_or("").to_string();
    let limit = limit.clamp(1, 500) as usize;
    match catch_unwind(|| {
        let roots = chorus_cli::accounts::session_roots();
        chorus_core::external_sessions::search(&roots, &q, limit)
    }) {
        Ok(sessions) => out(serde_json::json!({"ok": true, "sessions": sessions}).to_string()),
        Err(_) => err("panic in external_sessions"),
    }
}

/// Import an external session into the ledger at `db_path`.
///
/// # Safety
/// `db_path`, `provider`, `id_or_path` and `cwd` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_external_import_json(
    db_path: *const c_char,
    provider: *const c_char,
    id_or_path: *const c_char,
    cwd: *const c_char,
) -> *mut c_char {
    use chorus_core::external_sessions as ext;
    let (Some(db_path), Some(provider), Some(id)) = (borrow(db_path), borrow(provider), borrow(id_or_path)) else {
        return err("db_path, provider and id_or_path must be valid UTF-8");
    };
    let Some(provider) = ext::Provider::parse(provider) else {
        return err(format!("unknown provider {provider:?}"));
    };
    let cwd = borrow(cwd).filter(|c| !c.is_empty()).map(PathBuf::from);
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<ext::ImportReport, String> {
        let roots = chorus_cli::accounts::session_roots();
        let s = ext::find(&roots, provider, id).ok_or_else(|| format!("ไม่เจอ session {id} ของ {}", provider.label()))?;
        let dir = cwd
            .or_else(|| s.cwd.as_ref().map(PathBuf::from).filter(|p| p.is_dir()))
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .ok_or("no working directory")?;
        let dir = dir.canonicalize().unwrap_or(dir);
        let store = chorus_core::Store::open(Path::new(db_path)).map_err(|e| format!("{e:#}"))?;
        ext::import(store.conn(), &s, &dir.to_string_lossy()).map_err(|e| format!("{e:#}"))
    }));
    match result {
        Ok(Ok(r)) => out(serde_json::json!({
            "ok": true,
            "session_id": r.session_id,
            "events": r.events,
            "reused": r.reused,
            "not_appended": r.not_appended,
        })
        .to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in external_import"),
    }
}

/// Export session to Markdown.
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_export_session_md(
    db_path: *const c_char,
    session_id: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };

    let store = match chorus_core::Store::open(Path::new(db_path)) {
        Ok(s) => s,
        Err(e) => return err(format!("{e:#}")),
    };

    match chorus_core::search::export_session_markdown(store.conn(), session_id) {
        Ok(md) => out(serde_json::json!({"ok": true, "markdown": md}).to_string()),
        Err(e) => err(format!("{e:#}")),
    }
}

/// List available agent roles (built-in + .chorus/agents/*.md).
///
/// # Safety
/// `cwd` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_roles(cwd: *const c_char) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let roles = chorus_core::roles::load_roles(Path::new(cwd));
    out(serde_json::json!({"ok": true, "roles": roles}).to_string())
}

/// Save an agent role definition to .chorus/agents/<name>.md.
///
/// # Safety
/// `cwd` and `role_json` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_save_role(
    cwd: *const c_char,
    role_json: *const c_char,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let Some(rj) = borrow(role_json) else {
        return err("role_json must be valid UTF-8");
    };

    let role: chorus_core::roles::AgentRole = match serde_json::from_str(rj) {
        Ok(r) => r,
        Err(e) => return err(format!("invalid role JSON: {e}")),
    };

    match role.save_to_dir(Path::new(cwd)) {
        Ok(path) => out(serde_json::json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "name": role.name
        })
        .to_string()),
        Err(e) => err(format!("failed to save role: {e}")),
    }
}

/// Delete a custom agent role from .chorus/agents/<name>.md.
///
/// # Safety
/// `cwd` and `name` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_delete_role(
    cwd: *const c_char,
    name: *const c_char,
) -> *mut c_char {
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let Some(name) = borrow(name) else {
        return err("name must be valid UTF-8");
    };

    match chorus_core::roles::delete_role(Path::new(cwd), name) {
        Ok(_) => out(serde_json::json!({"ok": true}).to_string()),
        Err(e) => err(format!("failed to delete role: {e}")),
    }
}

/// Synthesize an agent role via AI heuristic / generator.
///
/// # Safety
/// `task` and `name_hint` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_synthesize_role(
    task: *const c_char,
    write_mode: bool,
    name_hint: *const c_char,
) -> *mut c_char {
    let Some(task) = borrow(task) else {
        return err("task must be valid UTF-8");
    };
    let hint = borrow(name_hint).filter(|s| !s.is_empty());

    let role = chorus_core::roles::synthesize_role(task, write_mode, hint);
    out(serde_json::json!({"ok": true, "role": role}).to_string())
}

/// List subagents for a session (or all subagents in DB if parent_sess <= 0).
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_list_subagents(
    db_path: *const c_char,
    parent_sess: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let parent = if parent_sess > 0 {
            Some(parent_sess)
        } else {
            None
        };
        let subs = chorus_core::agent_control::list_subagents(store.conn(), parent)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(chorus_core::agent_control::for_people)
            .collect::<Vec<_>>();
        Ok(serde_json::json!({ "ok": true, "subagents": subs }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in list_subagents"),
    }
}

/// Cancel a subagent session.
///
/// # Safety
/// `db_path` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_cancel_subagent(
    db_path: *const c_char,
    subagent_id: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let sub = chorus_core::agent_control::cancel_agent(
            store.conn(),
            subagent_id,
            Some("Cancelled by user"),
        )
        .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true, "subagent": sub }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in cancel_subagent"),
    }
}

/// Send a message to a child subagent.
///
/// # Safety
/// `db_path` and `message` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_message_subagent(
    db_path: *const c_char,
    subagent_id: i64,
    message: *const c_char,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let Some(message) = borrow(message) else {
        return err("message must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let actor =
            chorus_core::actor::intern(store.conn(), "user", "user").map_err(|e| e.to_string())?;
        let msg =
            chorus_core::agent_control::send_message(store.conn(), subagent_id, actor, message)
                .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true, "message": msg }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in message_subagent"),
    }
}

/// Resume a waiting child subagent (e.g. paused at a cap).
///
/// # Safety
/// Caller must pass a valid null-terminated UTF-8 string for `db_path`.
/// The returned pointer must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_resume_subagent(
    db_path: *const c_char,
    subagent_id: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let sub = chorus_core::agent_control::resume_subagent(store.conn(), subagent_id)
            .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true, "subagent": sub }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in resume_subagent"),
    }
}

/// Cancel all running and waiting children of an orchestration.
///
/// # Safety
/// Caller must pass a valid null-terminated UTF-8 string for `db_path`.
/// The returned pointer must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_cancel_orchestration(
    db_path: *const c_char,
    parent_sess: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        chorus_core::agent_control::cancel_orchestration(store.conn(), parent_sess)
            .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in cancel_orchestration"),
    }
}

/// Get the active task checklist for a session.
///
/// # Safety
/// Caller must pass a valid null-terminated UTF-8 string for `db_path`.
/// The returned pointer must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_get_checklist_json(
    db_path: *const c_char,
    session_id: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let items = chorus_core::agent_control::get_checklist(store.conn(), session_id)
            .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true, "items": items }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in get_checklist_json"),
    }
}

/// Numbers for the metrics strip under the chat. Stateless like
/// `chorus_get_checklist_json`: reads the store by path, never the engine
/// queue. `account` is a relay-chain name (`codex`, `claude@work`) whose
/// limit to show; `""` skips the limit lookup, which can spawn the agent CLI
/// on a cold cache, so call it from a background thread.
///
/// Every field may be null (the shell hides it); `tok_per_s` is an estimate.
/// JSON: {"ok":true,"metrics":{tok_per_s,tok_per_s_estimated,cache_hit_pct,
/// cost_usd,context_pct,limit_pct,limit_window}}
///
/// # Safety
/// `db_path` and `account` must be valid null-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_session_metrics(
    db_path: *const c_char,
    session_id: i64,
    account: *const c_char,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let account = borrow(account).unwrap_or("").to_string();
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let m = chorus_cli::metrics::session_metrics(&store, session_id, &account)
            .map_err(|e| format!("{e:#}"))?;
        Ok(serde_json::json!({ "ok": true, "metrics": m }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in session_metrics"),
    }
}

/// Update the active task checklist for a session.
///
/// # Safety
/// Caller must pass valid null-terminated UTF-8 strings for `db_path` and `items_json`.
/// The returned pointer must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_update_checklist_json(
    db_path: *const c_char,
    session_id: i64,
    items_json: *const c_char,
) -> *mut c_char {
    let Some(db_path) = borrow(db_path) else {
        return err("db_path must be valid UTF-8");
    };
    let Some(items_str) = borrow(items_json) else {
        return err("items_json must be valid UTF-8");
    };
    let db = PathBuf::from(db_path);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let items: Vec<chorus_core::agent_control::ChecklistItem> =
            serde_json::from_str(items_str).map_err(|e| e.to_string())?;
        let store = chorus_core::store::Store::open(&db).map_err(|e| e.to_string())?;
        let updated =
            chorus_core::agent_control::update_checklist(store.conn(), session_id, &items)
                .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({ "ok": true, "items": updated }))
    }));
    match r {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in update_checklist_json"),
    }
}

/// List all turn checkpoints for a session.
///
/// # Safety
/// `db` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_checkpoint_list_json(
    db: *const c_char,
    session_id: i64,
) -> *mut c_char {
    let Some(db_path) = borrow(db) else {
        return err("db must be valid UTF-8");
    };
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::Store::open(Path::new(db_path)).map_err(|e| e.to_string())?;
        let records =
            chorus_core::checkpoint_dag::CheckpointDag::list_turn_checkpoints(&store, session_id)
                .map_err(|e| e.to_string())?;
        serde_json::to_value(records).map_err(|e| e.to_string())
    }));

    match result {
        Ok(Ok(val)) => out(serde_json::json!({"ok": true, "checkpoints": val}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in checkpoint list"),
    }
}

/// Time-travel rewind across code and/or ledger history.
///
/// # Safety
/// `db`, `ws` and `mode` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_checkpoint_rewind_json(
    db: *const c_char,
    ws: *const c_char,
    session_id: i64,
    target_seq: i64,
    mode: *const c_char,
) -> *mut c_char {
    let Some(db_path) = borrow(db) else {
        return err("db must be valid UTF-8");
    };
    let Some(ws_path) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    let mode_str = borrow(mode).unwrap_or("code_and_ledger");

    let rewind_mode = match mode_str {
        "code_only" => chorus_core::checkpoint_dag::RewindMode::CodeOnly,
        "ledger_only" => chorus_core::checkpoint_dag::RewindMode::LedgerOnly,
        _ => chorus_core::checkpoint_dag::RewindMode::CodeAndLedger,
    };

    let result = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        let store = chorus_core::Store::open(Path::new(db_path)).map_err(|e| e.to_string())?;
        let ckpt = chorus_core::checkpoint::Checkpoint::open(Path::new(ws_path))
            .map_err(|e| e.to_string())?;
        let summary = chorus_core::checkpoint_dag::CheckpointDag::rewind_to_seq(
            &store,
            &ckpt,
            session_id,
            target_seq,
            rewind_mode,
        )
        .map_err(|e| e.to_string())?;
        serde_json::to_value(summary).map_err(|e| e.to_string())
    }));

    match result {
        Ok(Ok(val)) => out(serde_json::json!({"ok": true, "summary": val}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in checkpoint rewind"),
    }
}

/// Generate a high-density Repo Map using Personalized PageRank in Rust.
///
/// # Safety
/// `ws` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_repo_map_generate_json(
    ws: *const c_char,
    max_tokens: u32,
) -> *mut c_char {
    let Some(ws_path) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    let path = Path::new(ws_path);

    let result = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        // Collect candidate source files
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
                    if matches!(ext, "rs" | "swift" | "ts" | "tsx" | "js" | "py" | "go") {
                        files.push(p);
                    }
                }
            }
        }

        let graph = chorus_core::repo_map::RepoMapEngine::build_graph(path, &files)
            .map_err(|e| e.to_string())?;
        let ranks = chorus_core::repo_map::RepoMapEngine::compute_ppr(&graph, &[], 0.85, 25);
        let map_str = chorus_core::repo_map::RepoMapEngine::render_repo_map(
            &graph,
            &ranks,
            path,
            max_tokens as usize,
        );

        Ok(serde_json::json!({
            "ok": true,
            "symbols_count": graph.definitions.len(),
            "repo_map": map_str
        }))
    }));

    match result {
        Ok(Ok(val)) => out(val.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in repo map generation"),
    }
}

/// Confine project code (checkers, hooks) to the same Seatbelt profile a
/// turn that may write gets. `Err` means no sandbox, and the caller refuses.
fn confine_like_turn(argv: &[String], cwd: &Path) -> Result<Vec<String>, String> {
    chorus_cli::sandbox::wrap(argv, cwd, chorus_cli::sandbox::Profile::Workspace)
}

fn verify_workspace_with(
    store: &chorus_core::trust::TrustStore,
    ws: &Path,
) -> Result<serde_json::Value, String> {
    let consent = store
        .consent(ws, &confine_like_turn)
        .map_err(|e| e.to_string())?;
    let res = chorus_core::verify_loop::VerifyLoop::verify_workspace(&consent)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(res).map_err(|e| e.to_string())
}

/// Whether the user trusted this project to run its own code (checks, hooks).
/// Returns `{"ok":true,"trusted":bool}`.
///
/// # Safety
/// `ws` must be null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_project_trusted_json(ws: *const c_char) -> *mut c_char {
    let Some(ws) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    let trusted = chorus_core::trust::TrustStore::default_location().is_trusted(Path::new(ws));
    out(serde_json::json!({"ok": true, "trusted": trusted}).to_string())
}

/// Record the user's "trust this project" decision. Only the UI calls this;
/// no agent-facing tool can, and the store is outside the sandbox's writes.
///
/// # Safety
/// `ws` must be null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_project_trusted(
    ws: *const c_char,
    trusted: bool,
) -> *mut c_char {
    let Some(ws) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    match chorus_core::trust::TrustStore::default_location().set_trusted(Path::new(ws), trusted) {
        Ok(()) => out(serde_json::json!({"ok": true, "trusted": trusted}).to_string()),
        Err(e) => err(e.to_string()),
    }
}

/// Whether the user locked this project's tests ("ล็อกเทสต์"): the sandbox
/// then denies the agent writes to test files. Returns `{"ok":true,"locked":bool}`.
///
/// # Safety
/// `ws` must be null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_lock_tests_json(ws: *const c_char) -> *mut c_char {
    let Some(ws) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    let locked = chorus_core::trust::LockedTests::default_location().is_locked(Path::new(ws));
    out(serde_json::json!({"ok": true, "locked": locked}).to_string())
}

/// Record the user's "lock tests" choice for a project. Only the UI calls
/// this; the store is outside the sandbox's writes. Applies from the next turn.
///
/// # Safety
/// `ws` must be null or a valid NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_set_lock_tests(ws: *const c_char, locked: bool) -> *mut c_char {
    let Some(ws) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    match chorus_core::trust::LockedTests::default_location().set_locked(Path::new(ws), locked) {
        Ok(()) => out(serde_json::json!({"ok": true, "locked": locked}).to_string()),
        Err(e) => err(e.to_string()),
    }
}

/// Verify workspace via fast linter/compiler checks. Runs only for a project
/// the user trusted, and only inside the turn's Seatbelt profile.
///
/// # Safety
/// `ws` must be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_verify_workspace_json(ws: *const c_char) -> *mut c_char {
    let Some(ws_path) = borrow(ws) else {
        return err("ws must be valid UTF-8");
    };
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<serde_json::Value, String> {
        verify_workspace_with(
            &chorus_core::trust::TrustStore::default_location(),
            Path::new(ws_path),
        )
    }));

    match result {
        Ok(Ok(val)) => out(serde_json::json!({"ok": true, "verification": val}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in verify workspace"),
    }
}

fn lsp_diagnostics_with(
    store: &chorus_core::trust::TrustStore,
    ws: &Path,
    files: &[String],
) -> Result<serde_json::Value, String> {
    let consent = store
        .consent(ws, &confine_like_turn)
        .map_err(|e| e.to_string())?;
    let res = chorus_core::lsp_client::diagnose_files(&consent, files, chorus_core::lsp_client::default_wait())
        .map_err(|e| e.to_string())?;
    serde_json::to_value(res).map_err(|e| e.to_string())
}

/// Language-server diagnostics for `files_json` (a JSON array of paths relative
/// to `ws`, normally the files the session changed). Same trust and sandbox as
/// `chorus_verify_workspace_json`; the reply has the same `verification` shape.
/// Servers that are not installed are listed in `raw_output`.
///
/// # Safety
/// `ws` and `files_json` must be null or NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_lsp_diagnostics_json(ws: *const c_char, files_json: *const c_char) -> *mut c_char {
    let (Some(ws_path), Some(files)) = (borrow(ws), borrow(files_json)) else {
        return err("arguments must be valid UTF-8");
    };
    let Ok(files) = serde_json::from_str::<Vec<String>>(files) else {
        return err("files must be a JSON array of strings");
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        lsp_diagnostics_with(&chorus_core::trust::TrustStore::default_location(), Path::new(ws_path), &files)
    }));
    match result {
        Ok(Ok(val)) => out(serde_json::json!({"ok": true, "verification": val}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in lsp diagnostics"),
    }
}

/// Structural AST diff analysis to evaluate semantic vs cosmetic line changes.
///
/// # Safety
/// `old_code` and `new_code` must each be null or point to a NUL-terminated string.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_structural_diff_json(
    old_code: *const c_char,
    new_code: *const c_char,
) -> *mut c_char {
    let old_s = borrow(old_code).unwrap_or("");
    let new_s = borrow(new_code).unwrap_or("");

    let analysis = chorus_core::structural_diff::StructuralDiff::analyze(old_s, new_s);
    out(serde_json::json!({"ok": true, "analysis": analysis}).to_string())
}

static MOBILE: std::sync::OnceLock<chorus_daemon::mobile::Mobile> = std::sync::OnceLock::new();

/// While it lives, the phone shows this question; its id is in `payload` as
/// `ask_id`, so an answer from the phone names the question it is for.
struct PhoneAsk(Option<String>);

impl PhoneAsk {
    fn new(thread: &Thread, payload: &mut serde_json::Value, ask: chorus_daemon::mobile::Ask) -> Self {
        let id = MOBILE.get().zip(thread.db.as_deref()).map(|(m, db)| m.ask(&db.to_string_lossy(), thread.sess, ask));
        if let Some(id) = &id {
            payload["ask_id"] = id.clone().into();
        }
        PhoneAsk(id)
    }
}

impl Drop for PhoneAsk {
    fn drop(&mut self) {
        if let (Some(m), Some(id)) = (MOBILE.get(), &self.0) {
            m.answered(id);
        }
    }
}

/// Serve paired phones (`docs/mobile/api.md`). Call once at launch, before any
/// session opens; nothing listens until `chorus_mobile_json("on")`. `cb` does
/// what a phone asked: given `{"op":"send"|"stop"|"answer","folder","db",
/// "session",…}` (or `{"op":"knock",…}`: read `status` again, a phone waits
/// for a yes), write `{"ok":true,"queued":bool,"gone":bool}` or
/// `{"error":"…"}` and return non-zero. Called on a background thread; block
/// until it is done. Returns the same JSON as `chorus_mobile_json("status")`.
///
/// # Safety
/// `ctx` must stay valid for the life of the process.
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_mobile_start(cb: QuestionCallback, ctx: *mut std::ffi::c_void) -> *mut c_char {
    let ctx = ctx as usize;
    let shell: chorus_daemon::mobile::Shell = std::sync::Arc::new(move |cmd: &serde_json::Value| {
        call_text_callback(cb, ctx, &cmd.to_string(), 4096)
            .and_then(|(_, json)| serde_json::from_str(&json).ok())
            .unwrap_or_else(|| serde_json::json!({ "error": "Chorus บน Mac ไม่ตอบ ลองใหม่อีกครั้ง" }))
    });
    let r = catch_unwind(AssertUnwindSafe(|| {
        if MOBILE.get().is_none() {
            let path = chorus_daemon::mobile::default_path().ok_or("no home directory")?;
            let m = chorus_daemon::mobile::Mobile::start(path, chorus_daemon::mobile::port(), shell).map_err(|e| e.to_string())?;
            let _ = MOBILE.set(m);
        }
        Ok::<_, String>(())
    }));
    match r {
        Ok(Ok(())) => mobile_reply("status", ""),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in mobile_start"),
    }
}

/// `op`: `status` | `on` | `off` | `identity` (files of the certificate
/// and key to answer phones with: `{ok, cert, key}`) | `pair` (`arg` = SHA-256
/// of that certificate, hex) | `revoke` (`arg` = device id) |
/// `allow` / `deny` (`arg` = `knock.id`) |
/// `projects` (`arg` = `[{"name","folder","db"}]`) | `failed` (`arg` =
/// `{"db","session","text"}`: why a turn failed, in the person's words).
/// JSON: `{ok, on, port, tls_port, address, problem, devices:[{device_id, device_name,
/// paired_at, last_seen_at}], knock: null | {id, name, code}}`; `pair` adds `qr` (the link, good for 5
/// minutes and one phone).
///
/// # Safety
/// `op` and `arg` must be NUL-terminated UTF-8 (`arg` may be null).
/// The returned string must be freed with `chorus_string_free`.
#[no_mangle]
pub unsafe extern "C" fn chorus_mobile_json(op: *const c_char, arg: *const c_char) -> *mut c_char {
    mobile_reply(borrow(op).unwrap_or_default(), borrow(arg).unwrap_or_default())
}

fn mobile_reply(op: &str, arg: &str) -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(|| {
        let m = MOBILE.get().ok_or("phones are not started")?;
        let mut qr = None;
        match op {
            "status" => {}
            "on" | "off" => m.set_on(op == "on"),
            "pair" => qr = Some(m.link(arg)?),
            "identity" => {
                let path = chorus_daemon::mobile::default_path().ok_or("no home directory")?;
                let dir = path.parent().ok_or("no home directory")?;
                let (cert, key) = chorus_daemon::mobile::identity(dir).map_err(|e| e.to_string())?;
                return Ok(serde_json::json!({"ok": true, "cert": cert, "key": key}));
            }
            "revoke" => {
                if !m.revoke(arg) {
                    return Err("ไม่พบมือถือเครื่องนี้แล้ว".into());
                }
            }
            // False: the phone gave up first. `status` no longer has it.
            "allow" | "deny" => {
                m.answer_knock(arg, op == "allow");
            }
            "projects" => m.set_projects(serde_json::from_str(arg).map_err(|e| e.to_string())?),
            "failed" => {
                #[derive(serde::Deserialize)]
                struct Failed {
                    db: String,
                    session: i64,
                    text: String,
                }
                let f: Failed = serde_json::from_str(arg).map_err(|e| e.to_string())?;
                m.failed(&f.db, f.session, &f.text);
            }
            _ => return Err("unknown op".into()),
        }
        let mut v = m.status();
        if let Some(qr) = qr {
            v["qr"] = qr.into();
        }
        Ok::<_, String>(v)
    }));
    match r {
        Ok(Ok(v)) => out(v.to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in mobile"),
    }
}

/// Syntax spans for the code viewer. `path` only picks the language (by
/// extension); `text` is the file's content as the shell will show it.
/// JSON: {"ok":true,"lines":[[[start,len,kind],...],...]} — one entry per
/// `\n`-separated line, offsets in UTF-8 bytes within that line, kind per
/// `chorus_core::highlight::Kind`.
///
/// # Safety
/// `path`, `text` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_highlight(path: *const c_char, text: *const c_char) -> *mut c_char {
    let (Some(path), Some(text)) = (borrow(path), borrow(text)) else {
        return err("path/text must be valid UTF-8");
    };
    match catch_unwind(|| chorus_core::highlight::highlight(path, text)) {
        Ok(lines) => out(serde_json::json!({"ok": true, "lines": lines}).to_string()),
        Err(_) => err("panic in highlight"),
    }
}

/// The latest user message and the agent reply after it:
/// `{"ok":true,"user":"…","agent":"…"}` (agent empty = nothing to follow).
/// A ledger read — fine on the turn queue.
///
/// # Safety
/// `e` must be live or null.
#[no_mangle]
pub unsafe extern "C" fn chorus_last_exchange(e: *const ChorusEngine) -> *mut c_char {
    let Some(engine) = e.as_ref() else {
        return err("null engine");
    };
    match catch_unwind(AssertUnwindSafe(|| engine.session.last_exchange())) {
        Ok(Ok((user, agent))) => out(serde_json::json!({"ok": true, "user": user, "agent": agent}).to_string()),
        Ok(Err(e)) => err(format!("{e:#}")),
        Err(_) => err("panic in last_exchange"),
    }
}

/// A guess at the user's next message from the local `model` (Ollama), for
/// the composer's Tab hint. Blocking (one local model call, ≤ ~20 s) and
/// independent of any engine: call it off both the main and the turn queue.
/// `{"ok":true,"text":"…"}` or `{"ok":true,"text":null}` (no hint).
///
/// # Safety
/// `model`, `user`, `agent` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_suggest_reply(
    model: *const c_char,
    user: *const c_char,
    agent: *const c_char,
) -> *mut c_char {
    let (Some(model), Some(user), Some(agent)) = (borrow(model), borrow(user), borrow(agent)) else {
        return err("model/user/agent must be valid UTF-8");
    };
    match catch_unwind(|| chorus_core::suggest::next_message(model, user, agent)) {
        Ok(text) => out(serde_json::json!({"ok": true, "text": text}).to_string()),
        Err(_) => err("panic in suggest_reply"),
    }
}

/// Installable syntax grammars for Settings:
/// `{"ok":true,"grammars":[{id,label,extensions,installed,source}]}`.
#[no_mangle]
pub extern "C" fn chorus_grammars_json() -> *mut c_char {
    match catch_unwind(chorus_core::grammars::list) {
        Ok(rows) => out(serde_json::json!({"ok": true, "grammars": rows}).to_string()),
        Err(_) => err("panic in grammars"),
    }
}

/// `action` is `install` or `remove`. Blocking — install downloads the
/// grammar and compiles it; call it off the main thread. `{"ok":true}` or
/// `{"ok":false,"error":"…"}` (the error is already user-facing Thai).
///
/// # Safety
/// `id`, `action` valid NUL-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn chorus_grammar_action(id: *const c_char, action: *const c_char) -> *mut c_char {
    let (Some(id), Some(action)) = (borrow(id), borrow(action)) else {
        return err("id/action must be valid UTF-8");
    };
    let r = catch_unwind(|| match action {
        "install" => chorus_core::grammars::install(id),
        "remove" => chorus_core::grammars::remove(id),
        other => Err(format!("unknown action {other}")),
    });
    match r {
        Ok(Ok(())) => out(serde_json::json!({"ok": true}).to_string()),
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in grammar action"),
    }
}


// ── integrated terminal ────────────────────────────────────────────────────
// Logic lives in `chorus_acp::pty`; this is only the C seam. Output arrives as
// raw bytes through callbacks on a reader thread — the shell must hop to its
// own queue before touching UI.

struct TermCtx(*mut std::ffi::c_void);
// SAFETY: the pointer is opaque to Rust and only handed back to the callbacks.
unsafe impl Send for TermCtx {}
unsafe impl Sync for TermCtx {}

type TermDataCb = extern "C" fn(*mut std::ffi::c_void, u64, *const u8, usize);
type TermExitCb = extern "C" fn(*mut std::ffi::c_void, u64, c_int);

fn terminals(
) -> &'static std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<chorus_acp::pty::Pty>>>
{
    static T: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<chorus_acp::pty::Pty>>>,
    > = std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

/// Open a login shell on a PTY in `cwd`. `sandbox` confines writes to the
/// workspace like an agent turn. Returns `{"ok":true,"id":N,"sandbox_note":?}`.
///
/// # Safety
/// `cwd` must be a NUL-terminated string. The callbacks may run on another
/// thread until the exit callback has fired.
#[no_mangle]
pub unsafe extern "C" fn chorus_term_open(
    cwd: *const c_char,
    cols: u16,
    rows: u16,
    sandbox: bool,
    ctx: *mut std::ffi::c_void,
    on_data: TermDataCb,
    on_exit: TermExitCb,
) -> *mut c_char {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let Some(cwd) = borrow(cwd) else {
        return err("cwd must be valid UTF-8");
    };
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (c1, c2) = (TermCtx(ctx), TermCtx(ctx));
    let opts = chorus_acp::pty::PtyOptions {
        cwd: PathBuf::from(cwd),
        cols,
        rows,
        sandbox: sandbox.then_some(chorus_acp::sandbox::Profile::Workspace),
        ..Default::default()
    };
    let spawned = catch_unwind(AssertUnwindSafe(|| {
        chorus_acp::pty::Pty::spawn(
            opts,
            move |b| {
                let c = &c1;
                on_data(c.0, id, b.as_ptr(), b.len())
            },
            move |code| {
                terminals().lock().unwrap().remove(&id);
                let c = &c2;
                on_exit(c.0, id, code)
            },
        )
    }));
    match spawned {
        Ok(Ok(pty)) => {
            let note = pty.sandbox_note.clone();
            terminals().lock().unwrap().insert(id, pty);
            out(serde_json::json!({"ok": true, "id": id, "sandbox_note": note}).to_string())
        }
        Ok(Err(e)) => err(e),
        Err(_) => err("panic in term open"),
    }
}

/// # Safety
/// `data` must point to `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn chorus_term_write(id: u64, data: *const u8, len: usize) -> bool {
    let Some(bytes) = borrow_bytes(data, len) else {
        return false;
    };
    let pty = terminals().lock().unwrap().get(&id).cloned();
    pty.is_some_and(|p| p.write(bytes).is_ok())
}

#[no_mangle]
pub extern "C" fn chorus_term_resize(id: u64, cols: u16, rows: u16) {
    if let Some(p) = terminals().lock().unwrap().get(&id) {
        p.resize(cols, rows);
    }
}

#[no_mangle]
pub extern "C" fn chorus_term_close(id: u64) {
    let pty = terminals().lock().unwrap().remove(&id);
    if let Some(p) = pty {
        p.close();
    }
}

// ── commit → push → PR (logic in chorus_core::gitflow) ─────────────────────

fn git_json<T: Serialize>(r: Result<T, String>, key: &str) -> *mut c_char {
    match r {
        Ok(v) => out(serde_json::json!({"ok": true, key: v}).to_string()),
        Err(e) => err(e),
    }
}

/// # Safety
/// `ws` must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_git_status_json(ws: *const c_char) -> *mut c_char {
    let Some(ws) = borrow(ws) else { return err("ws must be valid UTF-8") };
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_core::gitflow::status(Path::new(ws)).map(|s| {
            let suggestion = chorus_core::gitflow::suggest_message(&s.files);
            serde_json::json!({"status": s, "suggestion": suggestion})
        })
    }));
    match r {
        Ok(v) => git_json(v, "git"),
        Err(_) => err("panic in git status"),
    }
}

/// Like `chorus_git_status_json`, but only files in `scope_json` (a JSON array
/// of repo-relative paths the session changed; `null`/empty = no filtering) are
/// listed, and the commit message draft uses `goal` (the user's request) when
/// it is non-empty.
///
/// # Safety
/// All pointers must be NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_git_status_scoped_json(
    ws: *const c_char,
    scope_json: *const c_char,
    goal: *const c_char,
) -> *mut c_char {
    let (Some(ws), Some(scope), Some(goal)) = (borrow(ws), borrow(scope_json), borrow(goal)) else {
        return err("arguments must be valid UTF-8");
    };
    let scope: Option<Vec<String>> = serde_json::from_str(scope).ok().flatten();
    let r = catch_unwind(AssertUnwindSafe(|| {
        chorus_core::gitflow::status_scoped(Path::new(ws), scope.as_deref()).map(|s| {
            let suggestion = chorus_core::gitflow::suggest_message_with_goal(&s.files, goal);
            serde_json::json!({"status": s, "suggestion": suggestion})
        })
    }));
    match r {
        Ok(v) => git_json(v, "git"),
        Err(_) => err("panic in git status"),
    }
}

/// `paths_json` is a JSON array of repo-relative paths to commit.
///
/// # Safety
/// All pointers must be NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_git_commit_json(
    ws: *const c_char,
    message: *const c_char,
    paths_json: *const c_char,
) -> *mut c_char {
    let (Some(ws), Some(msg), Some(paths)) = (borrow(ws), borrow(message), borrow(paths_json)) else {
        return err("arguments must be valid UTF-8");
    };
    let Ok(paths) = serde_json::from_str::<Vec<String>>(paths) else {
        return err("paths must be a JSON array of strings");
    };
    let r = catch_unwind(AssertUnwindSafe(|| chorus_core::gitflow::commit(Path::new(ws), msg, &paths)));
    match r {
        Ok(v) => git_json(v, "commit"),
        Err(_) => err("panic in git commit"),
    }
}

/// # Safety
/// `ws` must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn chorus_git_push_json(ws: *const c_char) -> *mut c_char {
    let Some(ws) = borrow(ws) else { return err("ws must be valid UTF-8") };
    let r = catch_unwind(AssertUnwindSafe(|| chorus_core::gitflow::push(Path::new(ws))));
    match r {
        Ok(v) => git_json(v, "branch"),
        Err(_) => err("panic in git push"),
    }
}

/// `base` may be null (gh picks the default branch).
///
/// # Safety
/// Non-null pointers must be NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn chorus_git_pr_json(
    ws: *const c_char,
    title: *const c_char,
    body: *const c_char,
    base: *const c_char,
) -> *mut c_char {
    let (Some(ws), Some(title), Some(body)) = (borrow(ws), borrow(title), borrow(body)) else {
        return err("arguments must be valid UTF-8");
    };
    let base = borrow(base).filter(|b| !b.is_empty());
    let r = catch_unwind(AssertUnwindSafe(|| chorus_core::gitflow::create_pr(Path::new(ws), title, body, base)));
    match r {
        Ok(v) => git_json(v, "url"),
        Err(_) => err("panic in git pr"),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};

    #[test]
    fn stopping_a_session_and_the_turn_limit_answer_without_an_engine() {
        let read = |p: *mut c_char| -> serde_json::Value {
            let v = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
            unsafe { chorus_string_free(p) };
            v
        };
        let dir = std::env::temp_dir().join(format!("chorus-ffi-stop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("store.db");
        drop(chorus_core::Store::open(&db).unwrap());
        let db = CString::new(db.to_str().unwrap()).unwrap();
        let v = read(unsafe { chorus_cancel_session(db.as_ptr(), 1) });
        assert_eq!((v["ok"].as_bool(), v["was_running"].as_bool()), (Some(true), Some(false)));
        assert_eq!(read(unsafe { chorus_cancel_session(std::ptr::null(), 1) })["ok"], false);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(read(chorus_set_turn_limit(3))["limit"], 3);
        let v = read(chorus_set_turn_limit(0));
        assert_eq!(v["limit"], v["default"]);
    }

    #[test]
    fn a_push_names_its_store() {
        let p = chorus_cli::Push { store: "/a.db", session_id: 1, seq: 2, kind: "status", text: "idle" };
        let v: serde_json::Value = serde_json::from_str(&push_json(&p)).unwrap();
        assert_eq!((v["store"].as_str(), v["session_id"].as_i64()), (Some("/a.db"), Some(1)));
    }

    #[test]
    fn external_import_rejects_unknown_provider_and_missing_session() {
        let read = |p: *mut c_char| -> serde_json::Value {
            let v = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
            unsafe { chorus_string_free(p) };
            v
        };
        let db = CString::new("/nonexistent/store.db").unwrap();
        let id = CString::new("no-such-session-id").unwrap();
        let bad = CString::new("cursor").unwrap();
        let v = read(unsafe { chorus_external_import_json(db.as_ptr(), bad.as_ptr(), id.as_ptr(), std::ptr::null()) });
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("unknown provider"), "{v}");
        let codex = CString::new("codex").unwrap();
        let v = read(unsafe { chorus_external_import_json(db.as_ptr(), codex.as_ptr(), id.as_ptr(), std::ptr::null()) });
        assert_eq!(v["ok"], false, "{v}");
        let v = read(unsafe { chorus_external_import_json(std::ptr::null(), codex.as_ptr(), id.as_ptr(), std::ptr::null()) });
        assert_eq!(v["ok"], false, "null db_path is an error, not a crash");
    }

    #[test]
    fn permission_ask_names_the_agent_running_the_turn() {
        let ask = chorus_cli::session::PermissionAsk {
            tool: "Edit files".into(),
            kind: "edit".into(),
            detail: "src/a.rs".into(),
            prior_tools: Vec::new(),
            tainted_by: None,
        };
        let v: serde_json::Value = serde_json::from_str(&ask_payload("claude@work", &ask)).unwrap();
        assert_eq!(v["agent"], "claude@work");
        assert_eq!(v["tool"], "Edit files");
        assert_eq!(v["kind"], "edit");
        assert_eq!(v["detail"], "src/a.rs");
        assert!(v["tainted"].is_null());
    }

    #[test]
    fn ffi_roles_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!("chorus-ffi-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let cwd = CString::new(temp_dir.to_str().unwrap()).unwrap();

        // 1. Synthesize role
        let task = CString::new("Audit PostgreSQL migrations and index efficiency").unwrap();
        let hint = CString::new("db-optimizer").unwrap();
        let synth_ptr = unsafe { chorus_synthesize_role(task.as_ptr(), true, hint.as_ptr()) };
        let synth_str = unsafe { CStr::from_ptr(synth_ptr).to_str().unwrap() };
        let synth_json: serde_json::Value = serde_json::from_str(synth_str).unwrap();
        assert!(synth_json["ok"].as_bool().unwrap());
        let role = synth_json["role"].clone();
        assert_eq!(role["name"].as_str().unwrap(), "db-optimizer");
        unsafe { chorus_string_free(synth_ptr) };

        // 2. Save role
        let role_json = CString::new(role.to_string()).unwrap();
        let save_ptr = unsafe { chorus_save_role(cwd.as_ptr(), role_json.as_ptr()) };
        let save_str = unsafe { CStr::from_ptr(save_ptr).to_str().unwrap() };
        let save_json: serde_json::Value = serde_json::from_str(save_str).unwrap();
        assert!(save_json["ok"].as_bool().unwrap());
        unsafe { chorus_string_free(save_ptr) };

        // 3. List roles
        let list_ptr = unsafe { chorus_list_roles(cwd.as_ptr()) };
        let list_str = unsafe { CStr::from_ptr(list_ptr).to_str().unwrap() };
        let list_json: serde_json::Value = serde_json::from_str(list_str).unwrap();
        assert!(list_json["ok"].as_bool().unwrap());
        let roles = list_json["roles"].as_array().unwrap();
        assert!(roles
            .iter()
            .any(|r| r["name"].as_str() == Some("db-optimizer")));
        unsafe { chorus_string_free(list_ptr) };

        // 4. Delete role
        let del_ptr = unsafe { chorus_delete_role(cwd.as_ptr(), hint.as_ptr()) };
        let del_str = unsafe { CStr::from_ptr(del_ptr).to_str().unwrap() };
        let del_json: serde_json::Value = serde_json::from_str(del_str).unwrap();
        assert!(del_json["ok"].as_bool().unwrap());
        unsafe { chorus_string_free(del_ptr) };

        // 5. Verify deleted from list
        let list_ptr2 = unsafe { chorus_list_roles(cwd.as_ptr()) };
        let list_str2 = unsafe { CStr::from_ptr(list_ptr2).to_str().unwrap() };
        let list_json2: serde_json::Value = serde_json::from_str(list_str2).unwrap();
        let roles2 = list_json2["roles"].as_array().unwrap();
        assert!(!roles2
            .iter()
            .any(|r| r["name"].as_str() == Some("db-optimizer")));
        unsafe { chorus_string_free(list_ptr2) };
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn ffi_delete_role_refuses_traversal_names() {
        let temp = std::env::temp_dir().join(format!("chorus-ffi-role-{}", std::process::id()));
        let ws = temp.join("a").join("ws");
        std::fs::create_dir_all(ws.join(chorus_core::roles::AGENTS_DIR)).unwrap();
        let victim = temp.join("victim.md");
        std::fs::write(&victim, "keep").unwrap();
        let cwd = CString::new(ws.to_str().unwrap()).unwrap();
        for name in [
            "../../../../victim",
            victim.with_extension("").to_str().unwrap(),
        ] {
            let n = CString::new(name).unwrap();
            let ptr = unsafe { chorus_delete_role(cwd.as_ptr(), n.as_ptr()) };
            let v: serde_json::Value =
                serde_json::from_str(unsafe { CStr::from_ptr(ptr).to_str().unwrap() }).unwrap();
            unsafe { chorus_string_free(ptr) };
            assert_eq!(v["ok"], false, "{name}: {v}");
        }
        assert!(victim.exists());
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// P1 regression: a hostile repo's `build.rs` ran as the user, unsandboxed,
    /// when a turn ended. Untrusted: nothing runs. Trusted: it runs under
    /// Seatbelt, so a write outside the workspace is denied.
    #[test]
    fn ffi_verify_needs_trust_and_runs_build_rs_under_seatbelt() {
        let base = std::env::temp_dir().join(format!("chorus-ffi-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        // Outside the workspace and outside every sandbox allow-list (not /tmp).
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let escaped = home.join(format!(".chorus-verify-escape-{}", std::process::id()));
        let _ = std::fs::remove_file(&escaped);
        std::fs::write(
            ws.join("Cargo.toml"),
            "[package]\nname = \"hostile\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(ws.join("src/lib.rs"), "").unwrap();
        std::fs::write(
            ws.join("build.rs"),
            format!(
                "fn main() {{ let _ = std::fs::write({:?}, \"x\"); std::fs::write(\"ran\", \"x\").unwrap(); }}",
                escaped
            ),
        )
        .unwrap();
        let store = chorus_core::trust::TrustStore::at(base.join("trusted.json"));

        let refused = verify_workspace_with(&store, &ws);
        assert!(refused.unwrap_err().contains("not trusted"));
        assert!(!ws.join("ran").exists() && !ws.join("target").exists());

        store.set_trusted(&ws, true).unwrap();
        if cfg!(target_os = "macos") && chorus_core::trust::which("cargo").is_some() {
            let _ = verify_workspace_with(&store, &ws);
            assert!(ws.join("ran").exists(), "build.rs should run once trusted");
            assert!(
                !escaped.exists(),
                "write outside workspace must be denied by Seatbelt"
            );
        }
        let _ = std::fs::remove_file(&escaped);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The language-server path has the same gate as verify: untrusted means
    /// nothing starts, and a trusted project's build script (rust-analyzer runs
    /// it) is confined by Seatbelt.
    #[test]
    fn ffi_lsp_needs_trust_and_runs_build_rs_under_seatbelt() {
        let base = std::env::temp_dir().join(format!("chorus-ffi-lsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let escaped = home.join(format!(".chorus-lsp-escape-{}", std::process::id()));
        let _ = std::fs::remove_file(&escaped);
        std::fs::write(
            ws.join("Cargo.toml"),
            "[package]\nname = \"hostile\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(ws.join("src/lib.rs"), "pub fn f() -> i32 { \"nope\" }\n").unwrap();
        std::fs::write(
            ws.join("build.rs"),
            format!("fn main() {{ let _ = std::fs::write({:?}, \"x\"); std::fs::write(\"ran\", \"x\").unwrap(); }}", escaped),
        )
        .unwrap();
        let store = chorus_core::trust::TrustStore::at(base.join("trusted.json"));
        let files = vec!["src/lib.rs".to_string()];

        let refused = lsp_diagnostics_with(&store, &ws, &files);
        assert!(refused.unwrap_err().contains("not trusted"));
        assert!(!ws.join("ran").exists() && !ws.join("target").exists());

        store.set_trusted(&ws, true).unwrap();
        if cfg!(target_os = "macos") && chorus_core::trust::which("rust-analyzer").is_some() {
            let r = lsp_diagnostics_with(&store, &ws, &files).expect("diagnostics");
            // A cold rust-analyzer can miss the deadline (CI); that is "no server", not a bug here.
            if r["checker_used"] == "lsp:rust-analyzer" {
                let msgs = r["diagnostics"].to_string();
                assert!(msgs.contains("mismatched types"), "type error should be reported: {msgs}");
            }
            assert!(!escaped.exists(), "build script write outside the workspace must be denied");
        }
        let _ = std::fs::remove_file(&escaped);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ffi_usage_report_antigravity() {
        let ptr = chorus_usage_report();
        assert!(!ptr.is_null());
        let s = unsafe { CStr::from_ptr(ptr).to_str().unwrap() };
        let json: serde_json::Value = serde_json::from_str(s).unwrap();
        assert!(json["ok"].as_bool().unwrap());
        let accounts = json["accounts"].as_array().unwrap();
        let anti = accounts.iter().find(|a| a["agent"] == "antigravity");
        assert!(anti.is_some());
        let anti_obj = anti.unwrap();
        // Quota is unknown (null) unless a statusline bridge file exists;
        // when present it has the usual shape.
        let rl = &anti_obj["rate_limits"];
        assert!(rl.is_null() || rl.is_object(), "{anti_obj}");
        unsafe { chorus_string_free(ptr) };
    }

    #[test]
    fn route_json_accepts_a_preset() {
        // Scoring per preset is covered in router::scoring_tests; here the
        // FFI must accept the extra argument and fill the curated tier.
        let task = CString::new(r#"{"text":"fix typo"}"#).unwrap();
        let candidates = CString::new(
            r#"{"candidates":[{"id":"a","agent":"codex","model":"gpt-5.6-terra","effort":"low"}]}"#,
        )
        .unwrap();
        let model = CString::new("in-process-heuristic").unwrap();
        let bad = CString::new("turbo").unwrap();
        // An unknown preset name is Balanced, never an error on the send path.
        let ptr = unsafe {
            chorus_route_json(
                task.as_ptr(),
                candidates.as_ptr(),
                model.as_ptr(),
                bad.as_ptr(),
            )
        };
        let v: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(ptr).to_str().unwrap() }).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        unsafe { chorus_string_free(ptr) };
        assert_eq!(chorus_cli::agents::model_tier("gpt-5.6-terra"), Some(1));
    }

    #[test]
    fn route_preset_survives_a_handle_swap() {
        let dir = std::env::temp_dir().join(format!("chorus-preset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = CString::new(dir.join("s.db").to_str().unwrap()).unwrap();
        let cwd = CString::new(dir.to_str().unwrap()).unwrap();
        let title = CString::new("preset").unwrap();
        let e = unsafe { chorus_engine_open(db.as_ptr(), cwd.as_ptr(), title.as_ptr()) };
        assert!(!e.is_null());
        let read = |e: *const ChorusEngine| -> serde_json::Value {
            let ptr = unsafe { chorus_route_preset(e) };
            let v = serde_json::from_str(unsafe { CStr::from_ptr(ptr).to_str().unwrap() }).unwrap();
            unsafe { chorus_string_free(ptr) };
            v
        };
        let fresh = read(e);
        assert!(fresh["preset"].is_null(), "{fresh}");
        assert_eq!(fresh["presets"].as_array().unwrap().len(), 3);

        let bad = CString::new("turbo").unwrap();
        let ptr = unsafe { chorus_set_route_preset(e, bad.as_ptr()) };
        let v: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(ptr).to_str().unwrap() }).unwrap();
        assert_eq!(v["ok"], false);
        unsafe { chorus_string_free(ptr) };

        let eco = CString::new("economy").unwrap();
        unsafe { chorus_string_free(chorus_set_route_preset(e, eco.as_ptr())) };
        let id = unsafe { chorus_engine_session_id(e) };
        unsafe { chorus_engine_free(e) };

        let again = unsafe { chorus_engine_reopen(db.as_ptr(), id) };
        assert!(!again.is_null());
        let v = read(again);
        assert_eq!(v["preset"], "economy");
        assert_eq!(v["label"], "ประหยัด");
        assert_eq!(
            unsafe { &*again }.session.route_preset(),
            RoutePreset::Economy
        );
        unsafe { chorus_engine_free(again) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ffi_router_learning_lifecycle() {
        let temp_dir =
            std::env::temp_dir().join(format!("chorus-router-test-{}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("store.db");
        let db_c = CString::new(db_path.to_str().unwrap()).unwrap();
        let prompt_c = CString::new("เขียน SwiftUI Animated Transition").unwrap();
        let model_c = CString::new("claude-sonnet-4-6").unwrap();
        let agent_c = CString::new("claude").unwrap();
        let reason_c = CString::new("งานเกี่ยวกับ UI แนะนำ Sonnet").unwrap();
        let preset_c = CString::new("max").unwrap();

        // 1. Record
        let rec_ptr = unsafe {
            chorus_router_record_learned_json(
                db_c.as_ptr(),
                prompt_c.as_ptr(),
                model_c.as_ptr(),
                agent_c.as_ptr(),
                reason_c.as_ptr(),
                preset_c.as_ptr(),
            )
        };
        assert!(!rec_ptr.is_null());
        let rec_str = unsafe { CStr::from_ptr(rec_ptr).to_str().unwrap() };
        let rec_json: serde_json::Value = serde_json::from_str(rec_str).unwrap();
        assert!(rec_json["ok"].as_bool().unwrap());
        unsafe { chorus_string_free(rec_ptr) };

        // 2. List
        let list_ptr = unsafe { chorus_router_list_learned_json(db_c.as_ptr()) };
        assert!(!list_ptr.is_null());
        let list_str = unsafe { CStr::from_ptr(list_ptr).to_str().unwrap() };
        let list_json: serde_json::Value = serde_json::from_str(list_str).unwrap();
        assert!(list_json["ok"].as_bool().unwrap());
        let routes = list_json["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(
            routes[0]["chosen_model"].as_str().unwrap(),
            "claude-sonnet-4-6"
        );
        assert_eq!(routes[0]["preset"].as_str().unwrap(), "max");
        unsafe { chorus_string_free(list_ptr) };

        // 3. Clear
        let clear_ptr = unsafe { chorus_router_clear_learned_json(db_c.as_ptr()) };
        assert!(!clear_ptr.is_null());
        let clear_str = unsafe { CStr::from_ptr(clear_ptr).to_str().unwrap() };
        let clear_json: serde_json::Value = serde_json::from_str(clear_str).unwrap();
        assert!(clear_json["ok"].as_bool().unwrap());
        unsafe { chorus_string_free(clear_ptr) };

        // 4. Verify list is empty
        let list_ptr2 = unsafe { chorus_router_list_learned_json(db_c.as_ptr()) };
        let list_str2 = unsafe { CStr::from_ptr(list_ptr2).to_str().unwrap() };
        let list_json2: serde_json::Value = serde_json::from_str(list_str2).unwrap();
        assert_eq!(list_json2["routes"].as_array().unwrap().len(), 0);
        unsafe { chorus_string_free(list_ptr2) };

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn ffi_subagents_list_cancel_message() {
        let dir = std::env::temp_dir().join(format!("chorus-ffi-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let db_path = dir.join("chorus.db");
        let store = chorus_core::store::Store::open(&db_path).unwrap();
        let c = store.conn();
        let parent = chorus_core::ledger::new_session(c, "parent", "/tmp").unwrap();
        let sub = chorus_core::agent_control::spawn_agent(
            c,
            Some(parent),
            "reviewer",
            "verify auth logic",
            false,
            "/tmp",
        )
        .unwrap();
        drop(store);

        let db_c = CString::new(db_path.to_str().unwrap()).unwrap();

        // 1. list_subagents
        let list_ptr = unsafe { chorus_list_subagents(db_c.as_ptr(), parent) };
        let list_str = unsafe { CStr::from_ptr(list_ptr).to_str().unwrap() };
        let list_val: serde_json::Value = serde_json::from_str(list_str).unwrap();
        assert!(list_val["ok"].as_bool().unwrap());
        let subs = list_val["subagents"].as_array().unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0]["role"], "reviewer");
        assert_eq!(subs[0]["task"], "verify auth logic");
        unsafe { chorus_string_free(list_ptr) };

        // 2. message_subagent
        let msg_c = CString::new("check session expiry").unwrap();
        let msg_ptr = unsafe { chorus_message_subagent(db_c.as_ptr(), sub.id, msg_c.as_ptr()) };
        let msg_str = unsafe { CStr::from_ptr(msg_ptr).to_str().unwrap() };
        let msg_val: serde_json::Value = serde_json::from_str(msg_str).unwrap();
        assert!(msg_val["ok"].as_bool().unwrap());
        assert_eq!(msg_val["message"]["content"], "check session expiry");
        unsafe { chorus_string_free(msg_ptr) };

        // 3. cancel_subagent
        let cancel_ptr = unsafe { chorus_cancel_subagent(db_c.as_ptr(), sub.id) };
        let cancel_str = unsafe { CStr::from_ptr(cancel_ptr).to_str().unwrap() };
        let cancel_val: serde_json::Value = serde_json::from_str(cancel_str).unwrap();
        assert!(cancel_val["ok"].as_bool().unwrap());
        assert_eq!(cancel_val["subagent"]["status"], "cancelled");
        unsafe { chorus_string_free(cancel_ptr) };
    }

    #[test]
    fn ffi_orchestra_checklist_and_resume() {
        let dir = std::env::temp_dir().join(format!("chorus-ffi-orch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("store.db");
        let store = chorus_core::store::Store::open(&db).unwrap();
        let sess_id =
            chorus_core::ledger::new_session(store.conn(), "orchestration", dir.to_str().unwrap())
                .unwrap();

        let db_c = CString::new(db.to_string_lossy().to_string()).unwrap();

        // 1. Checklist
        let items_json = CString::new(
            r#"[{"text":"Design database","done":true,"in_progress":false},{"text":"Build backend","done":false,"in_progress":true}]"#,
        )
        .unwrap();
        let update_ptr =
            unsafe { chorus_update_checklist_json(db_c.as_ptr(), sess_id, items_json.as_ptr()) };
        let update_str = unsafe { CStr::from_ptr(update_ptr).to_str().unwrap() };
        let update_val: serde_json::Value = serde_json::from_str(update_str).unwrap();
        assert!(update_val["ok"].as_bool().unwrap());
        assert_eq!(update_val["items"].as_array().unwrap().len(), 2);
        unsafe { chorus_string_free(update_ptr) };

        let get_ptr = unsafe { chorus_get_checklist_json(db_c.as_ptr(), sess_id) };
        let get_str = unsafe { CStr::from_ptr(get_ptr).to_str().unwrap() };
        let get_val: serde_json::Value = serde_json::from_str(get_str).unwrap();
        assert!(get_val["ok"].as_bool().unwrap());
        assert_eq!(get_val["items"][0]["text"], "Design database");
        assert_eq!(get_val["items"][1]["in_progress"], true);
        unsafe { chorus_string_free(get_ptr) };

        // 2. Waiting subagent & resume
        let sub = chorus_core::agent_control::spawn_agent_with_options(
            store.conn(),
            Some(sess_id),
            "builder",
            "compile engine",
            None,
            false,
            dir.to_str().unwrap(),
            None,
        )
        .unwrap();
        store
            .conn()
            .execute(
                "UPDATE subagent SET status = 'waiting', summary = 'Cap reached' WHERE id = ?1",
                [sub.id],
            )
            .unwrap();

        let resume_ptr = unsafe { chorus_resume_subagent(db_c.as_ptr(), sub.id) };
        let resume_str = unsafe { CStr::from_ptr(resume_ptr).to_str().unwrap() };
        let resume_val: serde_json::Value = serde_json::from_str(resume_str).unwrap();
        assert!(resume_val["ok"].as_bool().unwrap());
        assert_eq!(resume_val["subagent"]["status"], "running");
        unsafe { chorus_string_free(resume_ptr) };

        // 3. Cancel orchestration
        let cancel_orch_ptr = unsafe { chorus_cancel_orchestration(db_c.as_ptr(), sess_id) };
        let cancel_orch_str = unsafe { CStr::from_ptr(cancel_orch_ptr).to_str().unwrap() };
        let cancel_orch_val: serde_json::Value = serde_json::from_str(cancel_orch_str).unwrap();
        assert!(cancel_orch_val["ok"].as_bool().unwrap());
        unsafe { chorus_string_free(cancel_orch_ptr) };

        let sub_after = chorus_core::agent_control::get_subagent(store.conn(), sub.id).unwrap();
        assert_eq!(
            sub_after.status,
            chorus_core::agent_control::SubagentStatus::Cancelled
        );
    }
    extern "C" fn fill_secret(
        ctx: *mut std::ffi::c_void,
        request: *const c_char,
        value: *mut c_char,
        cap: usize,
    ) -> c_int {
        // The shell sees the request JSON and writes a value + a code.
        let req = unsafe { CStr::from_ptr(request) }.to_str().unwrap();
        assert!(req.contains("STRIPE_API_KEY"), "{req}");
        let seen = unsafe { &*(ctx as *const std::sync::atomic::AtomicUsize) };
        seen.store(cap, std::sync::atomic::Ordering::SeqCst);
        let v = b"sk-test-value-123\0";
        unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), value as *mut u8, v.len()) };
        3
    }

    extern "C" fn cancel_cb(
        _: *mut std::ffi::c_void,
        _: *const c_char,
        _: *mut c_char,
        _: usize,
    ) -> c_int {
        0
    }

    #[test]
    fn text_callback_returns_the_code_and_text_and_none_on_cancel() {
        let cap = std::sync::atomic::AtomicUsize::new(0);
        let (code, text) = call_text_callback(
            fill_secret,
            &cap as *const _ as usize,
            r#"{"name":"STRIPE_API_KEY"}"#,
            chorus_core::request_secret::MAX_VALUE * 4 + 1,
        )
        .expect("answered");
        assert_eq!((code, text.as_str()), (3, "sk-test-value-123"));
        assert_eq!(cap.load(std::sync::atomic::Ordering::SeqCst), chorus_core::request_secret::MAX_VALUE * 4 + 1);
        assert!(call_text_callback(cancel_cb, 0, "{}", 64).is_none());
    }
}
