//! The Session Engine spine: one app-owned session, one ledger, agents
//! called into it one turn at a time.
//!
//! This is the smallest real version of the orchestrator from the design
//! doc — enough to prove the invariant that matters: **the session is the
//! app's, not the provider's.** Every turn, whoever answers, lands in the
//! same ledger with an `actor`. Kill the agent mid-turn and the ledger is
//! still whole.

use anyhow::{Context, Result};
use chorus_acp::codex::{AgentEvent, CodexAgent, CodexConfig, TurnOutcome};
pub use chorus_acp::codex::{Permission, PermissionAsk};
use chorus_acp::sandbox;
use chorus_core::attachments::{self, Attachment};
use chorus_core::checkpoint::Checkpoint;
use chorus_core::checkpoint_dag::CheckpointDag;
use chorus_core::compaction;
use chorus_core::computer;
use chorus_core::context::{AssembleInput, Assembler, Budget, Tier, TurnItem};
use chorus_core::handoff::{Brief, BriefInput, HandoffMeta, HandoffReason};
use chorus_core::integration_catalog;
use chorus_core::mcp::McpServer;
use chorus_core::mcp_config;
use chorus_core::projector::{self, AgentFile, Drift, Projection};
use chorus_core::render::ContextItem;
use chorus_core::secrets;
use chorus_core::skills;
use chorus_core::tokens::{CachedCounter, HeuristicCounter, TokenCounter};
use chorus_core::{actor, ledger, memory, usage, Event, EventKind, NewEvent, Store};
use std::path::{Path, PathBuf};

pub mod judge;
mod memory_team;
pub use judge::{CompareOptions, CrossReview, Lane};

/// Wraps a command in the sandbox a scored compare's checks run under.
pub type LaneConfine = fn(&[String], &Path) -> std::result::Result<Vec<String>, String>;

/// How to answer the agent's permission requests for a whole run. The
/// three levels mirror the design's per-agent permission (§7): deny
/// everything the sandbox escalates, auto-allow only reads, or allow all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Deny everything the sandbox escalates (the safe default).
    DenyAll,
    /// Auto-allow read-only tool calls; deny writes, commands, network.
    ReadOnly,
    /// Allow everything — only for throwaway directories.
    AllowAll,
}

impl Policy {
    /// Map a level int (0 deny · 1 read-only · 2 allow) from the FFI/UI.
    pub fn from_level(level: i32) -> Self {
        match level {
            1 => Policy::ReadOnly,
            n if n >= 2 => Policy::AllowAll,
            _ => Policy::DenyAll,
        }
    }

    /// Does this policy promise the user that nothing gets written?
    pub fn restrictive(self) -> bool {
        matches!(self, Policy::DenyAll | Policy::ReadOnly)
    }

    /// The ACP session mode this policy needs the agent to be in.
    ///
    /// Answering `session/request_permission` is not enforcement: an agent
    /// that never asks is never stopped, and Codex does not ask before running
    /// shell commands. The restriction has to live in the agent's own sandbox,
    /// and the mode is how ACP asks for it. `read-only` is Codex's
    /// "ask for approval" preset — it routes actions back to us, which is what
    /// both `DenyAll` and `ReadOnly` need; `agent` is "approve for me".
    /// `agent-full-access` is deliberately never requested: it grants reach to
    /// any file on the machine, which nothing in this CLI promises.
    pub fn mode_id(self) -> &'static str {
        match self {
            Policy::DenyAll | Policy::ReadOnly => "read-only",
            Policy::AllowAll => "agent",
        }
    }

    /// The OS-level wall that keeps this policy's promise.
    fn sandbox_profile(self) -> sandbox::Profile {
        match self {
            Policy::DenyAll | Policy::ReadOnly => sandbox::Profile::ReadOnly,
            Policy::AllowAll => sandbox::Profile::Workspace,
        }
    }

    fn decide(self, ask: &PermissionAsk) -> Permission {
        let allow = match self {
            Policy::DenyAll => false,
            Policy::AllowAll => true,
            Policy::ReadOnly => {
                let k = ask.kind.to_lowercase();
                matches!(k.as_str(), "read" | "fetch" | "search")
            }
        };
        if allow {
            Permission::Allow
        } else {
            Permission::Deny
        }
    }
}

/// What one turn wrote to the ledger.
pub struct TurnReport {
    pub user_seq: i64,
    pub agent_seqs: Vec<i64>,
    pub message: String,
    pub context_used: Option<i64>,
    pub context_window: Option<i64>,
    pub stop_reason: String,
}

/// One link in a relay chain.
#[derive(Debug, Clone)]
pub struct AgentSpec {
    pub name: String,
    pub provider: String,
    /// ACP command; empty = use the session's default bridge.
    pub bridge: Vec<String>,
}

impl AgentSpec {
    pub fn new(name: impl Into<String>, provider: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            provider: provider.into(),
            bridge: Vec::new(),
        }
    }
}

/// `(approved project-scope facts, pending proposals as (id, scope, text))`.
pub type MemoryState = (Vec<String>, Vec<(i64, i64, String)>);

/// One branch of a compare run: the forked session id and what the agent
/// produced there (`Ok((message, stop_reason))` or the error string).
pub struct CompareBranch {
    pub agent: String,
    pub session_id: i64,
    pub result: std::result::Result<(String, String), anyhow::Error>,
    /// What this agent changed in the workspace during its run (unified diff
    /// against the tree as the run began; empty when it changed nothing).
    pub diff: String,
    pub elapsed_ms: u64,
    /// Context the agent held after its run. Bridges report context pressure,
    /// not an in/out split (see `persist_outcome`), so this is the token figure.
    pub context_used: Option<i64>,
    pub cost_usd: Option<f64>,
    /// The agent's private copy of the project (a git worktree) and its
    /// branch; `None` when the project is not a git repo and every branch
    /// ran in the shared folder.
    pub worktree: Option<String>,
    pub worktree_branch: Option<String>,
    /// Verifier/test evidence and rank when the compare was scored
    /// (see [`judge`]); `None` for a plain compare.
    pub score: Option<judge::LaneScore>,
}

/// The result of a relay run: who ended up answering, their turn, and every
/// automatic handoff it took to get there.
pub struct RelayReport {
    pub answered_by: String,
    pub turn: TurnReport,
    pub handoffs: Vec<(String, String, HandoffReason)>,
}

/// The outcome of a `handoff`: the brief that was handed over and the
/// incoming agent's first response (its Verify echo-back).
pub struct HandoffResult {
    pub handoff_seq: i64,
    pub from: String,
    pub to: String,
    pub brief: Brief,
    pub echo_back: String,
    pub agent_seqs: Vec<i64>,
    pub stop_reason: String,
}

/// What `Session::rewind_before` did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RewindReport {
    /// The fork the conversation continues in (the original is untouched).
    pub session_id: i64,
    /// The message rewound to, for the composer to offer again.
    pub text: String,
    pub code_restored: bool,
    /// Snapshot of the workspace taken just before the code was restored,
    /// so the rewind itself can be undone with `restore_to`.
    pub backup: Option<String>,
}

/// The never-trimmed tier of the context window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskState {
    pub goal: String,
    pub done: Vec<String>,
    pub pending: Vec<String>,
    pub constraints: Vec<String>,
}

impl TaskState {
    /// Compact plain text — the model reads this, so it carries no ids, no
    /// timestamps and no field it would not act on.
    pub fn render(&self) -> String {
        let mut s = String::new();
        if !self.goal.trim().is_empty() {
            s.push_str("goal: ");
            s.push_str(self.goal.trim());
            s.push('\n');
        }
        for (label, items) in [
            ("done", &self.done),
            ("pending", &self.pending),
            ("constraints", &self.constraints),
        ] {
            if items.is_empty() {
                continue;
            }
            s.push_str(label);
            s.push_str(":\n");
            for i in items {
                s.push_str("  - ");
                s.push_str(i.trim());
                s.push('\n');
            }
        }
        s
    }

    pub fn is_empty(&self) -> bool {
        self.goal.trim().is_empty() && self.done.is_empty() && self.pending.is_empty()
    }
}

/// What one compaction pass did.
#[derive(Debug, Clone)]
pub struct CompactReport {
    pub compacted: usize,
    pub remaining: usize,
    /// Which summariser produced these rows, e.g. `ollama:qwen2.5:3b`.
    pub model: String,
    pub took_ms: u64,
    /// True when the pass stopped on the clock rather than finishing its
    /// batch — the signal that the summariser is slow, not that anything failed.
    pub hit_budget: bool,
    /// What the off-path learning pass queued after compaction (`Session::learn`).
    pub learned: LearnReport,
}

/// What one pass of [`Session::learn`] put in the approve queue.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LearnReport {
    /// Lessons drafted from the ledger.
    pub lessons: usize,
    /// Facts suggested for retirement.
    pub retirements: usize,
}

fn clip(text: &str, max_chars: usize) -> String {
    let line = text.trim();
    let first = line.lines().next().unwrap_or("").trim();
    if first.chars().count() <= max_chars {
        return first.to_string();
    }
    let mut out: String = first.chars().take(max_chars).collect();
    out.push('\u{2026}');
    out
}

fn str_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Is this tool-result body nothing but "<title> → completed"?
///
/// Deliberately narrow: only the statuses that mean "it worked and there is
/// nothing to report". Anything else — failed, rejected, a status we have not
/// seen — reaches the next agent unchanged, because the cost of dropping a
/// line that mattered is much higher than the tokens it saves.
fn is_bare_success(body: &str) -> bool {
    chorus_core::render::parse_tool_result(body).is_some_and(|v| v.is_bare_success())
}

/// `CHORUS_ACP_LOG=<path>` writes every JSON-RPC frame, both directions, to a
/// file.
///
/// Off by default and not a flag: it records whatever the config puts in
/// `session/new`, which includes MCP `env` values — that is to say, API keys.
/// It is the only way to answer "did the agent actually receive that server",
/// so it exists; making it an env var the user has to type is the point.
fn acp_log() -> Option<chorus_acp::Log> {
    let path = std::env::var("CHORUS_ACP_LOG").ok()?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    Some(std::sync::Arc::new(std::sync::Mutex::new(
        Box::new(f) as Box<dyn std::io::Write + Send>
    )))
}

/// `CHORUS_MEMORY_FILES=on` brings back the projected CLAUDE.md / AGENTS.md /
/// GEMINI.md in the workspace. Off by default (see `Session::project_memory`).
fn memory_files_enabled() -> bool {
    matches!(
        std::env::var("CHORUS_MEMORY_FILES").as_deref(),
        Ok("on" | "1" | "true")
    )
}

/// Does a user message state something to do, rather than only acknowledge?
fn is_goal_text(body: &str) -> bool {
    let t = body.trim();
    if t == PLAN_APPROVED_PROMPT.trim() {
        return false;
    }
    let low = t.to_lowercase();
    let low = low.trim_end_matches(['.', '!', '?', ' ']);
    const ACKS: &[&str] = &[
        "ok", "okay", "yes", "y", "go", "continue", "go on", "next", "thanks", "thank you",
        "ต่อ", "ทำต่อ", "ทำเลย", "เอาเลย", "ได้", "ได้เลย", "โอเค", "ตกลง", "ใช่", "ครับ", "ค่ะ",
        "ขอบคุณ", "ลุย", "ตามนั้น",
    ];
    !(low.is_empty() || ACKS.contains(&low) || low.chars().count() <= 2)
}

/// The interactive turn without a permission level: the agent works, and asks
/// when it wants to. Resolved to a real mode in `bridge_launch`.
const AUTO_MODE: &str = "auto";

/// Answers one permission request; called with the agent that is asking,
/// which changes when a turn fails over.
pub type AutoAsker = std::sync::Arc<dyn Fn(&str, &PermissionAsk) -> Permission + Send + Sync>;

/// See [`Session::bridge_launch`].
struct BridgeLaunch {
    cfg: CodexConfig,
    free_hand: bool,
    /// See [`crate::taint_gate::Gate::walled`].
    walled: bool,
    mode: String,
    named: Vec<String>,
    requested: secrets::Requested,
    project_env: secrets::ProjectEnv,
}

/// claude-agent-acp only knows Claude Code's own modes and rejects ours
/// ("Invalid Mode"), which left the session on `permissions.defaultMode` from
/// the account's settings. With `dontAsk` or `plan` there, every Write was
/// refused without one request reaching Chorus — no dialog, whatever the
/// app's switch said (seen 26 Oct 2026, claude-agent-acp 0.23.1).
/// `default` asks Chorus about everything; `acceptEdits` takes edits and
/// still asks about commands, which `AllowAll` answers yes. Never
/// `bypassPermissions`: Chorus would stop seeing requests at all.
fn claude_mode(mode: &str) -> &'static str {
    if mode == "agent" {
        "acceptEdits"
    } else {
        "default"
    }
}

/// Note, without stopping, that the agent would not confirm the restricted
/// mode we asked for.
///
/// This used to refuse the turn, on the principle that a safety flag we cannot
/// honour should fail closed. Running it against the real bridges showed that
/// was the wrong lever: `claude-agent-acp` answers neither
/// `session/set_config_option` nor `session/set_mode`, so the rule blocked
/// every Claude turn in the app — while Codex, which *does* answer and reports
/// `read-only` back, writes files anyway. Confirmation turned out to predict
/// nothing at all.
///
/// What actually keeps the promise is the snapshot-and-revert guard around the
/// turn, which needs no cooperation from the agent. So the mode request stays
/// (free, and correct the day a bridge honours it), the outcome is reported,
/// and the guard does the work.
fn note_mode(agent_name: &str, outcome: &chorus_acp::codex::ModeOutcome, log: bool) {
    if !log || outcome.requested.is_empty() || outcome.confirmed() {
        return;
    }
    eprintln!(
        "  ⚠  {agent_name}: ไม่ยืนยันโหมด {} (ช่องทาง {}) — Chorus จะเช็คไฟล์หลังจบเทิร์นแทน",
        outcome.requested, outcome.via
    );
}

fn push_unique(v: &mut Vec<String>, item: &str) {
    let item = item.trim();
    if item.is_empty() || v.iter().any(|x| x == item) {
        return;
    }
    v.push(item.to_string());
}

#[derive(Clone)]
struct ChildRunnerState {
    db_path: PathBuf,
    /// The orchestrating session's workspace: role files are looked up here,
    /// not in a child's worktree.
    cwd: PathBuf,
    forced_bridge: Option<Vec<String>>,
    /// The user's permission for this session — what children are capped by.
    /// Never the orchestrator's own read-only turn policy.
    parent_policy: Policy,
    route_preset: chorus_core::router::RoutePreset,
    caps: chorus_core::agent_control::OrchestraCaps,
    /// Who may run a child. `None` = ask `agents::list_agents()` at spawn
    /// time; tests set it so routing does not depend on this machine's logins.
    candidates: Option<Vec<chorus_core::router::Candidate>>,
    /// subagent id → the cancel tag its current run is filed under. Tags are
    /// unique in the process; subagent ids are only unique per store.
    tags: std::collections::HashMap<i64, i64>,
}

struct SessionChildRunner {
    state: std::sync::Arc<std::sync::Mutex<ChildRunnerState>>,
}

fn epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

type RunnerState = std::sync::Arc<std::sync::Mutex<ChildRunnerState>>;

/// The runner for children `sess` spawns, registered under `sess` only.
fn register_runner(
    store: &Store,
    db: &Path,
    cwd: &Path,
    sess: i64,
) -> (
    RunnerState,
    std::sync::Arc<dyn chorus_core::agent_control::ChildRunner>,
) {
    let state = std::sync::Arc::new(std::sync::Mutex::new(ChildRunnerState {
        db_path: db.to_path_buf(),
        cwd: cwd.to_path_buf(),
        forced_bridge: None,
        parent_policy: Policy::ReadOnly,
        route_preset: Default::default(),
        caps: Default::default(),
        candidates: None,
        tags: Default::default(),
    }));
    let runner: std::sync::Arc<dyn chorus_core::agent_control::ChildRunner> =
        std::sync::Arc::new(SessionChildRunner {
            state: state.clone(),
        });
    chorus_core::agent_control::register_child_runner(store.conn(), sess, runner.clone());
    (state, runner)
}

/// A child's permission: never wider than the parent's, and a child without
/// its own worktree never writes, because it shares the user's tree.
fn child_policy(parent: Policy, has_worktree: bool) -> Policy {
    match parent {
        Policy::AllowAll if has_worktree => Policy::AllowAll,
        Policy::AllowAll | Policy::ReadOnly => Policy::ReadOnly,
        Policy::DenyAll => Policy::DenyAll,
    }
}

/// Paths a child's diff never counts: our shadow repo and the agent files the
/// projector writes into every workspace (see CLAUDE.md 7.11).
const DIFF_EXCLUDES: &[&str] = &[
    ":(exclude).chorus",
    ":(exclude)CLAUDE.md",
    ":(exclude)AGENTS.md",
    ":(exclude)GEMINI.md",
];

/// What a writing child changed in its worktree, untracked files included:
/// `git diff --numstat HEAD` misses every file the child created, which for a
/// builder is most of its work. Untracked files count as all-added lines.
pub fn worktree_diff_stat(dir: &Path) -> (String, Vec<String>) {
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .args(["--"])
            .args(["."])
            .args(DIFF_EXCLUDES)
            .current_dir(dir)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let mut files = Vec::new();
    let (mut ins, mut del) = (0u64, 0u64);
    for line in git(&["diff", "--numstat", "HEAD"])
        .unwrap_or_default()
        .lines()
    {
        let mut f = line.splitn(3, '\t');
        let (a, d, path) = (f.next(), f.next(), f.next());
        if let Some(path) = path {
            ins += a.and_then(|v| v.parse().ok()).unwrap_or(0);
            del += d.and_then(|v| v.parse().ok()).unwrap_or(0);
            files.push(path.to_string());
        }
    }
    let untracked = git(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for path in untracked.lines().map(str::trim).filter(|p| !p.is_empty()) {
        if let Ok(text) = std::fs::read(dir.join(path)) {
            ins += text.iter().filter(|b| **b == b'\n').count() as u64;
        }
        if !files.iter().any(|f| f == path) {
            files.push(path.to_string());
        }
    }
    let n = files.len();
    let stat = format!(
        "{n} file{} changed, {ins} insertion{}(+), {del} deletion{}(-)",
        if n == 1 { "" } else { "s" },
        if ins == 1 { "" } else { "s" },
        if del == 1 { "" } else { "s" },
    );
    (stat, files)
}

/// The prompt a child starts from: its role's instructions, then the task.
fn child_prompt(role: Option<&chorus_core::roles::AgentRole>, task: &str) -> String {
    let rendered;
    let task = match chorus_core::agent_control::TaskSpec::split(task) {
        (_, Some(spec)) => {
            rendered = spec.render();
            rendered.as_str()
        }
        (plain, None) => plain,
    };
    match role
        .map(|r| r.system_prompt.trim())
        .filter(|p| !p.is_empty())
    {
        Some(sp) => format!("{sp}\n\n---\nTask:\n{task}"),
        None => task.to_string(),
    }
}

/// Run one child to the end on the calling thread. Everything it spawns is
/// filed under the subagent id, so stopping it stops only it.
#[allow(clippy::too_many_arguments)]
fn run_child_turn(
    db_path: &Path,
    child_sess_id: i64,
    tag: i64,
    forced_bridge: Option<Vec<String>>,
    preset: chorus_core::router::RoutePreset,
    route: &crate::orchestra::ChildRoute,
    chain: &[AgentSpec],
    prompt: &str,
    policy: Policy,
    has_worktree: bool,
) -> Result<(String, String, Vec<String>)> {
    let _scope = chorus_acp::scope::cancel_scope(tag);
    let mut child = Session::open(db_path, child_sess_id)?;
    if let Some(fb) = forced_bridge {
        child = child.with_bridge(fb);
    }
    child.set_route_preset(preset);
    child.set_model(&route.agent, &route.model);
    let rep = child.run_relay(chain, prompt, policy)?;
    let (stat, files) = if has_worktree {
        worktree_diff_stat(&child.cwd)
    } else {
        ("0 files changed".to_string(), Vec::new())
    };
    Ok((rep.turn.message, stat, files))
}

fn parent_of(sub: &chorus_core::agent_control::Subagent) -> i64 {
    sub.parent_sess.unwrap_or_default()
}

/// Whether `agent` may answer a one-shot opinion: `want` is a provider id, or
/// `other_than:<asker>` for "anyone but the provider of this agent".
fn opinion_provider_ok(want: &str, agent: &str) -> bool {
    let provider = crate::orchestra::provider_for(agent);
    match want.strip_prefix("other_than:") {
        Some(asker) => provider != crate::orchestra::provider_for(asker),
        None => provider == want,
    }
}

/// What a finished writing child's work gets before the lead reads it:
/// a label when it edited outside its `files_owned`, then the project's check
/// and its `done_when`, sent back to the same child once on failure.
fn finish_writer(
    first: crate::child_verify::Work,
    spec: &Option<chorus_core::agent_control::TaskSpec>,
    st: &ChildRunnerState,
    worktree: Option<&str>,
    has_worktree: bool,
    run: &dyn Fn(&str) -> Result<crate::child_verify::Work>,
) -> crate::child_verify::Work {
    let Some(wt) = worktree.filter(|_| has_worktree) else {
        return first;
    };
    let done_when = spec.as_ref().map(|s| s.done_when.clone()).unwrap_or_default();
    let (cwd, wt) = (st.cwd.clone(), PathBuf::from(wt));
    let trust = chorus_core::trust::TrustStore::default_location();
    let confine = |argv: &[String], dir: &Path| sandbox::wrap(argv, dir, sandbox::Profile::Workspace);
    let mut verify = || crate::child_verify::verify_child(&trust, &confine, &cwd, &wt, &done_when);
    let mut rerun = |text: &str| run(text).map_err(|e| format!("{e:#}"));
    let mut out = crate::child_verify::gate(first, &mut verify, &mut rerun);
    // Files Chorus itself projects into every checkout are not the child's.
    let touched: Vec<String> = out
        .2
        .iter()
        .filter(|f| !is_projected_file(f))
        .cloned()
        .collect();
    let owned = spec.as_ref().map(|s| s.files_owned.as_slice()).unwrap_or(&[]);
    let outside = chorus_core::orchestra_plan::outside_owned(&touched, owned);
    if !outside.is_empty() {
        out.0.push_str(&format!(
            "\n\n{}",
            chorus_core::orchestra_plan::scope_label(&outside)
        ));
    }
    out
}

impl SessionChildRunner {
    fn tag_of(&self, subagent_id: i64) -> Option<i64> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.tags.get(&subagent_id).copied())
    }
}

impl chorus_core::agent_control::ChildRunner for SessionChildRunner {
    fn run_child(
        &self,
        subagent: &chorus_core::agent_control::Subagent,
        weight: Option<&str>,
    ) -> chorus_core::Result<()> {
        use chorus_core::agent_control::{self as ac, SubagentStatus};
        let Some(child_sess_id) = subagent.child_sess else {
            return Ok(());
        };
        let tag = chorus_acp::scope::new_tag();
        let st = self
            .state
            .lock()
            .map(|mut s| {
                s.tags.insert(subagent.id, tag);
                s.clone()
            })
            .map_err(|_| chorus_core::ChorusError::Invalid("child runner state poisoned".into()))?;
        // Route here, before any thread: a role that pins a model nobody
        // offers, or no ready agent at all, fails the spawn where the
        // orchestrator can see it.
        let candidates = st
            .candidates
            .clone()
            .unwrap_or_else(|| crate::orchestra::candidates_from(&crate::agents::list_agents()));
        let spec = ac::TaskSpec::split(&subagent.task).1;
        // A one-shot opinion goes to another provider, or it is not an opinion.
        let candidates = match spec.as_ref().map(|s| s.prefer_provider.as_str()) {
            Some(want) if !want.is_empty() => {
                let kept: Vec<_> = candidates
                    .into_iter()
                    .filter(|c| opinion_provider_ok(want, &c.agent))
                    .collect();
                if kept.is_empty() {
                    return Err(chorus_core::ChorusError::Invalid(
                        "no ready agent from a different provider to ask (login to a second \
                         account in Settings › Accounts)"
                            .into(),
                    ));
                }
                kept
            }
            _ => candidates,
        };
        let role = chorus_core::roles::find_role(&st.cwd, &subagent.role);
        let route = crate::orchestra::route_child(
            &candidates,
            &subagent.role,
            weight,
            st.route_preset,
            role.as_ref().and_then(|r| r.model.as_deref()),
        )
        .map_err(|e| chorus_core::ChorusError::Invalid(format!("{e:#}")))?;
        let chain = crate::orchestra::child_chain(&route, &candidates);
        let mut prompt = child_prompt(role.as_ref(), &subagent.task);
        // What siblings have already posted, for a child that starts late.
        if let Ok(store) = Store::open(&st.db_path) {
            let notes = chorus_core::orchestra_plan::board(store.conn(), parent_of(subagent));
            if !notes.is_empty() {
                prompt.push_str(&format!(
                    "\n\nBoard (changes siblings already made):\n{}",
                    chorus_core::orchestra_plan::render_board(&notes, Some(subagent.id))
                ));
            }
        }
        let has_worktree = subagent.worktree.is_some();
        let policy = child_policy(st.parent_policy, has_worktree);
        let subagent_id = subagent.id;
        let worktree_path = subagent.worktree.clone();
        let parent = subagent.parent_sess.unwrap_or_default();
        let deadline = {
            let store = Store::open(&st.db_path)?;
            ac::wall_deadline_ms(store.conn(), parent, &st.caps)?
        };

        std::thread::spawn(move || {
            // Wall time is a cap on running children too, not only on the
            // next spawn: past the deadline the child is stopped and waits
            // for the user's Continue (which restarts the clock).
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            if let Some(deadline) = deadline {
                let (done, db, caps) = (done.clone(), st.db_path.clone(), st.caps);
                std::thread::spawn(move || {
                    use std::sync::atomic::Ordering::SeqCst;
                    while !done.load(SeqCst) {
                        if epoch_ms() >= deadline {
                            if let Ok(store) = Store::open(&db) {
                                if ac::pause_for_wall_time(store.conn(), subagent_id, &caps)
                                    .is_ok_and(|s| s.status == SubagentStatus::Waiting)
                                {
                                    chorus_acp::cancel_tag(tag);
                                }
                            }
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                });
            }
            let run = |text: &str| {
                run_child_turn(
                    &st.db_path,
                    child_sess_id,
                    tag,
                    st.forced_bridge.clone(),
                    st.route_preset,
                    &route,
                    &chain,
                    text,
                    policy,
                    has_worktree,
                )
            };
            let res = run(&prompt).map(|first| {
                finish_writer(first, &spec, &st, worktree_path.as_deref(), has_worktree, &run)
            });
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            let Ok(store) = Store::open(&st.db_path) else {
                return;
            };
            // A child stopped by the user or paused at the wall clock keeps
            // that status; only a child still `running` gets an outcome.
            let still_running = ac::get_subagent(store.conn(), subagent_id)
                .is_ok_and(|s| s.status == SubagentStatus::Running);
            if !still_running {
                return;
            }
            let _ = match res {
                Ok((message, stat, files)) => {
                    ac::complete_agent(store.conn(), subagent_id, &message, Some(&stat), &files)
                }
                Err(e) => ac::fail_agent(store.conn(), subagent_id, &format!("Failed: {e:#}")),
            };
        });

        Ok(())
    }

    fn cancel_child(&self, subagent_id: i64) -> chorus_core::Result<()> {
        if let Some(tag) = self.tag_of(subagent_id) {
            chorus_acp::cancel_tag(tag);
        }
        Ok(())
    }

    fn cancel_all(&self, _parent_sess: i64) -> chorus_core::Result<()> {
        // This runner belongs to one orchestrating session, so every tag it
        // handed out is one of that session's children.
        let tags: Vec<i64> = self
            .state
            .lock()
            .map(|s| s.tags.values().copied().collect())
            .unwrap_or_default();
        for tag in tags {
            chorus_acp::cancel_tag(tag);
        }
        Ok(())
    }

    fn caps(&self) -> chorus_core::agent_control::OrchestraCaps {
        self.state.lock().map(|s| s.caps).unwrap_or_default()
    }
}

/// Files Chorus itself writes into a workspace before a turn: the projected
/// agent files and Claude skills (CLAUDE.md 7.11, 7.16).
fn is_projected_file(path: &str) -> bool {
    matches!(path, "CLAUDE.md" | "AGENTS.md" | "GEMINI.md")
        || path.starts_with(".claude/skills/")
        || path.starts_with(".agents/skills/")
}

/// One agent event as a ledger row. `children` maps a provider subagent's
/// bridge key to the child session that holds its transcript.
fn event_row(
    ev: &AgentEvent,
    children: &std::collections::HashMap<String, i64>,
) -> (EventKind, String) {
    match ev {
        AgentEvent::Message(m) => (EventKind::Msg, m.clone()),
        AgentEvent::ToolCall { title, kind } => (EventKind::ToolCall, format!("{kind}: {title}")),
        AgentEvent::ToolResult {
            title,
            status,
            exit,
            output,
        } => (
            EventKind::ToolResult,
            chorus_core::render::encode_tool_result(title, status, *exit, output),
        ),
        AgentEvent::SubagentSpawned {
            session_id,
            parent_session_id,
            name,
            task,
        } => (
            EventKind::ToolCall,
            serde_json::json!({
                "event": "subagent_spawned",
                "sessionId": session_id,
                "parentSessionId": parent_session_id,
                "childSession": children.get(session_id),
                "name": name,
                "task": task,
            })
            .to_string(),
        ),
        AgentEvent::SubagentState {
            session_id,
            state,
            message,
        } => (
            EventKind::ToolResult,
            serde_json::json!({
                "event": "subagent_state_update",
                "sessionId": session_id,
                "childSession": children.get(session_id),
                "state": state,
                "message": message,
            })
            .to_string(),
        ),
        AgentEvent::Diff { path, old, new } => (EventKind::Diff, render_diff(path, old, new)),
    }
}

/// What an orchestra-mode turn did: the relay result, and the chain it led
/// with (`lead[0]` is who was asked first; `relay.handoffs` says who took over).
pub struct OrchestraReport {
    pub relay: RelayReport,
    pub lead: Vec<crate::orchestra::Lead>,
}

/// "Allow for this session" answers, so the same request does not ask
/// twice. Keyed by what the dialog showed (tool title + kind): Claude titles
/// a shell call with the command itself, so a new command still asks.
/// Memory only — closing the session or the app forgets every grant.
#[derive(Debug, Default)]
pub struct PermissionGrants(std::collections::HashSet<(String, String)>);

impl PermissionGrants {
    fn key(ask: &PermissionAsk) -> (String, String) {
        (ask.tool.trim().to_string(), ask.kind.trim().to_lowercase())
    }

    pub fn allows(&self, ask: &PermissionAsk) -> bool {
        // An earlier "always" does not cover an action that leaves the machine
        // in a turn that has read something from outside (E2): it asks again.
        ask.tainted_by.is_none() && self.0.contains(&Self::key(ask))
    }

    pub fn grant(&mut self, ask: &PermissionAsk) {
        self.0.insert(Self::key(ask));
    }
}

/// A turn that read something from outside the project (E2), for the label
/// the shell draws on it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TurnTaint {
    /// The user message that started the turn.
    pub user_seq: i64,
    /// The last ledger row of the turn.
    pub last_seq: i64,
    pub label: String,
    pub sources: Vec<chorus_core::taint::Source>,
}

pub struct Session {
    store: Store,
    sess: i64,
    cwd: PathBuf,
    /// The project folder when `cwd` is this session's own copy of it
    /// (`chorus_core::session_copy`).
    copy_of: Option<PathBuf>,
    /// The project's other folders, which a copy only reads.
    read_folders: Vec<PathBuf>,
    user: i64,
    /// A forced ACP command for every agent, set by `with_bridge` (tests
    /// point it at the in-repo mock). `None` means resolve per agent name
    /// via `chorus_acp::codex::bridge_for`.
    forced_bridge: Option<Vec<String>>,
    /// Echo permission decisions to stderr (CLI only — see `log_permissions`).
    log_permissions: bool,
    /// Shadow git repo for the workspace. `None` when `git` is unavailable
    /// or the workspace can't host one — the session still runs, handoffs
    /// just carry no auto-diff.
    checkpoint: Option<Checkpoint>,
    /// agent name → the model id the user picked for it, if any.
    models: std::collections::HashMap<String, String>,
    /// How Auto routing leans for this session (composer menu). Not stored
    /// in the ledger: it is a dispatch setting, not something anyone said.
    route_preset: chorus_core::router::RoutePreset,
    /// Sha the handoff brief's diff is measured from — the shadow repo's
    /// HEAD when the session opened, or the last review baseline.
    base_ckpt: String,
    /// Git HEAD at turn end. If this changes between turns, user made a commit.
    turn_end_git_head: Option<String>,
    /// Guard sha before the latest turn started (for Latest turn scope).
    last_turn_guard: Option<String>,
    /// Guard sha when the current agent took over (for Current agent scope).
    agent_turn_start_guard: Option<String>,
    /// A handoff prepared when the user picked another provider's model: the
    /// agent it is for and the brief. The next turn to that agent carries it
    /// (one handoff event + the brief ahead of the user's message); a turn to
    /// anyone else drops it. Memory only — the ledger is written at send time.
    prepared_handoff: Option<(String, Brief)>,
    /// The in-process MCP server handed to every agent (exposes
    /// `memory.propose`). `None` when it couldn't bind a port.
    mcp: Option<McpServer>,
    /// Where facts and proposals live when this session belongs to a
    /// project: one store shared by every folder in it. `None` = the
    /// session's own store, as before projects existed.
    memory: Option<Store>,
    global_memory: Option<Store>,
    runner_state: RunnerState,
    /// This session's entry in the child-runner registry, removed on drop.
    runner: std::sync::Arc<dyn chorus_core::agent_control::ChildRunner>,
    /// Set while the orchestrator's own turn runs: the user's permission,
    /// which caps its children, while the turn itself is read-only.
    lead_policy: Option<Policy>,
    /// Symbol map of the workspace, rebuilt only when its source files change.
    /// Behind a Mutex because `assemble_context` takes `&self`.
    repo_map: std::sync::Mutex<chorus_core::repo_map::RepoMapCache>,
    /// Set while a plan turn runs (`run_plan_with_attachments`): the prompt
    /// carries `PLAN_MODE_GUIDANCE`, the ledger keeps only what the user typed.
    plan_turn: bool,
    /// Set while [`Session::run_auto`] runs: who answers the agent's asks.
    auto_asker: Option<AutoAsker>,
    /// Loop-guard notices from the turn in flight, written to the ledger after
    /// the agent's own events so the thread reads in the order things happened.
    loop_notes: std::sync::Mutex<Vec<String>>,
    /// Side effects (push, PR, …) the agent started this turn whose result has
    /// not been recorded: `(tool title, intent seq)`. See `chorus_core::journal`.
    open_intents: std::sync::Mutex<Vec<(String, i64)>>,
    /// Reviewer from another provider, run after a builder turn changed files
    /// (R6a). `None` = off.
    cross_review: Option<CrossReview>,
    /// Sandbox for the checks a scored compare runs in lane worktrees.
    /// `None` = Seatbelt; a host with its own sandbox (and tests) sets one.
    lane_confine: Option<LaneConfine>,
    /// The user's computer-use switch (Settings › off by default).
    computer_use: bool,
    /// Let Claude use the user's own Chrome through the Claude in Chrome
    /// extension (Settings › off by default).
    claude_chrome: bool,
    /// Let Claude Code keep its own auto memory (`~/.claude/projects/*/memory`).
    /// Off by default: Chorus memory is single-sourced, so a second, private
    /// memory that other agents never see is turned off for Claude's turns
    /// (Settings › off by default). See `provider_memory_env`.
    claude_auto_memory: bool,
    memory_review_turn: bool,
    /// The agent sandbox denies reading `.env*` and key files; Chorus reads
    /// the project `.env` itself and passes its variables as environment
    /// (Settings › on by default).
    hide_secret_files: bool,
    /// The other folders of this session's project (the app's Projects).
    /// Agents are told about them every turn and the sandbox treats them
    /// like the working directory.
    project_folders: Vec<PathBuf>,
    /// Ids of the memory facts the latest `assemble_context` put in the prompt.
    /// `assemble_context` only notes them here; the turn's epilogue
    /// (`account_memory`) is what writes the counters (7.2b: assembling makes
    /// nothing).
    injected_facts: std::sync::Mutex<Vec<i64>>,
    /// Keep the agent running between this session's turns (`crate::live`).
    /// Off for whoever runs one turn and leaves: the CLI, children, lanes.
    keep_agents: bool,
    /// Names this handle in the idle-agent registry.
    live_owner: u64,
    /// The agent of the turn in flight, until the ledger has the turn.
    /// Anything that fails in between drops it.
    held_agent: std::sync::Mutex<Option<crate::live::Live>>,
    /// What an agent had done when its turn failed or was stopped, until
    /// `settle` writes it down.
    partial_turn: std::sync::Mutex<Option<TurnOutcome>>,
}

/// What a turn sends. `full` stands on its own: the session as the ledger has
/// it, plus the message. `new` is what an agent that already has the
/// conversation needs instead; turns without it always start a fresh agent and
/// never leave one running.
struct TurnText<'a> {
    full: &'a str,
    new: Option<&'a NewText>,
}

struct NewText {
    instruction: String,
    /// The prepared handoff brief riding with the message.
    brief: Option<String>,
    /// Newest ledger row before this turn wrote anything.
    known_to: i64,
}

/// What an agent is told about the rest of its project. Names and absolute
/// paths only; the files themselves it reads like any other.
pub fn project_folders_guidance(folders: &[PathBuf], can_write: bool) -> String {
    if folders.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n\n(Chorus: this session's project has more folders than the working directory. ",
    );
    s.push_str(if can_write {
        "You can read and edit them too; use their absolute paths:\n"
    } else {
        "You can read them (this turn writes nothing); use their absolute paths:\n"
    });
    for f in folders {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        s.push_str(&format!("- {name}: {}\n", f.display()));
    }
    s.push_str(")\n");
    s
}

/// What an agent working in a session's own copy is told about it.
pub fn copy_guidance(cwd: &Path, project: &Path, others: &[PathBuf]) -> String {
    let mut s = format!(
        "\n\n(Chorus: another session is working in this project, so this one works in its own \
         copy. Your working directory {} is a git worktree of {} and started with its uncommitted \
         changes. Edit files here only; the user brings the work into the project from Chorus, so do \
         not commit, merge or push for that. Files git ignores (dependencies, build output, .env) are \
         not in the copy: install or build here what you need.",
        cwd.display(),
        project.display()
    );
    if !others.is_empty() {
        s.push_str(" You can read the project's other folders but not change them:");
        for f in others {
            s.push_str(&format!("\n- {}", f.display()));
        }
    }
    s.push_str(")\n");
    s
}

/// Sent as the user's message, so it is in the thread and any agent can take
/// it up.
fn conflict_prompt(files: &[String]) -> String {
    format!(
        "งานในสำเนานี้ชนกับที่แก้ในโปรเจกต์ ช่วยรวมสองฝั่งให้ที ไฟล์ที่ชนกัน:\n{}\n\n\
         ในไฟล์มีเครื่องหมาย <<<<<<< / ======= / >>>>>>> ครอบจุดที่ชน ส่วนบนคือของโปรเจกต์ ส่วนล่างคือของสำเนานี้ \
         เก็บสิ่งที่ทั้งสองฝั่งตั้งใจทำไว้ เอาเครื่องหมายออกให้หมด แล้วบอกว่าตัดสินแต่ละจุดยังไง \
         ถ้าไฟล์ไหนไม่มีเครื่องหมาย (เช่นฝั่งหนึ่งลบไฟล์) ให้เลือกว่าจะเก็บหรือลบ",
        files.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
    )
}

/// Replace every secret in `text` with its `$CHORUS_SECRET_…` name, before
/// it reaches the ledger or a prompt. Never fails: when the Keychain refuses
/// a value it is still masked, it just cannot be injected back later.
fn mask_secrets(text: &str) -> String {
    let m = secrets::user_vault().mask(text);
    if m.unstored > 0 {
        eprintln!(
            "  ⚠  ซ่อน secret {} ค่าแล้ว แต่เก็บลง Keychain ไม่ได้ — agent จะใช้ค่าจริงไม่ได้",
            m.unstored
        );
    }
    m.text
}

/// Environment that turns on a provider's *own* browser integration for its
/// bridge process. Only Claude has one that works outside its own app:
/// `CLAUDE_CODE_ENABLE_CFC=1` starts Claude Code with Claude in Chrome on
/// (code.claude.com/docs/en/env-vars, checked 20 Oct 2026; read from the
/// process environment — Claude Code ignores it in project settings).
/// Codex's Chrome extension works only in the Codex app, not its CLI.
/// Antigravity (`agy`) has a built-in browser subagent that needs no switch
/// from us; whether it runs under `agy --input-format stream-json` and the
/// Seatbelt profile is not verified yet.
/// Off adds nothing, so the user's own `/chrome` default still applies.
pub fn provider_browser_env(agent_name: &str, claude_chrome: bool) -> Vec<(String, String)> {
    if claude_chrome && agent_name.to_lowercase().contains("claude") {
        vec![("CLAUDE_CODE_ENABLE_CFC".to_string(), "1".to_string())]
    } else {
        Vec::new()
    }
}

/// `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` keeps Claude Code from loading or
/// writing its auto memory (code.claude.com/docs/en/env-vars and /memory,
/// checked 18 Nov 2026; the Agent SDK docs list auto memory among what an SDK
/// process picks up from `~/.claude`, and name this variable as the way to turn
/// it off). Without it a Claude turn under `claude-agent-acp` may read and write
/// notes no other agent sees — a second memory beside Chorus's. `allow` leaves
/// the user's own setting alone (it does not force it on). Other agents have no
/// such memory, so they get nothing. Takes effect from the next turn's bridge.
pub fn provider_memory_env(agent_name: &str, allow_claude_auto_memory: bool) -> Vec<(String, String)> {
    if !allow_claude_auto_memory && agent_name.to_lowercase().contains("claude") {
        vec![("CLAUDE_CODE_DISABLE_AUTO_MEMORY".to_string(), "1".to_string())]
    } else {
        Vec::new()
    }
}

/// Rides with the prompt of a plan turn, never stored (rule 2.1). The turn
/// itself runs under `Policy::ReadOnly`, so this is the explanation, not the
/// enforcement: Seatbelt blocks writes and `revert_if_touched` rolls back any
/// that got through.
const PLAN_MODE_GUIDANCE: &str = "\n\n(Chorus plan mode: this turn is read-only — writes are \
     blocked and anything changed is rolled back. Read and search as much as you need, but do \
     not edit files, run commands that change anything, or spawn subagents. Reply with a short \
     numbered plan: what you will change and in which files, the risks, and how you will verify \
     it. The user approves the plan before anything runs.)\n";

/// Rides with every turn's prompt, never stored (rule 2.1). Two failure modes
/// make an agent look finished while it is not: starting on a task that lacks
/// what it needs (then guessing), and bending a test or the spec so a check
/// goes green. Both are cheaper to say out loud than to review afterwards.
const HONESTY_GUIDANCE_OFTEN: &str = "\n(Chorus: if the task is missing information you need in order \
     to act (which file, which behaviour, which constraint), ask the user before starting instead \
     of guessing. If the spec cannot be met, say so plainly. Do not edit, weaken, skip or delete \
     a test just to make it pass; if a test is wrong, say why and let the user decide.)\n";

/// Default (`ask_policy`): fewer interruptions. Settle ordinary ambiguity,
/// say what was assumed, ask only when a wrong guess is costly.
const HONESTY_GUIDANCE_QUIET: &str = "\n(Chorus: if something is unclear, choose the most reasonable \
     reading, go on, and say what you assumed. Ask the user only when a wrong guess would be costly \
     or hard to undo (deleting data, spending money, changing a public contract). If the spec \
     cannot be met, say so plainly. Do not edit, weaken, skip or delete a test just to make it \
     pass; if a test is wrong, say why and let the user decide.)\n";

fn honesty_guidance() -> &'static str {
    match chorus_core::ask_policy::AskPolicy::current().lead {
        chorus_core::ask_policy::LeadEscalation::Often => HONESTY_GUIDANCE_OFTEN,
        chorus_core::ask_policy::LeadEscalation::WhenStuck => HONESTY_GUIDANCE_QUIET,
    }
}

/// What a child agent is told about working next to others.
const CHILD_AGENT_HINT: &str = "(Chorus: you are one of several agents on this task. Stay inside \
the files you own. If you are blocked or an assumption would be costly to get wrong, ask the lead \
with `chorus_ask_lead` (at most 3 questions; if no answer comes, go on with your best assumption \
and say so). If you change an interface others rely on, post one line with `chorus_board_post`. \
`chorus_board_read` shows what the others posted. For a second opinion from another provider use \
`chorus_ask_provider`. The lead decides and merges.)\n";

/// Added only when someone is registered to answer: an agent is never told to
/// call a tool it was not given.
const ASK_USER_HINT: &str = "(Chorus: you can ask with the `chorus_ask_user` tool.)\n";

/// Same rule for the other two ways an agent can reach the person: it asks for
/// a credential instead of having it pasted into chat, and lets taste decide
/// between versions it made.
const REQUEST_SECRET_HINT: &str = "(Chorus: if you need a key or token, ask with the \
     `chorus_request_secret` tool; never ask the user to paste it into chat.)\n";
const VARIANTS_HINT: &str = "(Chorus: when you made several versions of something visual and taste \
     decides, show them with the `chorus_offer_variants` tool.)\n";

const BROWSER_HINT: &str = "(Chorus: you have a real browser, the `browser` tool. After you change a page, \
     open it there and check that it works. To log in, use its fill_secret action with the variable's \
     name; never print or type a password.)\n";

/// Identical consecutive tool calls in one turn: warn at `warn`, stop at `stop`.
/// Consecutive on purpose. Running `cargo test` five times in a fix loop is
/// work (an edit sits between the runs); the same call back to back with
/// nothing in between is a loop. Off with `CHORUS_LOOP_GUARD=off`.
const LOOP_WARN_AT: u32 = 3;
const LOOP_STOP_AT: u32 = 6;

#[derive(Debug, PartialEq, Eq)]
pub enum LoopVerdict {
    Fine,
    Warn(u32),
    Stop(u32),
}

/// Counts back-to-back repeats of the same tool call: same title and same
/// arguments. Pure, so the thresholds are testable without an agent.
///
/// A title alone can be generic ("Read file"), so six different reads in a row
/// would look like a loop. A call whose frame carried no arguments can still
/// count toward the warning, but never toward a Stop: a false Stop throws away
/// a turn, a missed loop only costs tokens.
#[derive(Debug)]
pub struct RepeatGuard {
    warn_at: u32,
    stop_at: u32,
    last: String,
    last_args: Option<u64>,
    run: u32,
}

impl RepeatGuard {
    pub fn new(warn_at: u32, stop_at: u32) -> Self {
        Self {
            warn_at,
            stop_at,
            last: String::new(),
            last_args: None,
            run: 0,
        }
    }

    /// Feed the next tool call. `Warn` is returned once, at the threshold,
    /// not on every further repeat; `Stop` once, at its own, and only when
    /// the repeated calls carried arguments to compare.
    pub fn see(&mut self, title: &str, args: Option<u64>) -> LoopVerdict {
        let title = title.trim();
        if title == self.last && args == self.last_args {
            self.run += 1;
        } else {
            self.last = title.to_string();
            self.last_args = args;
            self.run = 1;
        }
        if self.run == self.stop_at && self.last_args.is_some() {
            LoopVerdict::Stop(self.run)
        } else if self.run == self.warn_at {
            LoopVerdict::Warn(self.run)
        } else {
            LoopVerdict::Fine
        }
    }

    pub fn last(&self) -> &str {
        &self.last
    }
}

/// The turn was cut off because the agent repeated one call. Carried as a
/// typed error so the relay can tell it from the user's own Stop press.
#[derive(Debug)]
pub struct LoopStopped(pub String);

impl std::fmt::Display for LoopStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoopStopped {}

/// A turn whose edits were undone because the person pressed Deny.
#[derive(Debug)]
struct RefusedEdits(String);

impl std::fmt::Display for RefusedEdits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RefusedEdits {}

fn loop_guard_enabled() -> bool {
    !std::env::var("CHORUS_LOOP_GUARD").is_ok_and(|v| v.eq_ignore_ascii_case("off"))
}

fn short_title(title: &str) -> String {
    let t: String = title.chars().filter(|c| !c.is_control()).collect();
    if t.chars().count() > 80 {
        format!("{}…", t.chars().take(80).collect::<String>())
    } else {
        t
    }
}

/// What the user "says" when they press approve on a plan. Stored in the
/// ledger like any message, so every later agent can see the plan was agreed.
pub const PLAN_APPROVED_PROMPT: &str =
    "Plan approved. Carry out the plan above, then report what you changed and how you verified it.";

/// Ceiling on the repo map, whatever the window: past ~1k tokens the extra
/// symbols are ones the agent would look up itself anyway (Aider's default).
const REPO_MAP_MAX_TOKENS: i64 = 1024;

/// Ledger rows a turn looks back over.
const HISTORY: usize = 400;

/// News for a running agent beyond this is a sign to start afresh.
const DELTA_MAX_TOKENS: i64 = 30_000;

fn tool_refs_on() -> bool {
    !std::env::var("CHORUS_R1_TOOL_REFS").is_ok_and(|v| v == "off")
}

/// Rows that tell an agent nothing: a call that only reports it finished, and
/// Chorus's own bookkeeping.
fn worth_sending(e: &Event, body: &str) -> bool {
    match e.kind {
        EventKind::ToolResult => !is_bare_success(body),
        EventKind::Decision => !chorus_core::journal::is_marker(body),
        _ => true,
    }
}

/// The tool calls of a turn, its provider subagents' included.
fn calls(outcome: &TurnOutcome) -> Vec<(&str, &str)> {
    let all = outcome.children.iter().flat_map(|c| &c.events).chain(&outcome.events);
    all.filter_map(|e| match e {
        AgentEvent::ToolCall { title, kind } => Some((title.as_str(), kind.as_str())),
        _ => None,
    })
    .collect()
}

/// What the agent already running for this session would be sent next.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LivePreview {
    pub agent: String,
    /// The new part, without the message still to be typed.
    pub text: String,
    pub tokens: i64,
    /// What Chorus has sent it so far.
    pub sent_tokens: i64,
}

impl Drop for Session {
    fn drop(&mut self) {
        crate::live::forget_owner(self.live_owner);
        chorus_core::agent_control::unregister_child_runner(
            self.store.conn(),
            self.sess,
            &self.runner,
        );
    }
}

pub fn real_git_head(cwd: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

/// Open the shadow repo and pick the base sha a handoff diff is measured
/// from. On a brand-new repo we snapshot the current tree; on an existing
/// one we take `HEAD` and leave the tree alone, so the diff covers whatever
/// agents have changed since — not since this process started.
///
/// `new_session` is the exception to "leave the tree alone": a session that
/// just started must be measured from *now*. Otherwise the base is the last
/// snapshot some earlier session left in the shadow repo, and every file made
/// since then — by another session, the user, another tool — shows up as this
/// session's work (and in the Git sheet as "49 files").
fn open_checkpoint(cwd: &Path, new_session: bool) -> (Option<Checkpoint>, String) {
    // A shadow repo would bring a deleted folder back, empty.
    if !cwd.is_dir() {
        return (None, String::new());
    }
    match Checkpoint::open_reporting(cwd) {
        Ok((ck, fresh)) => {
            // A shadow repo can exist without a single commit (opened earlier
            // by something other than a session); treat that like a fresh one,
            // otherwise the session has no base to diff against or restore to.
            let head = ck.head().unwrap_or_default();
            let base = if fresh || head.is_empty() || new_session {
                ck.snapshot("session base").unwrap_or_default()
            } else {
                head
            };
            (Some(ck), base)
        }
        Err(_) => (None, String::new()),
    }
}

/// What the thread shows where the person pressed Stop.
const STOPPED_NOTE: &str = "⏹ คุณหยุดเทิร์นนี้";

impl Session {
    /// [`Session::create`], in a copy of `folder` when another session is at
    /// work there. Where no copy can be made (no git, no commit yet) it opens
    /// in the folder itself and its turns wait for the other session.
    pub fn create_beside(db: &Path, folder: &Path, title: &str) -> Result<Self> {
        use chorus_core::{session_copy, worktrees};
        if crate::turns::folder_busy(folder) {
            chorus_acp::env::repair_process_path();
            if let Ok(Some(copy)) = session_copy::create(folder, &worktrees::default_worktrees_dir()) {
                return Self::create(db, &copy.cwd, title).inspect_err(|_| {
                    let _ = session_copy::remove(&copy.cwd);
                });
            }
        }
        Self::create(db, folder, title)
    }

    /// The folder this session belongs to: project settings, skills, secrets
    /// and notes are read there. Files are worked on in `cwd`, which differs
    /// when the session has its own copy.
    pub fn project_dir(&self) -> &Path {
        self.copy_of.as_deref().unwrap_or(&self.cwd)
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn copy_of(&self) -> Option<&Path> {
        self.copy_of.as_deref()
    }

    /// Bring this session's copy into its project. On a conflict the project
    /// stays as it is; see [`Session::take_conflicts`].
    pub fn merge_copy(&mut self) -> Result<chorus_core::session_copy::Merge> {
        use chorus_core::session_copy::{self, Merge};
        let project = self.copy_of.clone().context("session นี้ทำงานในโปรเจกต์โดยตรงอยู่แล้ว")?;
        let _both = crate::turns::hold(&self.store_key(), self.sess, &[&self.cwd, &project])?;
        let merged = session_copy::merge(&self.cwd)?;
        if let Merge::Merged(files) = &merged {
            // What is in the project now is no longer this session's open work.
            let _ = self.mark_reviewed();
            const SHOWN: usize = 20;
            let more = files.len().saturating_sub(SHOWN);
            let mut note = format!(
                "รวมงานจากสำเนาเข้าโปรเจกต์แล้ว: {}",
                files.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ")
            );
            if more > 0 {
                note.push_str(&format!(" และอีก {more} ไฟล์"));
            }
            let seq = ledger::append(
                self.store.conn(),
                &NewEvent::new(self.sess, EventKind::Decision, self.user, mask_secrets(&note)),
            )?;
            self.announce(seq);
        }
        Ok(merged)
    }

    /// Put the project's side of a conflicting merge into the copy. Returns
    /// the files both sides changed and the message that asks the agent to
    /// settle them.
    pub fn take_conflicts(&mut self) -> Result<(Vec<String>, String)> {
        anyhow::ensure!(self.copy_of.is_some(), "session นี้ทำงานในโปรเจกต์โดยตรงอยู่แล้ว");
        let _folder = crate::turns::hold(&self.store_key(), self.sess, &[&self.cwd])?;
        let files = chorus_core::session_copy::bring_conflicts(&self.cwd)?;
        let prompt = conflict_prompt(&files);
        Ok((files, prompt))
    }

    /// Open (or create) the store and start a new session in it.
    pub fn create(db: &Path, cwd: &Path, title: &str) -> Result<Self> {
        chorus_acp::env::repair_process_path();
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let store = Store::open(db).context("open store")?;
        let user = actor::intern(store.conn(), "user", "human")?;
        let title = mask_secrets(title);
        let sess = ledger::new_session(store.conn(), &title, &cwd.to_string_lossy())?;
        let (checkpoint, default_base) = open_checkpoint(&cwd, true);
        let _ = usage::set_review_base(store.conn(), sess, Some(&default_base));
        let base_ckpt = default_base;
        let turn_end_git_head = real_git_head(&cwd);
        let mcp = McpServer::start_for_session(&db.to_string_lossy(), sess).ok();
        let (runner_state, runner) = register_runner(&store, db, &cwd, sess);
        Ok(Self {
            store,
            sess,
            copy_of: chorus_core::session_copy::origin(&cwd),
            read_folders: Vec::new(),
            cwd,
            user,
            forced_bridge: None,
            log_permissions: false,
            checkpoint,
            models: std::collections::HashMap::new(),
            route_preset: Default::default(),
            base_ckpt,
            turn_end_git_head,
            last_turn_guard: None,
            agent_turn_start_guard: None,
            prepared_handoff: None,
            mcp,
            memory: None,
            global_memory: None,
            runner_state,
            runner,
            lead_policy: None,
            repo_map: Default::default(),
            plan_turn: false,
            auto_asker: None,
            loop_notes: std::sync::Mutex::new(Vec::new()),
            open_intents: std::sync::Mutex::new(Vec::new()),
            cross_review: None,
            lane_confine: None,
            computer_use: false,
            claude_chrome: false,
            claude_auto_memory: false,
            memory_review_turn: false,
            hide_secret_files: true,
            project_folders: Vec::new(),
            injected_facts: std::sync::Mutex::new(Vec::new()),
            keep_agents: false,
            live_owner: crate::live::next_owner(),
            held_agent: std::sync::Mutex::new(None),
            partial_turn: std::sync::Mutex::new(None),
        })
    }

    /// Reattach to an existing session in an existing store.
    pub fn open(db: &Path, session_id: i64) -> Result<Self> {
        chorus_acp::env::repair_process_path();
        let store = Store::open(db).context("open store")?;
        let (cwd, exists): (String, bool) = store
            .conn()
            .query_row(
                "SELECT cwd, 1 FROM session WHERE id = ?1",
                [session_id],
                |r| Ok((r.get(0)?, true)),
            )
            .unwrap_or_default();
        anyhow::ensure!(exists, "no session {session_id} in {}", db.display());
        let user = actor::intern(store.conn(), "user", "human")?;
        let cwd = PathBuf::from(cwd);
        let (checkpoint, default_base) = open_checkpoint(&cwd, false);
        let stored_base = usage::review_base(store.conn(), session_id).ok().flatten();
        let base_ckpt = if let Some(stored) = stored_base {
            stored
        } else {
            let _ = usage::set_review_base(store.conn(), session_id, Some(&default_base));
            default_base
        };
        let turn_end_git_head = real_git_head(&cwd);
        let mcp = McpServer::start_for_session(&db.to_string_lossy(), session_id).ok();
        let (runner_state, runner) = register_runner(&store, db, &cwd, session_id);
        Ok(Self {
            store,
            sess: session_id,
            copy_of: chorus_core::session_copy::origin(&cwd),
            read_folders: Vec::new(),
            cwd,
            user,
            forced_bridge: None,
            log_permissions: false,
            checkpoint,
            models: std::collections::HashMap::new(),
            route_preset: Default::default(),
            base_ckpt,
            turn_end_git_head,
            last_turn_guard: None,
            agent_turn_start_guard: None,
            prepared_handoff: None,
            mcp,
            memory: None,
            global_memory: None,
            runner_state,
            runner,
            lead_policy: None,
            repo_map: Default::default(),
            plan_turn: false,
            auto_asker: None,
            loop_notes: std::sync::Mutex::new(Vec::new()),
            open_intents: std::sync::Mutex::new(Vec::new()),
            cross_review: None,
            lane_confine: None,
            computer_use: false,
            claude_chrome: false,
            claude_auto_memory: false,
            memory_review_turn: false,
            hide_secret_files: true,
            project_folders: Vec::new(),
            injected_facts: std::sync::Mutex::new(Vec::new()),
            keep_agents: false,
            live_owner: crate::live::next_owner(),
            held_agent: std::sync::Mutex::new(None),
            partial_turn: std::sync::Mutex::new(None),
        })
    }

    pub fn import_attachment(
        &self,
        name: &str,
        media_type: Option<&str>,
        bytes: &[u8],
        derived_text: Option<&str>,
        normalized_image: Option<(&str, &[u8])>,
    ) -> Result<Attachment> {
        Ok(attachments::import_staged_prepared(
            self.store.conn(),
            self.sess,
            name,
            media_type,
            bytes,
            derived_text,
            normalized_image,
        )?)
    }

    pub fn list_attachments(&self) -> Result<Vec<Attachment>> {
        Ok(attachments::list(self.store.conn(), self.sess)?)
    }

    pub fn delete_attachment(&self, id: i64) -> Result<()> {
        Ok(attachments::delete(self.store.conn(), self.sess, id)?)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Force one ACP command for every agent (tests, or a pinned install).
    pub fn with_bridge(mut self, cmd: Vec<String>) -> Self {
        if let Ok(mut s) = self.runner_state.lock() {
            s.forced_bridge = Some(cmd.clone());
        }
        self.forced_bridge = Some(cmd);
        self
    }

    /// The ACP command to spawn for `agent_name`: an explicit `spec` bridge
    /// wins, then a session-wide `forced_bridge`, else the per-name default.
    fn resolve_bridge(&self, agent_name: &str, spec: &[String]) -> Vec<String> {
        if !spec.is_empty() {
            spec.to_vec()
        } else if let Some(f) = &self.forced_bridge {
            f.clone()
        } else {
            chorus_acp::codex::bridge_for(agent_name)
        }
    }

    pub fn session_id(&self) -> i64 {
        self.sess
    }

    /// The checkpoint sha this session diffs against. The system monitor's
    /// checkpoint prune must never drop it while the session is open.
    pub fn checkpoint_base(&self) -> &str {
        &self.base_ckpt
    }

    pub fn review_base(&self) -> String {
        usage::review_base(self.store.conn(), self.sess)
            .ok()
            .flatten()
            .unwrap_or_else(|| self.base_ckpt.clone())
    }

    pub fn set_review_base(&mut self, sha: Option<&str>) -> Result<()> {
        usage::set_review_base(self.store.conn(), self.sess, sha)?;
        if let Some(s) = sha {
            self.base_ckpt = s.to_string();
        }
        Ok(())
    }

    /// Mark reviewed: snapshots the shadow repo as the new baseline.
    /// Available in git and non-git projects, never touches user's git.
    pub fn mark_reviewed(&mut self) -> Result<String> {
        let ck = self.checkpoint.as_ref().context("no shadow repo")?;
        let new_base = ck.snapshot("mark reviewed")?;
        self.set_review_base(Some(&new_base))?;
        self.turn_end_git_head = real_git_head(&self.cwd);
        Ok(new_base)
    }

    /// Check if user made a commit between turns; if so, advance baseline.
    pub fn check_user_commit(&mut self) -> Result<bool> {
        let Some(last_head) = &self.turn_end_git_head else {
            self.turn_end_git_head = real_git_head(&self.cwd);
            return Ok(false);
        };
        let current_head = real_git_head(&self.cwd);
        if let (Some(cur), true) = (&current_head, current_head.as_ref() != Some(last_head)) {
            if let Some(ck) = &self.checkpoint {
                let new_base = ck.snapshot("baseline moved by user commit")?;
                self.set_review_base(Some(&new_base))?;
                self.turn_end_git_head = Some(cur.clone());
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn resolve_scope_base(&self, scope: &str) -> String {
        match scope.trim().to_lowercase().as_str() {
            "latest_turn" | "latest-turn" | "turn" | "latestturn" => self
                .last_turn_guard
                .clone()
                .unwrap_or_else(|| self.review_base()),
            "current_agent" | "current-agent" | "agent" | "currentagent" => self
                .agent_turn_start_guard
                .clone()
                .unwrap_or_else(|| self.review_base()),
            _ => self.review_base(),
        }
    }

    /// The workspace diff since the session's review baseline or scope.
    pub fn working_diff(&self) -> String {
        self.working_diff_scoped("session", false)
    }

    pub fn working_diff_scoped(&self, scope: &str, include_projected: bool) -> String {
        let base = self.resolve_scope_base(scope);
        self.checkpoint
            .as_ref()
            .and_then(|ck| ck.diff_since_user_opts(&base, include_projected).ok())
            .unwrap_or_default()
    }

    pub fn diff_stats(
        &self,
        scope: &str,
        include_projected: bool,
    ) -> Result<chorus_core::checkpoint::DiffSummaryReport> {
        let base = self.resolve_scope_base(scope);
        let ck = self.checkpoint.as_ref().context("no shadow repo")?;
        Ok(ck.diff_file_stats(&base, include_projected)?)
    }

    pub fn file_diff(&self, scope: &str, path: &str) -> Result<String> {
        let base = self.resolve_scope_base(scope);
        let ck = self.checkpoint.as_ref().context("no shadow repo")?;
        Ok(ck.file_diff(&base, path)?)
    }

    /// Undo anything the agent changed in the workspace during a turn that
    /// promised no unapproved writes, and say so: a read-only policy, or
    /// (`refused`) a person who pressed Deny.
    ///
    /// This catches writes *inside* the workspace. It cannot catch writes
    /// outside it, or anything else a shell command did — an agent that
    /// ignores the mode can still reach the rest of the machine, and no part of
    /// Chorus can stop it today. That gap is the reason the design calls for a
    /// real Seatbelt profile; until then the flag's help says what it covers.
    fn revert_if_touched(&self, agent_name: &str, base: &str, refused: bool) -> Result<()> {
        let Some(ck) = self.checkpoint.as_ref() else {
            return Ok(());
        };
        let diff = ck.diff_since(base).unwrap_or_default();
        if diff.trim().is_empty() {
            return Ok(());
        }
        let files: Vec<String> = diff
            .lines()
            .filter_map(|l| l.strip_prefix("+++ b/"))
            .map(str::to_string)
            .collect();
        // Agent files the projector writes are ours, not the agent's. With
        // orchestra children sharing the tree, a sibling's projection lands
        // in the middle of this turn; blaming the agent for it failed the
        // turn (and the read-only Seatbelt profile already stops the agent
        // itself from writing them).
        if !files.is_empty() && files.iter().all(|f| is_projected_file(f)) {
            return Ok(());
        }
        ck.restore(base)?;
        if refused {
            return Err(anyhow::Error::new(RefusedEdits(format!(
                "คุณกดไม่อนุญาต จึงย้อนไฟล์ที่ {agent_name} แก้ในเทิร์นนี้ให้แล้ว ({} ไฟล์: {})",
                files.len(),
                files.join(", "),
            ))));
        }
        anyhow::bail!(
            "{agent_name} แก้ไฟล์ทั้งที่สั่ง --read-only — ย้อนกลับให้แล้ว ({} ไฟล์: {})
               bridge ของ agent ตัวนี้ไม่เคารพโหมด — ไฟล์นอก workspace เราย้อนกลับให้ไม่ได้",
            files.len(),
            files.join(", "),
        )
    }

    /// Take a manual checkpoint of the current tree. Returns the new sha.
    pub fn snapshot(&self, message: &str) -> Result<String> {
        let ck = self
            .checkpoint
            .as_ref()
            .context("no shadow repo for this workspace")?;
        Ok(ck.snapshot(message)?)
    }

    /// The connection facts and proposals are read from and written to.
    fn mem_store(&self) -> &Store {
        self.memory.as_ref().unwrap_or(&self.store)
    }

    /// Dedicated user store. Never promote legacy scope-0 rows or project
    /// proposals into this database. It is deliberately absent from projection.
    pub fn set_global_memory(&mut self, path: &Path) -> Result<()> {
        self.global_memory = Some(Store::open(path)?);
        Ok(())
    }

    pub fn memory_center(
        &self,
        global: bool,
        action: chorus_core::memory_center::Action,
    ) -> Result<chorus_core::memory_center::Change> {
        let (store, scope) = if global {
            (self.global_memory.as_ref().context("เปิดความจำกลางไม่ได้")?, 0)
        } else {
            (self.mem_store(), 1)
        };
        Ok(chorus_core::memory_center::apply(store.conn(), scope, action)?)
    }

    fn global_facts(&self, query: &str) -> Result<Vec<memory::Fact>> {
        let Some(store) = &self.global_memory else { return Ok(Vec::new()) };
        // Personal preferences often share no words with the task. Fill any
        // remaining slots with recent defaults, without touching hit counters.
        let mut facts: Vec<_> = memory::ranked_with(store.conn(), 0, query, 6, None)?
            .into_iter().map(|(fact, _)| fact).collect();
        if facts.len() < 6 && !query.is_empty() {
            for (fact, _) in memory::ranked_with(store.conn(), 0, "", 6, None)? {
                if !facts.iter().any(|f| f.id == fact.id) {
                    facts.push(fact);
                }
                if facts.len() == 6 { break; }
            }
        }
        Ok(facts)
    }

    fn with_global_memory(&self, prompt: String) -> Result<String> {
        let facts = self.global_facts(&prompt)?;
        if facts.is_empty() { return Ok(prompt); }
        Ok(format!("Personal preferences (project rules and the current request take precedence):\n{}\n\n{prompt}", memory::render(&facts)))
    }

    /// Share memory with the rest of a project: facts and the approve queue
    /// move to `path` (created on first use), and the MCP `memory_propose`
    /// tool writes there too. This folder's existing facts are copied in once,
    /// so attaching a folder to a project never loses what it remembered.
    pub fn set_memory_db(&mut self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).context("create project memory dir")?;
        }
        let shared = Store::open(path).context("open project memory")?;
        // Every scope this folder's reader can see (project, global, legacy
        // session rows) moves along under its own scope.
        for f in memory::top(self.store.conn(), 1, 1000)? {
            if !chorus_core::memory_center::archived(shared.conn(), f.scope, &f.text)? {
                memory::add(shared.conn(), f.scope, &f.text)?;
            }
        }
        // Only where facts go changes. Starting a server on the memory store
        // instead took every session tool (ask, secrets, orchestra, computer
        // use) away from agents in any project.
        if let Some(mcp) = &self.mcp {
            mcp.set_memory_db(&path.to_string_lossy());
        }
        self.memory = Some(shared);
        Ok(())
    }

    /// The memory inspector's view: rendered project-scope facts, and the
    /// pending proposal queue as `(id, scope, text)`.
    pub fn memory_state(&self) -> Result<MemoryState> {
        let c = self.mem_store().conn();
        let facts = memory::top(c, 1, 100)?
            .iter()
            .map(|f| f.text.clone())
            .collect();
        let pending = memory::pending(c)?
            .into_iter()
            .map(|p| (p.id, p.scope, p.text))
            .collect();
        Ok((facts, pending))
    }

    /// The approve queue with what each entry is (fact, lesson, retirement),
    /// what it replaces and the evidence it came from — `memory_state`'s
    /// `(id, scope, text)` tuples keep their shape for older callers.
    pub fn memory_proposals(&self) -> Result<Vec<memory::Proposal>> {
        Ok(memory::pending(self.mem_store().conn())?)
    }

    /// Approve or reject a queued proposal.
    pub fn review_proposal(&self, id: i64, approve: bool) -> Result<()> {
        let c = self.mem_store().conn();
        if approve {
            memory::approve_with(c, id, chorus_core::embedding::from_env().as_deref())?;
        } else {
            memory::reject(c, id)?;
        }
        Ok(())
    }

    /// Reject a selection of hunks: reverse-apply `patch` (which contains
    /// only the hunks the user rejected) to the workspace.
    pub fn reject_hunks(&self, patch: &str) -> Result<()> {
        let ck = self
            .checkpoint
            .as_ref()
            .context("no shadow repo for this workspace")?;
        let _folder = crate::turns::hold(&self.store_key(), self.sess, &[&self.cwd])?;
        ck.apply_reverse(patch).context("เอาส่วนนี้ออกไม่ได้ ไฟล์อาจเปลี่ยนไปแล้ว")?;
        // Leave a trace in the ledger: the next agent should know the user threw
        // this away, and the lesson pass learns from it.
        let files = chorus_core::lessons::patch_files(patch);
        if !files.is_empty() {
            let note = format!("{}{}", chorus_core::lessons::REJECTED_PREFIX, files.join(", "));
            ledger::append(
                self.store.conn(),
                &NewEvent::new(self.sess, EventKind::Decision, self.user, mask_secrets(&note)),
            )?;
        }
        Ok(())
    }

    /// Roll the workspace back to `sha` (or the session base when empty).
    /// Destructive — the caller confirms with the user first.
    pub fn restore_to(&self, sha: &str) -> Result<()> {
        let ck = self
            .checkpoint
            .as_ref()
            .context("no shadow repo for this workspace")?;
        let target = if sha.trim().is_empty() {
            self.base_ckpt.as_str()
        } else {
            sha.trim()
        };
        anyhow::ensure!(!target.is_empty(), "no checkpoint to restore to");
        let _folder = crate::turns::hold(&self.store_key(), self.sess, &[&self.cwd])?;
        ck.restore(target).context("ย้อนไฟล์ไม่สำเร็จ")?;
        // Nothing in the ledger says the files went back, so an agent that
        // remembers them must not go on from what it remembers.
        crate::live::forget(&self.store_key(), self.sess);
        Ok(())
    }

    /// Run one user turn against `agent_name`, persisting the user message
    /// and every structured thing the agent does back into the ledger.
    ///
    /// When the session already has history, that history is assembled from
    /// the ledger (never from a provider's own session) and prepended to the
    /// prompt — only `user_text` is stored as the new event.
    pub fn run_turn(
        &mut self,
        agent_name: &str,
        provider: &str,
        user_text: &str,
        policy: Policy,
    ) -> Result<TurnReport> {
        self.run_turn_with_attachments(agent_name, provider, user_text, policy, &[])
    }

    /// Submit a user turn with staged session attachments, preserving the
    /// text-only entry point for existing callers.
    pub fn run_turn_with_attachments(
        &mut self,
        agent_name: &str,
        provider: &str,
        user_text: &str,
        policy: Policy,
        attachment_ids: &[i64],
    ) -> Result<TurnReport> {
        let _turn = self.begin_turn(!policy.restrictive())?;
        let masked = mask_secrets(user_text);
        let user_text = masked.as_str();
        if let Ok(mut s) = self.runner_state.lock() {
            s.parent_policy = self.lead_policy.unwrap_or(policy);
        }
        self.answering(agent_name);
        let _computer = computer::turn(self.store.conn(), self.sess, self.computer_access(policy));
        let _browser = chorus_core::browser::turn(self.store.conn(), self.sess, self.browser_access(policy));
        self.check_user_commit().ok();
        let guard = self.snapshot("turn guard").ok();
        self.last_turn_guard = guard.clone();
        if self.agent_turn_start_guard.is_none() {
            self.agent_turn_start_guard = guard;
        }

        let agent_actor = actor::intern(self.store.conn(), agent_name, provider)?;
        let has_history = !ledger::history(self.store.conn(), self.sess, 1)?.is_empty();

        // Assemble history from the ledger *before* adding this turn, so the
        // new instruction isn't also fed back as the last thing said.
        let prompt = if self.memory_review_turn {
            user_text.to_string()
        } else if has_history {
            let ctx = self.assemble_context_for(120_000, Some(user_text))?;
            format!(
                "{ctx}\n\n---\nThat is the session so far, reconstructed from the shared \
                 ledger. Continue from here.\n\nNew instruction:\n{user_text}"
            )
        } else {
            self.with_global_memory(self.first_turn_prompt(user_text))?
        };

        // A handoff prepared for exactly this agent rides with this message:
        // the Handoff event first (so the thread draws the divider), the brief
        // ahead of the instruction (first message carries the handoff).
        let mut prompt = prompt;
        let mut new = NewText {
            instruction: user_text.to_string(),
            brief: None,
            known_to: self.head_seq(),
        };
        if let Some((to, brief)) = self.prepared_handoff.take() {
            let base = |n: &str| n.split('@').next().unwrap_or(n).to_string();
            if base(&to) == base(agent_name) {
                let seq = ledger::append(
                    self.store.conn(),
                    &NewEvent::new(self.sess, EventKind::Handoff, agent_actor, brief.to_json()),
                )?;
                self.announce(seq);
                let brief = brief.render_markdown();
                prompt = format!("{brief}\n\n---\n{prompt}");
                new.brief = Some(brief);
            }
        }

        let event = NewEvent::new(self.sess, EventKind::Msg, self.user, user_text);
        let user_seq = if attachment_ids.is_empty() {
            ledger::append(self.store.conn(), &event)?
        } else {
            attachments::link_to_event(self.store.conn_mut(), self.sess, &event, attachment_ids)?
        };
        self.announce(user_seq);
        self.mark_rewind_point(user_seq, user_text);
        let bridge = self.resolve_bridge(agent_name, &[]);
        let text = TurnText { full: &prompt, new: Some(&new) };
        let outcome = self.one_turn(agent_name, &bridge, text, policy, attachment_ids);
        let (outcome, agent_seqs) = self.settle(outcome, agent_actor, user_seq)?;
        self.turn_end_git_head = real_git_head(&self.cwd);

        Ok(TurnReport {
            user_seq,
            agent_seqs,
            message: mask_secrets(&outcome.message),
            context_used: outcome.context_used,
            context_window: outcome.context_window,
            stop_reason: outcome.stop_reason,
        })
    }

    /// Hand the live session to another agent. Runs the five-step pipeline:
    /// Freeze (the caller has already stopped the outgoing agent), Repack /
    /// Brief (here), Verify (the incoming agent echoes back its
    /// understanding), Resume (it answers `first_task`, or just the brief).
    ///
    /// A `Handoff` event is written first, so the ledger records the switch
    /// even if the incoming agent never answers.
    #[allow(clippy::too_many_arguments)]
    pub fn handoff(
        &mut self,
        to: &str,
        to_provider: &str,
        reason: HandoffReason,
        goal: &str,
        done: Vec<String>,
        pending: Vec<String>,
        constraints: Vec<String>,
        diff: String,
        policy: Policy,
    ) -> Result<HandoffResult> {
        let _turn = self.begin_turn(!policy.restrictive())?;
        let (brief, from) = self.brief_for(to, reason, goal, done, pending, constraints, diff)?;

        let c = self.store.conn();
        let to_actor = actor::intern(c, to, to_provider)?;
        let handoff_seq = ledger::append(
            c,
            &NewEvent::new(self.sess, EventKind::Handoff, to_actor, brief.to_json()),
        )?;
        self.announce(handoff_seq);
        self.answering(to);

        // Verify + Resume: the incoming agent's first turn is the brief.
        let bridge = self.resolve_bridge(to, &[]);
        let prompt = self.with_global_memory(brief.render_markdown())?;
        let outcome = self
            .one_turn(to, &bridge, TurnText { full: &prompt, new: None }, policy, &[])
            .inspect_err(|_| self.keep_partial(to_actor, handoff_seq))?;
        let agent_seqs = self.persist_outcome(&outcome, to_actor, handoff_seq)?;

        Ok(HandoffResult {
            handoff_seq,
            from,
            to: to.to_string(),
            brief,
            echo_back: outcome.message,
            agent_seqs,
            stop_reason: outcome.stop_reason,
        })
    }

    /// The brief a handoff to `to` would carry, and the agent it is from.
    /// Pure of ledger writes: [`Self::handoff`] stores and sends it, the
    /// context inspector only previews it — one builder so the preview cannot
    /// drift from what is really sent.
    #[allow(clippy::too_many_arguments)]
    fn brief_for(
        &self,
        to: &str,
        reason: HandoffReason,
        goal: &str,
        done: Vec<String>,
        pending: Vec<String>,
        constraints: Vec<String>,
        diff: String,
    ) -> Result<(Brief, String)> {
        let from = self.last_agent().unwrap_or_else(|| "unknown".into());
        let events = self.transcript()?;
        let at = events.last().map(|(e, _)| e.t).unwrap_or(0);

        // Fill the diff from the shadow repo when the caller didn't supply one.
        let diff = if diff.trim().is_empty() {
            self.checkpoint
                .as_ref()
                .and_then(|ck| ck.diff_since_user(&self.base_ckpt).ok())
                .unwrap_or_default()
        } else {
            diff
        };

        // The last turn changed tests together with code: tell the next agent
        // to look. Read from the shadow repo, so it sees shell edits too.
        let mut pending = pending;
        let turn_base = self.last_turn_guard.as_deref().unwrap_or(&self.base_ckpt);
        if let Some(note) = self
            .checkpoint
            .as_ref()
            .and_then(|ck| ck.files_since(turn_base).ok())
            .and_then(|files| chorus_core::handoff::tests_with_code_note(&files))
        {
            if !pending.contains(&note) {
                pending.push(note);
            }
        }

        for note in chorus_core::handoff::half_done_notes(&events) {
            if !pending.contains(&note) {
                pending.push(note);
            }
        }

        let brief = Brief::build(BriefInput {
            goal: goal.to_string(),
            done,
            pending,
            constraints,
            events: &events,
            diff,
            handoff: HandoffMeta {
                from: from.clone(),
                to: to.to_string(),
                reason,
                at,
            },
        });
        Ok((brief, from))
    }

    /// Build the handoff to `to` now and hold it for the next turn to that
    /// agent. Returns what it will carry. Pure of ledger writes and model
    /// calls (the brief comes from the ledger by rules).
    pub fn prepare_handoff(&mut self, to: &str) -> Result<Brief> {
        let ts = self.task_state()?;
        let (brief, _) = self.brief_for(
            to,
            HandoffReason::Manual,
            &ts.goal,
            ts.done,
            ts.pending,
            ts.constraints,
            String::new(),
        )?;
        self.prepared_handoff = Some((to.to_string(), brief.clone()));
        Ok(brief)
    }

    /// Drop a prepared handoff (the user switched back).
    pub fn cancel_prepared_handoff(&mut self) {
        self.prepared_handoff = None;
    }

    /// The first message `to` would get if the user pressed hand-off now —
    /// the Verify brief, exactly as [`Self::handoff_auto`] would send it —
    /// without writing a `Handoff` event or starting a turn.
    pub fn handoff_preview(&self, to: &str) -> Result<(String, String)> {
        let ts = self.task_state()?;
        let (brief, from) = self.brief_for(
            to,
            HandoffReason::Manual,
            &ts.goal,
            ts.done,
            ts.pending,
            ts.constraints,
            String::new(),
        )?;
        Ok((from, brief.render_markdown()))
    }

    /// Compare mode (design §7): fork the session once per agent, run the
    /// same prompt on each fork, and hand back what each produced so the UI
    /// can diff them. The forks are real ledger branches (one row each, no
    /// history copy) — the user can later resume whichever they prefer.
    pub fn compare(
        &mut self,
        agents: &[AgentSpec],
        prompt: &str,
        policy: Policy,
    ) -> Result<Vec<CompareBranch>> {
        let lanes: Vec<Lane> = agents.iter().cloned().map(Lane::single).collect();
        Ok(self
            .compare_with(&lanes, prompt, policy, &CompareOptions::default())?
            .branches)
    }

    /// A private worktree for one compare branch and the directory inside it
    /// that corresponds to this session's folder. `None` when the folder is
    /// not in a git repo or the worktree could not be made.
    fn compare_worktree(&self, agent: &str) -> Option<(chorus_core::worktrees::WorktreeInfo, PathBuf)> {
        let git = |args: &[&str]| -> Option<String> {
            let o = std::process::Command::new("git").args(args).current_dir(&self.cwd).output().ok()?;
            o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let top = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?);
        // `HEAD` must exist to branch from it.
        git(&["rev-parse", "--verify", "--quiet", "HEAD"])?;
        let prefix = git(&["rev-parse", "--show-prefix"]).unwrap_or_default();
        let role: String = format!("compare-{}", agent.to_lowercase())
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(64)
            .collect();
        let wt = chorus_core::worktrees::create_compare_worktree(
            &top,
            &role,
            &chorus_core::worktrees::default_worktrees_dir(),
        )
        .ok()?;
        let cwd = PathBuf::from(&wt.path).join(prefix);
        Some((wt, cwd))
    }

    /// Run a turn against a relay chain: try the first agent; on a transient,
    /// agent-specific failure (rate limit, quota, context window) hand off to
    /// the next and let it carry on. A real error is not routed around — it
    /// propagates. `handoffs` records every switch it took.
    pub fn run_relay(
        &mut self,
        chain: &[AgentSpec],
        user_text: &str,
        policy: Policy,
    ) -> Result<RelayReport> {
        self.run_relay_with_attachments(chain, user_text, policy, &[])
    }

    /// Plan mode: one relay turn under `Policy::ReadOnly` whose prompt asks
    /// for a plan instead of changes. The user approves it by sending
    /// [`PLAN_APPROVED_PROMPT`] with their usual permission.
    pub fn run_plan_with_attachments(
        &mut self,
        chain: &[AgentSpec],
        user_text: &str,
        attachment_ids: &[i64],
    ) -> Result<RelayReport> {
        self.plan_turn = true;
        let r = self.run_relay_with_attachments(chain, user_text, Policy::ReadOnly, attachment_ids);
        self.plan_turn = false;
        r
    }

    /// The app's normal turn: the agent works without a permission level to
    /// pick, whatever it does ask goes to `ask`, and the chain takes over when
    /// a provider hits its limit. Same path as every relay turn, so prepared
    /// handoffs, children and failover all apply.
    pub fn run_auto(
        &mut self,
        chain: &[AgentSpec],
        user_text: &str,
        attachment_ids: &[i64],
        ask: AutoAsker,
    ) -> Result<RelayReport> {
        self.auto_asker = Some(ask);
        let r = self.run_relay_with_attachments(chain, user_text, Policy::AllowAll, attachment_ids);
        self.auto_asker = None;
        r
    }

    /// Produce a chat reply for human review without exposing Chorus write
    /// tools or enabling provider auto-memory during the turn.
    pub fn run_memory_review(&mut self, agent: &AgentSpec, prompt: &str) -> Result<TurnReport> {
        self.run_memory_team(agent, prompt, &[])
    }

    pub fn run_memory_team(&mut self, agent: &AgentSpec, prompt: &str, workers: &[String]) -> Result<TurnReport> {
        let _turn = self.begin_turn(false)?;
        let mcp = self.mcp.take();
        let was_memory_review = std::mem::replace(&mut self.memory_review_turn, true);
        let computer = std::mem::replace(&mut self.computer_use, false);
        let auto_memory = std::mem::replace(&mut self.claude_auto_memory, false);
        chorus_acp::reset_cancel();
        let result = self.collect_memory_team(agent, prompt, workers).and_then(|merged| {
            self.run_turn(&agent.name, &agent.provider, &merged, Policy::ReadOnly)
        });
        self.claude_auto_memory = auto_memory;
        self.computer_use = computer;
        self.memory_review_turn = was_memory_review;
        self.mcp = mcp;
        result
    }

    pub fn run_relay_with_attachments(
        &mut self,
        chain: &[AgentSpec],
        user_text: &str,
        policy: Policy,
        attachment_ids: &[i64],
    ) -> Result<RelayReport> {
        let first = chain.first().context("relay chain is empty")?;
        chorus_acp::reset_cancel();
        let _turn = self.begin_turn(!policy.restrictive())?;
        let saved_bridge = self.forced_bridge.clone();
        self.forced_bridge = Some(self.resolve_bridge(&first.name, &first.bridge));

        let mut handoffs = Vec::new();

        let result: Result<RelayReport> = match self.run_turn_with_attachments(
            &first.name,
            &first.provider,
            user_text,
            policy,
            attachment_ids,
        ) {
            Ok(turn) if !is_transient_stop(&turn.stop_reason) && !refused(&turn.message) => {
                crate::limits::clear(&first.name);
                Ok(RelayReport {
                    answered_by: first.name.clone(),
                    turn,
                    handoffs,
                })
            }
            Ok(turn) => {
                // Answered but stopped short, or "answered" with its provider
                // refusing the model — relay from here.
                let reason = if refused(&turn.message) {
                    HandoffReason::Failover
                } else {
                    HandoffReason::ContextExhausted
                };
                match self.relay_rest(
                    &chain[1..],
                    &saved_bridge,
                    user_text,
                    policy,
                    &first.name,
                    reason,
                    &mut handoffs,
                ) {
                    Ok(Some(r)) => Ok(r),
                    Ok(None) => Ok(RelayReport {
                        answered_by: first.name.clone(),
                        turn,
                        handoffs,
                    }),
                    Err(e) => Err(e),
                }
            }
            // The person refused, and the edits are gone. Not a failure to
            // record, and not one another agent should try again.
            Err(e) if e.downcast_ref::<RefusedEdits>().is_some() => Err(e),
            Err(e) if e.downcast_ref::<LoopStopped>().is_some() => {
                // Chorus cut the turn off for repeating one call. Not a
                // provider failure either: the next agent would loop too.
                Err(e)
            }
            Err(_) if chorus_acp::was_cancelled() => {
                // The user pressed Stop. Not a provider failure — failing
                // over would just start the same turn on another agent.
                Err(anyhow::anyhow!(crate::turns::STOPPED))
            }
            Err(e) => {
                // `{e:#}` flattens anyhow's context chain so the classifier
                // sees the underlying "…rate limit…" message.
                let msg = format!("{e:#}");
                if matches!(
                    HandoffReason::from_failure(&msg),
                    Some(HandoffReason::RateLimit | HandoffReason::QuotaExhausted)
                ) {
                    crate::limits::record_hit(&first.name, &msg);
                }
                if crate::limits::is_auth_failure(&msg) {
                    crate::limits::record_auth_failure(&first.name);
                } else if HandoffReason::from_failure(&msg).is_none() {
                    crate::limits::record_unclassified_failure(&first.name, &msg);
                }
                match HandoffReason::from_failure(&msg) {
                    None => Err(e).with_context(|| first.name.clone()),
                    Some(reason) => match self.relay_rest(
                        &chain[1..],
                        &saved_bridge,
                        user_text,
                        policy,
                        &first.name,
                        reason,
                        &mut handoffs,
                    ) {
                        Ok(Some(r)) => Ok(r),
                        Ok(None) => Err(e).context("relay chain exhausted"),
                        Err(e2) => Err(e2),
                    },
                }
            }
        };

        self.forced_bridge = saved_bridge;
        if let Ok(r) = &result {
            let by = r.answered_by.clone();
            let provider = chain
                .iter()
                .find(|s| s.name == by)
                .map(|s| s.provider.clone())
                .unwrap_or_default();
            // Optional second pair of eyes from another provider (R6a).
            let _ = self.review_after_turn(&by, &provider, user_text);
        }
        result
    }

    /// Try each remaining link via a handoff. `Ok(Some)` on the first that
    /// answers cleanly, `Ok(None)` if the whole tail is exhausted.
    #[allow(clippy::too_many_arguments)]
    fn relay_rest(
        &mut self,
        rest: &[AgentSpec],
        test_bridge: &Option<Vec<String>>,
        user_text: &str,
        policy: Policy,
        from: &str,
        reason: HandoffReason,
        handoffs: &mut Vec<(String, String, HandoffReason)>,
    ) -> Result<Option<RelayReport>> {
        let mut from = from.to_string();
        let mut reason = reason;
        for spec in rest {
            // Resolve independently of the previous link: an explicit spec
            // bridge, then the session's test bridge, then the per-name one.
            self.forced_bridge = Some(if !spec.bridge.is_empty() {
                spec.bridge.clone()
            } else if let Some(t) = test_bridge {
                t.clone()
            } else {
                chorus_acp::codex::bridge_for(&spec.name)
            });
            handoffs.push((from.clone(), spec.name.clone(), reason));

            // The incoming agent must inherit the *session's* objective, not
            // the sentence that happened to be in flight when the outgoing one
            // fell over. Getting this wrong is subtle and expensive: the relay
            // still "works", but the new agent optimises for the wrong thing.
            let ts = self.task_state().unwrap_or_default();
            let goal = if ts.goal.trim().is_empty() {
                user_text.to_string()
            } else {
                ts.goal.clone()
            };
            let mut pending = ts.pending.clone();
            // On the first turn the instruction *is* the goal, and repeating it
            // under `pending` spends the never-trimmed tier saying the same
            // sentence twice — which also reads, to the receiving agent, as two
            // separate things to do.
            if user_text.trim() != goal.trim() {
                push_unique(&mut pending, user_text);
            }

            let h = self.handoff(
                &spec.name,
                &spec.provider,
                reason,
                &goal,
                ts.done.clone(),
                pending,
                ts.constraints.clone(),
                String::new(),
                policy,
            );
            match h {
                Ok(hr) if !is_transient_stop(&hr.stop_reason) && !refused(&hr.echo_back) => {
                    crate::limits::clear(&spec.name);
                    let turn = TurnReport {
                        user_seq: hr.handoff_seq,
                        agent_seqs: hr.agent_seqs,
                        message: hr.echo_back,
                        context_used: None,
                        context_window: None,
                        stop_reason: hr.stop_reason,
                    };
                    return Ok(Some(RelayReport {
                        answered_by: spec.name.clone(),
                        turn,
                        handoffs: std::mem::take(handoffs),
                    }));
                }
                Ok(hr) => {
                    reason = if refused(&hr.echo_back) {
                        HandoffReason::Failover
                    } else {
                        HandoffReason::ContextExhausted
                    };
                    from = spec.name.clone();
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    reason = HandoffReason::from_failure(&msg).unwrap_or(HandoffReason::Failover);
                    if matches!(
                        reason,
                        HandoffReason::RateLimit | HandoffReason::QuotaExhausted
                    ) {
                        crate::limits::record_hit(&spec.name, &msg);
                    }
                    if crate::limits::is_auth_failure(&msg) {
                        crate::limits::record_auth_failure(&spec.name);
                    }
                    from = spec.name.clone();
                }
            }
        }
        Ok(None)
    }

    /// The last usage this session reported (`session_usage`), so a reopened
    /// session's context meter starts where it left off instead of empty.
    pub fn usage(&self) -> Result<Option<usage::SessionUsage>> {
        Ok(usage::last_known(self.store.conn(), self.sess)?)
    }

    /// Rebuild the hot context from the ledger, sized to `budget` tokens.
    /// This is the "session is the app's" invariant in practice: history for
    /// the next turn comes from here, never from a provider's session state.
    /// What the session is for, what is already settled, and what is still
    /// open. This is the `TaskState` tier — 5% of the window and never
    /// trimmed — so it must not be empty on a session that has said anything.
    ///
    /// Nothing here is invented: the goal is the first thing the human asked
    /// for, `pending`/`constraints` come from the most recent handoff brief,
    /// and `done` is decisions plus the *stored* L2 gists of recent agent
    /// turns. No summariser runs on this path.
    /// The latest user message and the agent reply after it, for the
    /// next-message hint (`chorus_core::suggest`). Empty agent text = nothing
    /// to follow up on yet. A ledger read only — cheap enough for the turn
    /// queue; the model call happens elsewhere.
    pub fn last_exchange(&self) -> Result<(String, String)> {
        let c = self.store.conn();
        let events = ledger::history(c, self.sess, 200)?;
        let mut agent = String::new();
        for e in events.iter().rev() {
            if e.kind != EventKind::Msg {
                continue;
            }
            if e.actor == self.user {
                return Ok((ledger::body(c, e)?, agent));
            }
            if agent.is_empty() {
                agent = ledger::body(c, e)?;
            }
        }
        Ok((String::new(), agent))
    }

    /// The prompt for the first turn of a session with no history: the raw
    /// instruction, preceded by this project's earlier sessions when there are
    /// any. Without it a brand-new session starts blind to the work before it.
    /// Read-only and not written to the ledger.
    fn first_turn_prompt(&self, user_text: &str) -> String {
        let prev = chorus_core::history::previous_sessions(self.store.conn(), self.sess, 3)
            .unwrap_or_default();
        // What used to reach a first turn only through CLAUDE.md / AGENTS.md
        // in the user's repo (see `project_memory`).
        let mut head = String::new();
        if !memory_files_enabled() {
            let project = std::fs::read_to_string(self.project_dir().join(".chorus/project.md"))
                .unwrap_or_default();
            if !project.trim().is_empty() {
                head.push_str("project:\n");
                head.push_str(project.trim());
                head.push_str("\n\n");
            }
            let facts = memory::top(self.mem_store().conn(), 1, 24)
                .map(|f| memory::render(&f))
                .unwrap_or_default();
            if !facts.trim().is_empty() {
                head.push_str("memory:\n");
                head.push_str(facts.trim());
                head.push_str("\n\n");
            }
        }
        if prev.is_empty() {
            if head.is_empty() {
                return user_text.to_string();
            }
            return format!("{head}---\nNew instruction:\n{user_text}");
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        format!(
            "{head}{}\n---\nThe lines above are earlier sessions of this project, from the shared \
             ledger. Search them with chorus_search_history if relevant.\n\nNew instruction:\n{user_text}",
            chorus_core::history::render_previous(&prev, now)
        )
    }

    /// `task_state()` rendered, plus a few lines about this project's earlier
    /// sessions so a fresh session does not start from nothing. Read-only
    /// (ledger + stored `summary` rows), and kept out of `task_state()` itself
    /// so the handoff brief and the projected agent files don't carry it.
    fn task_state_with_previous(&self) -> Result<String> {
        let mut text = self.task_state()?.render();
        let prev = chorus_core::history::previous_sessions(self.store.conn(), self.sess, 3)
            .unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        text.push_str(&chorus_core::history::render_previous(&prev, now));
        Ok(text)
    }

    pub fn task_state(&self) -> Result<TaskState> {
        let c = self.store.conn();
        let events = ledger::history(c, self.sess, 400)?;
        let mut ts = TaskState::default();

        // The goal is what the person asked for *last*, not first: after
        // "list the files" and then "now add a README", an agent taking over
        // must be told about the README. A bare "ok" / "ต่อ" / plan approval
        // is not a new goal, so it falls through to the message before it.
        // The first message stays as one line of context when it differs.
        let asks: Vec<String> = events
            .iter()
            .filter(|e| e.kind == EventKind::Msg && e.actor == self.user)
            .filter_map(|e| ledger::body(c, e).ok())
            .collect();
        // A Chorus child's user messages after the lead's are its own role
        // preamble and task, not the person's: there the person's goal is
        // still the lead's first message (the child's own task is set below).
        let child = is_chorus_child(&self.store, self.sess);
        let latest = if child {
            asks.first()
        } else {
            asks.iter().rev().find(|b| is_goal_text(b)).or(asks.last())
        };
        if let Some(latest) = latest {
            ts.goal = clip(latest, 240);
            if let Some(first) = asks.first().filter(|f| !child && *f != latest && is_goal_text(f)) {
                ts.goal = format!("{}\n(เริ่มจาก: {})", ts.goal, clip(first, 160));
            }
        }
        // A Chorus child's own goal is what its lead asked of it; the
        // inherited first user message is the lead's, kept as one context line.
        if child {
            let own: Option<String> = c
                .query_row(
                    "SELECT task FROM subagent WHERE child_sess = ?1 AND kind = 'chorus'",
                    [self.sess],
                    |r| r.get(0),
                )
                .ok();
            if let Some(task) = own {
                let mine = chorus_core::agent_control::task_text(&task).trim();
                if !mine.is_empty() {
                    ts.goal = if ts.goal.trim().is_empty() {
                        clip(mine, 240)
                    } else {
                        format!("{}\n(lead goal: {})", clip(mine, 240), clip(&ts.goal, 160))
                    };
                }
            }
        }

        // The last handoff brief is the only place a human states what is
        // still pending, so it wins over anything we could infer.
        if let Some(e) = events.iter().rev().find(|e| e.kind == EventKind::Handoff) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&ledger::body(c, e)?) {
                if ts.goal.trim().is_empty() {
                    ts.goal = v["goal"].as_str().unwrap_or_default().to_string();
                }
                ts.pending = str_list(&v, "pending");
                ts.constraints = str_list(&v, "constraints");
            }
        }

        for e in &events {
            if e.kind == EventKind::Decision {
                let body = ledger::body(c, e)?;
                if chorus_core::journal::is_marker(&body) {
                    continue;
                }
                push_unique(&mut ts.done, body.trim());
            }
        }
        // `done` carries only what actually happened: decisions someone
        // recorded, and the files that changed. Agent chatter ("looking at
        // that file for you") is not an accomplishment — summarising prose
        // into this field is how a brief quietly fills with noise, and the
        // receiving agent then treats filler as settled fact.
        //
        // The file list comes from the workspace, not from `Diff` events.
        // Diff events only exist when the *client* performed the write, and
        // the agents that matter here do not write that way: Codex shells out.
        // Measured on a real two-provider session — Codex created a file and
        // the ledger recorded zero Diff events, so a brief built from them
        // told the next agent nothing had been touched. The shadow repo sees
        // the file either way.
        let touched: Vec<String> = self
            .checkpoint
            .as_ref()
            .and_then(|ck| ck.files_since(&self.base_ckpt).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|f| !projector::AgentFile::is_projected(f))
            .collect();
        if !touched.is_empty() {
            let shown: Vec<&str> = touched.iter().take(6).map(String::as_str).collect();
            let more = touched.len().saturating_sub(shown.len());
            let line = if more > 0 {
                format!(
                    "edited {}: {} (+{more} more)",
                    touched.len(),
                    shown.join(", ")
                )
            } else {
                format!("edited {}: {}", touched.len(), shown.join(", "))
            };
            push_unique(&mut ts.done, &line);
        }
        Ok(ts)
    }

    /// Fill in the rungs this session is missing (storage spec: the warm
    /// tier). Deliberately *not* called from `run_turn` — this is where the
    /// summariser is allowed to be slow, so `assemble_context` never is.
    /// `limit` bounds one pass; call it again to catch up a long session.
    /// How long one background compaction pass may take before it stops and
    /// leaves the rest for the next one. Three seconds is chosen from the
    /// other side of the problem: this pass shares the engine's serial queue
    /// with turns, so it is also the longest a user's next message can be made
    /// to wait. With the extractive summariser a pass never gets close; with a
    /// local model 40 events could otherwise run for minutes.
    fn compact_budget() -> std::time::Duration {
        let ms = std::env::var("CHORUS_COMPACT_BUDGET_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(3_000);
        std::time::Duration::from_millis(ms)
    }

    pub fn compact(&self, limit: usize) -> Result<CompactReport> {
        let summarizer = compaction::best();
        let mut report = self.compact_with(summarizer.as_ref(), limit, Self::compact_budget())?;
        // Same off-path moment, same serial queue: draft lessons and retirement
        // suggestions into the approve queue. Never fails the compaction.
        match self.learn() {
            Ok(l) => report.learned = l,
            Err(e) => eprintln!("chorus: learning pass skipped: {e:#}"),
        }
        Ok(report)
    }

    /// Memory that learns, off the turn path (`compact` calls this; so does
    /// `chorus memory learn`): read what happened since the last pass and queue
    /// lessons (failed-then-fixed commands, rejected hunks, rewinds, user
    /// corrections, unanswered handoffs) and retirement suggestions for facts
    /// that are never used or point at files that are gone. Everything lands in
    /// the approve queue; nothing becomes a fact here. A local model rewords a
    /// lesson only when `CHORUS_SUMMARY_MODEL` is set, within the compaction
    /// time budget.
    pub fn learn(&self) -> Result<LearnReport> {
        let started = std::time::Instant::now();
        let scan = chorus_core::lessons::scan(self.store.conn(), self.sess)?;
        let mut drafts = scan.drafts.clone();
        drafts.sort_by_key(|d| std::cmp::Reverse(d.seq));
        drafts.truncate(chorus_core::lessons::MAX_PER_PASS);
        if let Some(model) = std::env::var("CHORUS_SUMMARY_MODEL").ok().filter(|m| !m.trim().is_empty()) {
            let ollama = compaction::Ollama::new(model);
            let budget = Self::compact_budget();
            for d in drafts.iter_mut() {
                if started.elapsed() >= budget {
                    break;
                }
                d.text = chorus_core::lessons::polish(&ollama, &d.text);
            }
        }
        let mem = self.mem_store().conn();
        // The Learn screen's autonomy decides each lesson's fate (`learn::decide`).
        // Tainted drafts and drafts without a passing test are always queued.
        let mode = chorus_core::learn::settings_path()
            .map(|p| chorus_core::learn::load_settings(&p).autonomy)
            .unwrap_or_default();
        let (mut keep, mut auto) = (Vec::new(), Vec::new());
        for d in drafts {
            let ev = chorus_core::learn::LessonEvidence {
                tests_passed: d.signal == chorus_core::lessons::Signal::FixedAfterFailing
                    && chorus_core::outcomes::is_test_command(&d.text),
                tainted: d.suspicious,
            };
            // Why a handoff went unanswered (a limit, a login) is over by
            // tomorrow: never remembered without someone saying so.
            if d.signal == chorus_core::lessons::Signal::FailedHandoff && mode != chorus_core::learn::Autonomy::Ask {
                continue;
            }
            match chorus_core::learn::decide(mode, &ev) {
                chorus_core::learn::Decision::Drop => {}
                chorus_core::learn::Decision::Queue => keep.push(d),
                chorus_core::learn::Decision::AutoAccept => auto.push(d),
            }
        }
        let mut queued = chorus_core::lessons::queue(mem, keep)?;
        if !auto.is_empty() {
            let before: std::collections::HashSet<i64> =
                memory::pending(mem)?.iter().map(|p| p.id).collect();
            let q = chorus_core::lessons::queue(mem, auto)?;
            queued.queued += q.queued;
            for p in memory::pending(mem)? {
                if !before.contains(&p.id) && !p.suspicious {
                    memory::approve(mem, p.id)?;
                    queued.queued -= 1;
                }
            }
        }
        // Only now: if queueing failed, the next pass reads the same events again.
        chorus_core::lessons::mark_scanned(self.store.conn(), self.sess, &scan)?;
        let retirements = memory::suggest_retirements(mem, &self.cwd, 3)?.len();
        Ok(LearnReport { lessons: queued.queued, retirements })
    }

    /// The testable half of [`compact`]: summariser and time budget injected.
    ///
    /// Stops at whichever comes first — `max_events` or `budget` — and always
    /// reports what is left, so the caller can simply run it again. Bounding by
    /// wall clock rather than only by count is what makes this safe to call
    /// after every turn no matter how slow the summariser is.
    pub fn compact_with(
        &self,
        summarizer: &dyn compaction::Summarizer,
        max_events: usize,
        budget: std::time::Duration,
    ) -> Result<CompactReport> {
        let c = self.store.conn();
        let todo = compaction::uncompacted(c, self.sess, max_events)?;
        if todo.is_empty() {
            return Ok(CompactReport {
                compacted: 0,
                remaining: 0,
                model: "nothing to do".into(),
                took_ms: 0,
                hit_budget: false,
                learned: LearnReport::default(),
            });
        }
        let model = summarizer.label();
        let started = std::time::Instant::now();
        let mut compacted = 0usize;
        let mut hit_budget = false;
        for seq in todo {
            let e = ledger::get(c, seq)?;
            let body = ledger::body(c, &e)?;
            let r = compaction::rungs_for(summarizer, &body);
            compaction::save_rungs(c, seq, &r, &model)?;
            compacted += 1;
            // Checked *after* the write, so a pass always makes progress even
            // when one event alone costs more than the whole budget.
            if started.elapsed() >= budget {
                hit_budget = true;
                break;
            }
        }
        Ok(CompactReport {
            compacted,
            remaining: compaction::uncompacted_count(c, self.sess)? as usize,
            model,
            took_ms: started.elapsed().as_millis() as u64,
            hit_budget,
            learned: LearnReport::default(),
        })
    }

    /// How many events still have no stored rungs — what the shell shows to
    /// decide whether a background compaction pass is worth running.
    pub fn uncompacted_count(&self) -> Result<i64> {
        Ok(compaction::uncompacted_count(self.store.conn(), self.sess)?)
    }

    pub fn assemble_context(&self, budget: i64) -> Result<String> {
        self.assemble_context_for(budget, None)
    }

    /// [`Self::assemble_context`] for a turn about to run: `instruction` is the
    /// user's new message, not yet in the ledger, and is what memory is ranked
    /// against (R2). Without it the query would be the *previous* message, so a
    /// fact about what the user is asking now would be left out.
    pub fn assemble_context_for(&self, budget: i64, instruction: Option<&str>) -> Result<String> {
        Ok(self.assemble_inner(budget, instruction, true)?.text)
    }

    /// The context a turn would get right now plus the assembler's account of
    /// it (tokens per tier, what was demoted/dropped and why, memory facts
    /// with their relevance score). For the inspector: unlike a real turn it
    /// writes nothing — looking must not change the `hits` that rank memory
    /// next time, nor the facts counted as injected — and it makes no model or
    /// network call (7.2b). `instruction` is the message about to be sent, so
    /// the report matches what [`Self::assemble_context_for`] would send.
    pub fn assemble_report(
        &self,
        budget: i64,
        instruction: Option<&str>,
    ) -> Result<(String, chorus_core::context_report::ContextReport)> {
        let a = self.assemble_inner(budget, instruction, false)?;
        Ok((a.text, a.report))
    }

    /// `touch`: a real turn — bump the facts' usage counters and remember
    /// which facts were injected.
    fn assemble_inner(
        &self,
        budget: i64,
        instruction: Option<&str>,
        touch: bool,
    ) -> Result<chorus_core::context::Assembled> {
        let c = self.store.conn();
        let events = ledger::history(c, self.sess, HISTORY)?;
        let bodies: Vec<(Event, String)> = events
            .into_iter()
            .map(|e| {
                let b = ledger::body(c, &e)?;
                Ok((e, b))
            })
            .collect::<Result<_>>()?;

        // The warm tier, read in one query. Anything not compacted yet falls
        // back to the model-free `Extractive` — never to `compaction::best()`,
        // which may reach for Ollama and would put a network round trip per
        // event on the critical path of every turn.
        let rungs = compaction::load_session_rungs(c, self.sess)?;

        // A tool result that only says the call finished carries no
        // information the tool call above it did not already carry, and it
        // costs a full line every time. On a real two-provider session that
        // was ~30% of the conversation tier spent on "X → completed".
        // Failures stay: those change what the next agent should do.
        let bodies: Vec<(Event, String)> = bodies
            .into_iter()
            .filter(|(e, body)| worth_sending(e, body))
            .collect();

        let n = bodies.len();
        let tool_refs = tool_refs_on();
        let turns: Vec<TurnItem> = bodies
            .iter()
            .enumerate()
            .map(|(i, (e, body))| {
                self.turn_item(e, body, rungs.get(&e.seq), n - 1 - i, tool_refs)
            })
            .collect();

        let code: Vec<ContextItem> = bodies
            .iter()
            .filter(|(e, _)| e.kind == EventKind::Diff)
            .map(|(e, body)| ContextItem {
                text: body.clone(),
                key: e.blob.as_ref().map(|b| b.0.clone()),
                label: "diff".into(),
            })
            .collect();

        let mut code = code;
        if let Some(map) = self.repo_map_context(budget) {
            code.insert(
                0,
                ContextItem {
                    text: map,
                    key: None,
                    label: "repo-map".into(),
                },
            );
        }

        // Optional project notes written at idle by a local model (E6). A plain
        // read of a stored row: off unless CHORUS_SUMMARY_MODEL is set, and
        // never generated here (7.2b).
        if let Some(notes) =
            chorus_core::project_notes::for_context(c, &self.project_dir().to_string_lossy())
        {
            code.push(ContextItem {
                text: format!("project notes:\n{notes}"),
                key: None,
                label: "project-notes".into(),
            });
        }

        // Facts relevant to what the user last said come first; with no user
        // message yet this is the plain most-used order.
        let query = bodies
            .iter()
            .rev()
            .find(|(e, _)| e.kind == EventKind::Msg && e.actor == self.user)
            .map(|(_, b)| b.as_str())
            .unwrap_or("");
        let query = instruction.filter(|t| !t.trim().is_empty()).unwrap_or(query);
        let embedder = chorus_core::embedding::from_env();
        // A real turn counts the facts it used; the inspector only looks.
        let ranked: Vec<(memory::Fact, Option<f32>)> = if touch {
            memory::relevant_with(self.mem_store().conn(), 1, query, 12, embedder.as_deref())?
                .into_iter()
                .map(|f| (f, None))
                .collect()
        } else {
            memory::ranked_with(self.mem_store().conn(), 1, query, 12, embedder.as_deref())?
        };
        let facts: Vec<memory::Fact> = ranked.iter().map(|(f, _)| f.clone()).collect();
        let mut memory_items: Vec<ContextItem> = memory::render(&facts)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| ContextItem {
                text: l.to_string(),
                key: None,
                label: "fact".into(),
            })
            .collect();

        // Keep global row ids out of project usage accounting.
        for fact in self.global_facts(query)? {
            if !facts.iter().any(|f| f.text == fact.text) {
                memory_items.push(ContextItem {
                    text: format!("- [Personal preference] {}", fact.text),
                    key: None,
                    label: "personal".into(),
                });
            }
        }

        let input = AssembleInput {
            system: "You are one of several agents sharing this session. The context below \
                     was assembled by Chorus from the shared ledger."
                .into(),
            task_state: self.task_state_with_previous()?,
            memory: memory_items,
            turns,
            code,
        };
        let assembler = Assembler::new(Budget::new(budget), CachedCounter::new(HeuristicCounter));
        let mut assembled = assembler.assemble(&input);
        for note in &mut assembled.report.memory {
            if let Some((f, score)) = ranked.iter().find(|(f, _)| format!("- {}", f.text) == note.text) {
                note.score = score.map(f64::from);
                note.pinned = f.pinned;
            }
            // The bullet is how it is sent; the inspector shows the fact.
            note.text = note.text.trim_start_matches("- ").to_string();
        }
        // Remember which facts actually made it into the prompt (a fact the
        // budget dropped was not injected). Written after the turn, not here;
        // the inspector looks without touching the record.
        if touch {
            if let Ok(mut held) = self.injected_facts.lock() {
                *held = facts
                    .iter()
                    .filter(|f| assembled.text.contains(&f.text))
                    .map(|f| f.id)
                    .collect();
            }
        }
        Ok(assembled)
    }

    /// One ledger row as the model reads it, on each rung.
    fn turn_item(
        &self,
        e: &Event,
        body: &str,
        rungs: Option<&compaction::Rungs>,
        age: usize,
        tool_refs: bool,
    ) -> TurnItem {
        let c = self.store.conn();
        // Storage ≠ context (rule 2.1): a handoff is stored as the full
        // brief but costs one line here, on every rung.
        if e.kind == EventKind::Handoff {
            if let Some(line) = chorus_core::handoff::context_line(body) {
                return TurnItem {
                    text_l1: Some(line.clone()),
                    text_l2: Some(line.clone()),
                    text_l0: line,
                    age,
                    key: None,
                };
            }
        }
        let who = actor::name(c, e.actor).unwrap_or_else(|_| "?".into());
        // A tool result that printed something: recent ones keep an
        // excerpt, older ones become one line with a blob reference.
        // The compacted rungs are for prose; they would only cut the
        // output mid-line.
        if tool_refs && e.kind == EventKind::ToolResult {
            if let Some((l0, older)) = chorus_core::render::tool_result_rungs(
                body,
                e.blob.as_ref().map(|b| b.0.as_str()),
            ) {
                return TurnItem {
                    text_l0: format!("{who}: {l0}"),
                    text_l1: Some(format!("{who}: {older}")),
                    text_l2: Some(format!("{who}: {older}")),
                    age,
                    key: None,
                };
            }
        }
        let r = match rungs {
            Some(r) => r.clone(),
            None => compaction::rungs_for(&compaction::Extractive, body),
        };
        TurnItem {
            text_l1: Some(format!("{who}: {}", r.l1)),
            text_l2: Some(format!("{who}: {}", r.l2)),
            text_l0: format!("{who}: {body}"),
            age,
            key: e.blob.as_ref().map(|b| b.0.clone()),
        }
    }

    /// The turn's epilogue for memory: count the facts this turn's context
    /// carried as injected, and those the agent's output then touched as
    /// referenced (schema v9). Best effort — a counter that cannot be written
    /// must not fail a turn that already happened.
    fn account_memory(&self, outcome: &TurnOutcome) {
        let ids = match self.injected_facts.lock() {
            Ok(mut held) => std::mem::take(&mut *held),
            Err(_) => return,
        };
        if ids.is_empty() {
            return;
        }
        let mut said = String::new();
        for ev in &outcome.events {
            match ev {
                AgentEvent::Message(m) => said.push_str(m),
                AgentEvent::ToolCall { title, .. } => said.push_str(title),
                AgentEvent::Diff { path, .. } => said.push_str(path),
                _ => continue,
            }
            said.push('\n');
        }
        let c = self.mem_store().conn();
        let counted = (|| -> Result<()> {
            memory::record_injected(c, &ids)?;
            let facts = memory::fact_texts(c, &ids)?;
            memory::record_referenced(c, &memory::referenced_ids(&said, &facts))?;
            Ok(())
        })();
        if let Err(e) = counted {
            eprintln!("chorus: memory counters not updated: {e:#}");
        }
    }

    /// The workspace's symbols, ranked towards the files this session has
    /// touched, in at most a third of the code tier — so the agent starts
    /// from a map instead of spending its first tool calls on `grep`.
    /// `None` without a shadow repo, with nothing to map, or with
    /// `CHORUS_REPO_MAP=off`. Optional context: a failure here leaves the
    /// turn without a map rather than without a turn.
    fn repo_map_context(&self, budget: i64) -> Option<String> {
        if std::env::var("CHORUS_REPO_MAP").is_ok_and(|v| v == "off") {
            return None;
        }
        let ck = self.checkpoint.as_ref()?;
        let files = ck.files().ok()?;
        let seeds = ck.files_since(&self.base_ckpt).unwrap_or_default();
        let cap = (Budget::new(budget).cap(Tier::Code) / 3).min(REPO_MAP_MAX_TOKENS);
        let mut cache = self.repo_map.lock().ok()?;
        let map = cache.render(ck.work_tree(), &files, &seeds, cap, &HeuristicCounter);
        (!map.is_empty()).then_some(map)
    }

    // ---- internals --------------------------------------------------

    fn one_turn(
        &self,
        agent_name: &str,
        bridge: &[String],
        text: TurnText<'_>,
        policy: Policy,
        attachment_ids: &[i64],
    ) -> Result<TurnOutcome> {
        let log = self.log_permissions;
        let mut decide = |ask: &PermissionAsk| {
            let d = policy.decide(ask);
            if log {
                eprintln!(
                    "  permission: {} ({}) — {}",
                    ask.tool,
                    ask.kind,
                    if d == Permission::Allow {
                        "ALLOW"
                    } else {
                        "DENY"
                    }
                );
            }
            d
        };
        // Asking for the mode is not the same as getting it. Measured against
        // @agentclientprotocol/codex-acp on 12 Sep 2026: it accepts
        // `set_config_option`, reports `read-only` back as current, then writes
        // files — inside *and* outside the workspace — without one
        // `session/request_permission`. So for a restrictive policy we take our
        // own snapshot first and check the workspace afterwards: not prevention,
        // but the difference between a promise we keep and one we only print.
        // Project memory *before* snapshotting. The projection writes AGENTS.md
        // itself, and a guard taken earlier would blame the agent for our own
        // file. (It did, the first time this ran.)
        if !self.memory_review_turn {
            self.project_memory(agent_name);
        }
        // Before the snapshot, so a write that lands in between counts.
        let watch = crate::turns::watch(&self.cwd);
        let asker = self.auto_asker.clone().filter(|_| policy == Policy::AllowAll);
        let guard = (policy.restrictive() || asker.is_some())
            .then(|| self.snapshot("read-only guard").ok())
            .flatten();
        if let Some(ask) = asker {
            // Someone is there to answer: their No also undoes an edit the
            // agent made anyway. An agent that never asked keeps its edits.
            let mut denied = false;
            let out = self.one_turn_decide(
                agent_name,
                bridge,
                text,
                AUTO_MODE,
                policy.sandbox_profile(),
                attachment_ids,
                &mut |request| {
                    let answer = ask(agent_name, request);
                    // Stop also closes the card, but it is not a No to the
                    // edits already made: those stay, as in any stopped turn.
                    denied |= answer == Permission::Deny && !chorus_acp::was_cancelled();
                    answer
                },
            );
            if let (true, Some(base)) = (denied, guard) {
                self.revert_if_touched(agent_name, &base, true)?;
            }
            return out;
        }
        let out = self.one_turn_decide(
            agent_name,
            bridge,
            text,
            policy.mode_id(),
            policy.sandbox_profile(),
            attachment_ids,
            &mut decide,
        );
        // A read-only turn may share the folder with another session's turn
        // that writes. Then what changed is that session's work, and rolling
        // it back would destroy it; Seatbelt already kept this agent's hands
        // off (a restrictive turn does not start without it).
        if let Some(base) = guard.filter(|_| !watch.others_wrote()) {
            self.revert_if_touched(agent_name, &base, false)?;
        }
        out
    }

    /// Echo every permission decision to stderr. Off by default: a library
    /// that prints is a library the GUI cannot use quietly. The CLI turns it
    /// on because there a human is watching the stream.
    /// Pin which model an agent should use, by the id the agent itself
    /// reports (`chorus models`). Without this the agent runs whatever its own
    /// config defaults to — which is what the app's model picker did for its
    /// whole life before this existed: it changed a label and nothing else.
    pub fn set_model(&mut self, agent_name: &str, model_id: &str) {
        if model_id.trim().is_empty() {
            self.models.remove(agent_name);
        } else {
            self.models
                .insert(agent_name.to_string(), model_id.to_string());
        }
    }

    /// The pin for `agent_name`, falling back to its agent without the
    /// account (`claude@work` uses the model picked for `claude`).
    fn model_pin(&self, agent_name: &str) -> Option<String> {
        self.models
            .get(agent_name)
            .or_else(|| self.models.get(crate::accounts::split(agent_name).0))
            .cloned()
    }

    /// Set how Auto routing leans for this session's sends and, once
    /// orchestra mode exists, for every child it routes.
    pub fn set_route_preset(&mut self, preset: chorus_core::router::RoutePreset) {
        self.route_preset = preset;
        if let Ok(mut s) = self.runner_state.lock() {
            s.route_preset = preset;
        }
    }

    /// Cancel the orchestrating session's children and reap their process
    /// groups — only theirs: other sessions' agents keep running.
    pub fn cancel_orchestration(&mut self) -> Result<()> {
        chorus_core::agent_control::cancel_orchestration(self.store.conn(), self.sess)?;
        Ok(())
    }

    /// Agent processes the current run of child `subagent_id` has alive.
    pub fn child_pids(&self, subagent_id: i64) -> Vec<u32> {
        self.runner_state
            .lock()
            .ok()
            .and_then(|s| s.tags.get(&subagent_id).copied())
            .map(chorus_acp::scope::pids)
            .unwrap_or_default()
    }

    /// The caps this session's orchestration runs under (Settings).
    pub fn set_orchestra_caps(&mut self, caps: chorus_core::agent_control::OrchestraCaps) {
        let caps = chorus_core::agent_control::OrchestraCaps {
            max_concurrency: caps.max_concurrency.clamp(1, 8),
            max_children: caps.max_children.max(1),
            max_wall_time_secs: caps.max_wall_time_secs.max(1),
        };
        if let Ok(mut s) = self.runner_state.lock() {
            s.caps = caps;
        }
    }

    /// Fix who may run this session's children and its orchestrator, instead
    /// of asking `agents::list_agents()`. For tests and pinned installs.
    pub fn set_child_candidates(&mut self, candidates: Vec<chorus_core::router::Candidate>) {
        if let Ok(mut s) = self.runner_state.lock() {
            s.candidates = Some(candidates);
        }
    }

    fn ready_candidates(&self) -> Vec<chorus_core::router::Candidate> {
        self.runner_state
            .lock()
            .ok()
            .and_then(|s| s.candidates.clone())
            .unwrap_or_else(|| crate::orchestra::candidates_from(&crate::agents::list_agents()))
    }

    /// One orchestra-mode turn: the orchestrator answers, plans and spawns.
    ///
    /// Everything about *how* is decided here, not in the shell:
    /// - who leads: `primary` from Settings (`""` = Claude Opus, medium), then
    ///   `backup` (`""` = the strongest ready model from another provider), as
    ///   a relay chain, so a limit hands off with the usual brief;
    /// - that it never writes: the turn runs under [`Policy::ReadOnly`], which
    ///   puts the bridge in the read-only Seatbelt profile and reverts anything
    ///   that still lands in the workspace;
    /// - what its children may do: `user_policy`, the session's permission —
    ///   never the orchestrator's read-only one, never wider than the user's.
    pub fn run_orchestrator_turn(
        &mut self,
        user_text: &str,
        attachment_ids: &[i64],
        primary: &str,
        backup: &str,
        user_policy: Policy,
    ) -> Result<OrchestraReport> {
        let lead = crate::orchestra::lead_chain(&self.ready_candidates(), primary, backup);
        anyhow::ensure!(
            !lead.is_empty(),
            "ไม่มีโมเดลที่พร้อมเป็น orchestrator — login อย่างน้อยหนึ่งบัญชีที่ ตั้งค่า → บัญชี"
        );
        let chain: Vec<AgentSpec> = lead
            .iter()
            .map(|l| AgentSpec::new(l.agent.clone(), crate::orchestra::provider_for(&l.agent)))
            .collect();
        let saved_models = self.models.clone();
        for l in &lead {
            self.set_model(&l.agent, &l.model);
        }
        self.lead_policy = Some(user_policy);
        let out =
            self.run_relay_with_attachments(&chain, user_text, Policy::ReadOnly, attachment_ids);
        self.lead_policy = None;
        self.models = saved_models;
        Ok(OrchestraReport { relay: out?, lead })
    }

    pub fn route_preset(&self) -> chorus_core::router::RoutePreset {
        self.route_preset
    }

    /// What model is pinned for `agent_name`, if any.
    pub fn model_for(&self, agent_name: &str) -> Option<&str> {
        self.models.get(agent_name).map(String::as_str)
    }

    /// Run a scored compare's checks under `confine` instead of Seatbelt.
    /// For hosts that bring their own sandbox, and for tests on Linux.
    pub fn with_lane_confine(mut self, confine: LaneConfine) -> Self {
        self.lane_confine = Some(confine);
        self
    }

    pub fn log_permissions(mut self, on: bool) -> Self {
        self.log_permissions = on;
        self
    }

    /// This session's ledger, as pushes and process-wide maps name it.
    pub fn store_key(&self) -> String {
        chorus_core::agent_control::db_key(self.store.conn())
    }

    /// The store's file, for a second connection while a turn holds this one.
    pub fn db_path(&self) -> Option<PathBuf> {
        self.store.conn().path().filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    /// Take this session's place among the running turns, waiting when its
    /// folder is being written or the limit is reached (see [`crate::turns`]).
    fn begin_turn(&self, writes: bool) -> Result<crate::turns::Lease> {
        anyhow::ensure!(self.cwd.is_dir(), "ไม่เจอโฟลเดอร์ที่ session นี้ทำงานอยู่: {}", self.cwd.display());
        let store = self.store_key();
        let mut folders = Vec::new();
        if writes {
            folders.push(self.cwd.clone());
            folders.extend(self.project_folders.iter().cloned());
        }
        let queued = std::cell::Cell::new(false);
        let lease = crate::turns::begin(&store, self.sess, &folders, || {
            queued.set(true);
            chorus_acp::push(&store, self.sess, self.head_seq(), "status", "queued");
        });
        if lease.is_err() && queued.get() {
            chorus_acp::push(&store, self.sess, self.head_seq(), "status", "idle");
        }
        lease
    }

    /// Every streamed token, tool and usage signal of the turn is tagged with
    /// this session, and the shell hears `status` when an agent starts and
    /// stops answering here.
    #[allow(clippy::too_many_arguments)]
    fn one_turn_decide(
        &self,
        agent_name: &str,
        bridge: &[String],
        text: TurnText<'_>,
        mode: &str,
        profile: sandbox::Profile,
        attachment_ids: &[i64],
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnOutcome> {
        let head = self.head_seq();
        let store = self.store_key();
        let _scope = chorus_acp::push_scope(&store, self.sess, head);
        chorus_acp::push(&store, self.sess, head, "status", "running");
        let out =
            self.one_turn_decide_inner(agent_name, bridge, text, mode, profile, attachment_ids, decide);
        // Pressing Stop is not a failure to look into.
        let status = if out.is_ok() || chorus_acp::was_cancelled() { "idle" } else { "failed" };
        chorus_acp::push(&store, self.sess, head, "status", status);
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn one_turn_decide_inner(
        &self,
        agent_name: &str,
        bridge: &[String],
        text: TurnText<'_>,
        mode: &str,
        profile: sandbox::Profile,
        attachment_ids: &[i64],
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnOutcome> {
        if !self.memory_review_turn {
            self.project_memory(agent_name);
        }
        let BridgeLaunch {
            cfg,
            free_hand,
            walled,
            mode,
            named,
            requested,
            project_env,
        } = self.bridge_launch(agent_name, bridge, text.full, mode, profile)?;
        let mode: &str = &mode;
        if self.memory_review_turn {
            // Text in, text out: no tools, no project prompt additions.
            let mut agent = CodexAgent::start(&self.cwd, cfg)?;
            return agent.prompt(text.full, &mut |_| Permission::Deny);
        }
        // The agent stays for the next turn when nothing speaks against it: no
        // secret of this message in its environment, and a bridge that keeps
        // a conversation.
        let key = chorus_acp::codex::warm::key(&self.cwd, &cfg)
            .filter(|_| self.keep_agents && named.is_empty())
            .filter(|_| crate::live::enabled() && crate::live::remembers(agent_name));
        let kept = match (key, text.new) {
            (Some(key), Some(new)) => self.take_live(agent_name, key, cfg.model.as_deref(), new)?,
            _ => None,
        };
        let start = || CodexAgent::start(&self.cwd, cfg.clone()).with_context(|| format!("start {agent_name}"));
        let continues = kept.is_some();
        let (mut agent, mut book, body) = match kept {
            Some((agent, book, delta)) => (agent, book, delta),
            None => (start()?, crate::live::Book::default(), text.full.to_string()),
        };
        // One that will not stay: warm the next bridge while this one answers,
        // so the next turn skips starting it. After `start`, which would take
        // it. Only when the environment carries nothing this prompt asked for:
        // a secret named here may not be named next turn, and a process
        // holding it would sit idle for nothing.
        if key.is_none() && named.is_empty() {
            chorus_acp::codex::warm::prewarm(&self.cwd, &cfg);
        }
        note_mode(agent_name, agent.mode(), self.log_permissions);
        if self.log_permissions {
            match (self.model_pin(agent_name).as_ref(), agent.model()) {
                // Asked for one and the agent confirmed a different one: the
                // pick did not take. Say so — the alternative is a user who
                // thinks they switched models and is reading output from the
                // old one.
                (Some(want), Some(got)) if want != got => {
                    eprintln!("  ⚠  {agent_name}: ขอ {want} แต่ได้ {got}")
                }
                (_, Some(got)) => eprintln!("  model: {got}"),
                (Some(want), None) => {
                    eprintln!("  ⚠  {agent_name}: ไม่ยืนยันโมเดล {want}")
                }
                (None, None) => {}
            }
        }
        // What Chorus adds to the message. An agent that already has a section
        // word for word is not sent it again.
        let mut sections: Vec<String> = Vec::new();
        let instructions = integration_catalog::project_instructions(self.project_dir())
            .context("load enabled catalog instructions")?;
        if !instructions.is_empty() {
            let mut s = String::from("\n\nEnabled Chorus tool guidance:\n");
            for instruction in instructions {
                s.push_str(&format!("- {instruction}\n"));
            }
            sections.push(s);
        }
        // Agents skip a tool they were only told about at connect time and
        // answer "remembered" from their own head, so the rule rides with
        // the message. Costs one line; the fact then reaches the Memory pane.
        if self.mcp.is_some() {
            sections.push(
                "\n\n(Chorus: if the user asks you to remember something, or states a durable \
                 project fact, call the `memory_propose` tool with it. Do not just say you \
                 remembered it.)\n".into(),
            );
            if chorus_core::orchestra_plan::child_of(self.store.conn(), self.sess).is_some() {
                sections.push(CHILD_AGENT_HINT.into());
            } else {
                sections.push(
                    "(Chorus: Multi-agent orchestration is enabled, but split only when it pays off: \
                     spawn with `chorus_spawn_agent` only if there are at least two parts that do not \
                     depend on each other and do not touch the same files. Sequential coding, or work \
                     where each step needs the last one's result, stays with you alone. Investigators \
                     and reviewers only read, so they may run in parallel; give each writer its own \
                     `files_owned` and never let two writers share a file. Before a writer runs next \
                     to another agent, write the split with `chorus_plan_orchestra` (subtasks, what \
                     depends on what, files each owns, agreed signatures, a `done_when` each) and \
                     spawn each writer with its `plan_task`. Prefer a reviewer from a \
                     different provider than the builder; for a second opinion on a plan use \
                     `chorus_ask_provider`. Coordinate with `chorus_wait_agent` and \
                     `chorus_collect_results`, and track progress with `chorus_update_checklist`. \
                     Questions from your agents arrive as messages; answer with \
                     `chorus_send_message`.)\n".into(),
                );
                sections.push(chorus_core::orchestra_plan::lead_digest(
                    self.store.conn(),
                    self.sess,
                ));
            }
        }
        // About this turn, so it is said every time.
        let plan = if self.plan_turn { PLAN_MODE_GUIDANCE } else { "" };
        sections.push(honesty_guidance().into());
        if chorus_core::ask_user::available(self.store.conn(), self.sess) {
            sections.push(ASK_USER_HINT.into());
        }
        if chorus_core::request_secret::available(self.store.conn(), self.sess) {
            sections.push(REQUEST_SECRET_HINT.into());
        }
        if chorus_core::variants::available(self.store.conn(), self.sess) {
            sections.push(VARIANTS_HINT.into());
        }
        if chorus_core::browser::available(self.store.conn(), self.sess) {
            sections.push(BROWSER_HINT.into());
        }
        if !named.is_empty() {
            sections.push(secrets::AGENT_GUIDANCE.into());
        }
        sections.push(secrets::project_env_guidance(&project_env.names));
        sections.push(secrets::requested_guidance(&requested.names));
        // Without the sandbox nothing stops writes there anyway, so "edit" is
        // true whenever the mode lets the agent write at all.
        sections.push(project_folders_guidance(
            &self.project_folders,
            mode != "read-only",
        ));
        if let Some(project) = &self.copy_of {
            sections.push(copy_guidance(&self.cwd, project, &self.read_folders));
        }
        let available: Vec<_> = attachments::list(self.store.conn(), self.sess)?
            .into_iter()
            .filter(|a| a.status == "sent")
            .collect();
        if !available.is_empty() {
            let mut s = String::from("\n\nSession files available through Chorus MCP tools attachment_list and attachment_read:\n");
            for a in &available {
                let safe_name: String = a.name.chars().filter(|c| !c.is_control()).collect();
                s.push_str(&format!(
                    "- id {}: {} ({}, {} bytes)\n",
                    a.id, safe_name, a.media_type, a.size
                ));
            }
            s.push_str(
                "Open older files only when needed; a listed name is not the file content.\n",
            );
            sections.push(s);
        }
        let compose = |body: &str, sent: &str| {
            let mut text = body.to_string();
            for s in sections.iter().filter(|s| !sent.contains(s.as_str())) {
                text.push_str(s);
            }
            text.push_str(plan);
            text
        };
        let mut files = Vec::new();
        for id in attachment_ids {
            let (meta, bytes, mime) =
                attachments::get_for_agent(self.store.conn(), self.sess, *id)?;
            if mime.starts_with("image/") {
                anyhow::ensure!(
                    agent.supports_image_prompt(),
                    "{agent_name} does not advertise image input for {}",
                    meta.name
                );
                files.push(serde_json::json!({
                    "type": "image",
                    "mimeType": mime,
                    "data": attachments::encode_base64(&bytes),
                }));
            } else if mime.starts_with("text/")
                || mime == "application/json"
                || mime.ends_with("+json")
                || mime.ends_with("+xml")
            {
                let content = String::from_utf8(bytes)
                    .with_context(|| format!("attachment {} is not valid UTF-8", meta.name))?;
                let content = mask_secrets(&content);
                if content.chars().count() <= 12_000 && agent.supports_embedded_context() {
                    files.push(serde_json::json!({
                        "type": "resource",
                        "resource": {
                            "uri": format!("chorus://attachment/{}", meta.id),
                            "mimeType": mime,
                            "text": content,
                        }
                    }));
                } else {
                    let excerpt: String = content.chars().take(12_000).collect();
                    let suffix = if excerpt.chars().count() < content.chars().count() {
                        "\n[Excerpt only. Use Chorus attachment_read with offset_chars to read the rest.]"
                    } else {
                        ""
                    };
                    files.push(serde_json::json!({
                        "type": "text",
                        "text": format!("Attachment {} (id {}):\n{}{}", meta.name, meta.id, excerpt, suffix),
                    }));
                }
            } else {
                anyhow::bail!(
                    "attachment {} ({mime}) is not readable by this agent",
                    meta.name
                );
            }
        }
        // Persist every `usage_update` as it lands, so a second (read-only)
        // handle sees the meter move mid-turn. A separate connection: this
        // one is not ours to borrow from inside the agent's callback.
        let observer = self
            .store
            .conn()
            .path()
            .filter(|p| !p.is_empty())
            .and_then(|path| {
                let store = Store::open(Path::new(path)).ok()?;
                let sess = self.sess;
                Some(Box::new(move |used, window| {
                    let _ = usage::record_context(store.conn(), sess, used, window);
                }) as chorus_acp::UsageObserver)
            });
        let previous = chorus_acp::set_usage_observer(observer);
        // Same idea for tool calls: count back-to-back repeats as they start.
        // Warning is a push (live) plus a ledger note after the turn; stopping
        // kills the agent the way the Stop button does, but scoped to this
        // turn's tag when it is an orchestra child.
        let loop_guard = std::rc::Rc::new(std::cell::RefCell::new(RepeatGuard::new(
            LOOP_WARN_AT,
            LOOP_STOP_AT,
        )));
        let loop_notes = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let loop_stop = std::rc::Rc::new(std::cell::Cell::new(None::<String>));
        // Journal side effects (push, PR, …) the moment the agent starts them,
        // on a connection of their own like the usage observer above, so an
        // intent survives a turn that dies before `persist_outcome`.
        if let Ok(mut open) = self.open_intents.lock() {
            // Pairing is per turn; an intent a dead turn left open is not
            // lost, it is in the ledger.
            open.clear();
        }
        let intent_log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, i64)>::new()));
        let intent_writer = self
            .store
            .conn()
            .path()
            .filter(|p| !p.is_empty())
            .and_then(|path| {
                let store = Store::open(Path::new(path)).ok()?;
                let who = actor::intern(store.conn(), "chorus", "system").ok()?;
                Some((store, who))
            });
        let guard_on = loop_guard_enabled();
        let tool_observer = (guard_on || intent_writer.is_some()).then(|| {
            let guard = loop_guard.clone();
            let intents = intent_log.clone();
            let sess = self.sess;
            let agent = agent_name.to_string();
            let notes = loop_notes.clone();
            let stop = loop_stop.clone();
            let store_key = self.store_key();
            Box::new(move |title: &str, args: Option<u64>| {
                if let (Some((store, who)), Some(effect)) =
                    (&intent_writer, chorus_core::journal::classify(title))
                {
                    let body = mask_secrets(&chorus_core::journal::intent_body(&effect, &agent));
                    if let Ok(seq) = ledger::append(
                        store.conn(),
                        &NewEvent::new(sess, EventKind::Decision, *who, body),
                    ) {
                        intents.borrow_mut().push((title.to_string(), seq));
                        chorus_acp::push(&store_key, sess, seq, "events", "");
                    }
                }
                // Waiting for a child again is what a lead does while it works.
                if !guard_on || title.contains("chorus_wait_agent") {
                    return;
                }
                let verdict = guard.borrow_mut().see(title, args);
                let shown = short_title(guard.borrow().last());
                let note = match verdict {
                    LoopVerdict::Fine => return,
                    LoopVerdict::Warn(n) => {
                        format!("⚠ agent เรียก `{shown}` ซ้ำ {n} ครั้งติดกัน — อาจกำลังวนลูป")
                    }
                    LoopVerdict::Stop(n) => format!(
                        "⛔ หยุดเทิร์น: agent เรียก `{shown}` ซ้ำ {n} ครั้งติดกัน — Chorus ตัดให้เพื่อไม่ให้วนต่อ"
                    ),
                };
                chorus_acp::emit_progress("warning", &note);
                notes.borrow_mut().push(note.clone());
                if matches!(verdict, LoopVerdict::Stop(_)) {
                    stop.set(Some(note));
                    // The lead's own loop ends the lead's turn only: its
                    // children are other agents doing other work, and their
                    // results wait for the lead's next turn.
                    chorus_acp::cancel_own_turn();
                }
            }) as chorus_acp::ToolObserver
        });
        let previous_tool = chorus_acp::set_tool_observer(tool_observer);
        // E2: once a call reads from outside the project, computer use stops
        // acting freely, and an outbound ask (push, PR, MCP write) goes back
        // to the person. See `taint_gate`.
        let gate = crate::taint_gate::Gate {
            judge: self.taint_judge(),
            carried: book.taint.clone(),
            live: Some((computer::gate_key(self.store.conn()), self.sess)),
            free_hand,
            walled,
            asker: chorus_core::ask_user::asker(self.store.conn(), self.sess),
            agent: agent_name.to_string(),
            log: self.log_permissions,
        };
        if let Some(asker) = gate.computer_asker() {
            computer::set_asker_default(self.store.conn(), self.sess, asker);
        }
        // The gate was opened clean for this turn; what the agent remembers
        // is not.
        if book.taint.is_some() {
            computer::taint(&computer::gate_key(self.store.conn()), self.sess);
        }
        let taint_judge = gate.judge.clone();
        let (gate_db, gate_sess) = (computer::gate_key(self.store.conn()), self.sess);
        let previous_kind = chorus_acp::set_tool_kind_observer(Some(Box::new(
            move |title: &str, kind: &str| {
                if taint_judge.source_of(title, kind).is_some() {
                    computer::taint(&gate_db, gate_sess);
                }
            },
        )));
        let mut gated = |ask: &PermissionAsk| gate.decide(ask, &mut *decide);
        let mut send = |agent: &mut CodexAgent, prompt: &str| {
            let mut blocks = vec![serde_json::json!({ "type": "text", "text": prompt })];
            blocks.extend(files.iter().cloned());
            // Listing processes takes a moment; the prompt does not wait for
            // it, and the agent runs nothing that soon.
            let before = key.map(|_| std::thread::spawn(chorus_acp::strays::before));
            let out = agent.prompt_blocks(blocks, &mut gated).context("agent turn");
            (out, before.and_then(|b| b.join().ok()))
        };
        let mut prompt = compose(&body, &book.sent);
        let (mut out, mut before) = send(&mut agent, &prompt);
        // It went away between turns and did nothing with this message, so the
        // person need not know: a new one gets the whole session. Once, and
        // never after a sign of work or for a limit, which a new one meets too.
        if let Err(e) = &out {
            let msg = format!("{e:#}");
            if continues
                && agent.frames() == 0
                && !chorus_acp::was_cancelled()
                && !matches!(
                    HandoffReason::from_failure(&msg),
                    Some(HandoffReason::RateLimit | HandoffReason::QuotaExhausted)
                )
                && !crate::limits::is_auth_failure(&msg)
            {
                drop(agent);
                agent = start()?;
                book = crate::live::Book::default();
                prompt = compose(text.full, "");
                (out, before) = send(&mut agent, &prompt);
            }
        }
        chorus_acp::set_tool_kind_observer(previous_kind);
        chorus_acp::set_tool_observer(previous_tool);
        chorus_acp::set_usage_observer(previous);
        if let Ok(mut held) = self.loop_notes.lock() {
            held.extend(loop_notes.borrow_mut().drain(..));
        }
        if let Ok(mut open) = self.open_intents.lock() {
            open.extend(intent_log.borrow_mut().drain(..));
        }
        if let Some(why) = loop_stop.take() {
            if out.is_err() {
                // The agent's events died with the process, so nothing will
                // call `persist_outcome`: the notice is what the thread keeps.
                self.flush_loop_notes();
                return Err(anyhow::Error::new(LoopStopped(why)));
            }
        }
        if out.is_err() {
            // A failed turn never reaches `persist_outcome`.
            self.flush_loop_notes();
            if let Ok(mut held) = self.partial_turn.lock() {
                *held = agent.take_partial();
            }
        }
        if let (Ok(outcome), Some(key), Some(new)) = (&out, key, text.new) {
            let mut roots = vec![self.cwd.clone()];
            roots.extend(self.project_folders.iter().cloned());
            let keep = outcome.stop_reason == "end_turn"
                && !refused(&outcome.message)
                && !chorus_acp::was_cancelled()
                && crate::live::has_room(outcome.context_used, outcome.context_window)
                && agent.is_alive()
                && before.is_some_and(|b| !b.left_something(agent.pid(), &roots));
            if keep {
                agent.release();
                book.agent = agent_name.to_string();
                book.seen_seq = new.known_to;
                book.sent.push_str(&prompt);
                book.facts = self.active_facts()?;
                book.facts.retain(|f| book.sent.contains(f.as_str()));
                book.taint = gate.judge.taint_of(calls(outcome)).or(book.taint).or_else(|| gate.live_taint());
                if let Ok(mut held) = self.held_agent.lock() {
                    *held = Some(crate::live::Live { agent, book, key });
                }
            } else {
                chorus_acp::codex::warm::prewarm(&self.cwd, &cfg);
            }
        }
        out
    }

    /// Record a finished turn, and only then let its agent wait for the next
    /// one: an agent that knows of a turn the ledger lost would be a second
    /// source of truth.
    fn settle(
        &self,
        outcome: Result<TurnOutcome>,
        agent_actor: i64,
        parent: i64,
    ) -> Result<(TurnOutcome, Vec<i64>)> {
        let held = self.held_agent.lock().ok().and_then(|mut h| h.take());
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(e) => {
                self.keep_partial(agent_actor, parent);
                return Err(e);
            }
        };
        let seqs = self.persist_outcome(&outcome, agent_actor, parent)?;
        if let Some(mut live) = held {
            // Rows other people and agents wrote meanwhile are news to it. Its
            // own are not: this turn's message and events, and what its tool
            // calls recorded on the way.
            let rows = ledger::history(self.store.conn(), self.sess, HISTORY)?;
            live.book.unseen = rows
                .iter()
                .filter(|e| e.seq > live.book.seen_seq && e.seq != parent)
                .filter(|e| e.kind != EventKind::Handoff)
                .filter(|e| {
                    e.actor != agent_actor
                        || (e.kind != EventKind::ToolCall && !seqs.contains(&e.seq))
                })
                .map(|e| e.seq)
                .collect();
            live.book.seen_seq = rows.last().map_or(live.book.seen_seq, |e| e.seq);
            crate::live::put(self.live_owner, &self.store_key(), self.sess, live);
        }
        Ok((outcome, seqs))
    }

    /// This session's running agent and what to tell it, when the turn can go
    /// on in it. Whatever does not fit is stopped here.
    fn take_live(
        &self,
        agent_name: &str,
        key: u64,
        model: Option<&str>,
        new: &NewText,
    ) -> Result<Option<(CodexAgent, crate::live::Book, String)>> {
        let Some(live) = crate::live::take(&self.store_key(), self.sess) else {
            return Ok(None);
        };
        let crate::live::Live { mut agent, book, key: had } = live;
        if book.agent != agent_name || had != key {
            return Ok(None);
        }
        // The full context was just assembled for the same message, so the
        // facts that go with it are known without ranking them again.
        let ids = self.injected_facts.lock().map(|h| h.clone()).unwrap_or_default();
        let facts = memory::fact_texts(self.mem_store().conn(), &ids)?
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        let Some(delta) = self.delta(&book, new, facts)? else {
            return Ok(None);
        };
        if !agent.resume() || !agent.use_model(model) {
            return Ok(None);
        }
        Ok(Some((agent, book, delta)))
    }

    /// What an agent with `book` has not been told. `None` when it is better
    /// started afresh: a fact it was given no longer holds, or so much
    /// happened without it that the assembled context is shorter.
    fn delta(
        &self,
        book: &crate::live::Book,
        new: &NewText,
        mut facts: Vec<String>,
    ) -> Result<Option<String>> {
        let active = self.active_facts()?;
        if book.facts.iter().any(|f| !active.contains(f)) {
            return Ok(None);
        }
        let c = self.store.conn();
        let rows = ledger::history(c, self.sess, HISTORY)?;
        if rows.len() == HISTORY && rows.first().is_some_and(|e| e.seq > book.seen_seq) {
            return Ok(None);
        }
        let mut lines = Vec::new();
        for e in rows.iter().filter(|e| {
            e.seq <= new.known_to && (e.seq > book.seen_seq || book.unseen.contains(&e.seq))
        }) {
            let body = ledger::body(c, e)?;
            if worth_sending(e, &body) {
                lines.push(self.turn_item(e, &body, None, 0, tool_refs_on()).text_l0);
            }
        }
        facts.extend(self.global_facts(&new.instruction)?.into_iter().map(|f| f.text));
        facts.retain(|f| !book.sent.contains(f.as_str()));
        facts.dedup();

        let mut text = String::new();
        if !lines.is_empty() {
            text.push_str("Since your last turn in this session:\n");
            text.push_str(&lines.join("\n"));
            text.push_str("\n\n");
        }
        if !facts.is_empty() {
            text.push_str("Also remembered for this project:\n");
            for f in &facts {
                text.push_str(&format!("- {f}\n"));
            }
            text.push('\n');
        }
        if let Some(brief) = &new.brief {
            text.push_str(brief);
            text.push_str("\n\n");
        }
        if HeuristicCounter.count(&text) > DELTA_MAX_TOKENS {
            return Ok(None);
        }
        if text.is_empty() {
            return Ok(Some(new.instruction.clone()));
        }
        Ok(Some(format!("{text}---\nNew instruction:\n{}", new.instruction)))
    }

    /// The agent waiting for this session's next message and what it would be
    /// sent, for the inspector. Looks only.
    pub fn live_preview(&self, instruction: Option<&str>) -> Result<Option<LivePreview>> {
        let Some((book, _)) = crate::live::peek(&self.store_key(), self.sess) else {
            return Ok(None);
        };
        let new = NewText {
            instruction: instruction.unwrap_or("").to_string(),
            brief: None,
            known_to: self.head_seq(),
        };
        let embedder = chorus_core::embedding::from_env();
        let facts = memory::ranked_with(
            self.mem_store().conn(),
            1,
            &new.instruction,
            12,
            embedder.as_deref(),
        )?;
        let facts = if new.instruction.is_empty() {
            Vec::new()
        } else {
            facts.into_iter().map(|(f, _)| f.text).collect()
        };
        Ok(self.delta(&book, &new, facts)?.map(|text| LivePreview {
            agent: book.agent.clone(),
            tokens: HeuristicCounter.count(&text),
            sent_tokens: HeuristicCounter.count(&book.sent),
            text,
        }))
    }

    /// Every memory fact that holds now, without counting any as used.
    fn active_facts(&self) -> Result<Vec<String>> {
        let mut all = memory::ranked_with(self.mem_store().conn(), 1, "", 1000, None)?;
        if let Some(global) = &self.global_memory {
            all.extend(memory::ranked_with(global.conn(), 0, "", 1000, None)?);
        }
        Ok(all.into_iter().map(|(f, _)| f.text).collect())
    }

    /// Keep agents running between this session's turns. For hosts that stay
    /// open, like the app.
    pub fn set_keep_agents(&mut self, on: bool) {
        self.keep_agents = on;
    }

    /// Everything needed to start the bridge for one turn: the sandboxed
    /// command, its environment, MCP servers, and the mode the agent is asked
    /// for. Split out of the turn so [`Self::prewarm`] builds the very same
    /// config — a warm process is only reused when it matches exactly.
    fn bridge_launch(
        &self,
        agent_name: &str,
        bridge: &[String],
        text: &str,
        mode: &str,
        profile: sandbox::Profile,
    ) -> Result<BridgeLaunch> {
        // One MCP list for whoever is answering this turn. ACP lets the client
        // decide what an agent can reach, so the servers come from
        // `.chorus/mcp.json` rather than from each CLI's own config — that is
        // the whole point: declare a server once, and Claude and Codex both
        // have it, with no per-agent file to keep in step.
        // A memory review reads text it was handed and nothing else.
        let mut servers: Vec<serde_json::Value> = if self.memory_review_turn {
            Vec::new()
        } else {
            let catalog_mcp = integration_catalog::project_mcp(self.project_dir())
                .context("load enabled catalog MCP tools")?;
            let composed = mcp_config::compose_catalog(self.project_dir(), &catalog_mcp);
            anyhow::ensure!(
                composed.collisions.is_empty(),
                "catalog MCP server name conflicts with project configuration: {}",
                composed.collisions.join(", ")
            );
            composed.servers.into_iter().map(|s| s.entry).collect()
        };
        if let Some(m) = &self.mcp {
            // Per-agent bearer secret: scopes the caller to this session and
            // attributes its control-surface writes to this agent.
            servers.push(m.mcp_server_entry(agent_name)?);
        }
        let mcp_servers = serde_json::Value::Array(servers);
        // Confine the agent's writes with the OS before the turn, not just
        // revert them after it. The caller picks `profile` separately from
        // `mode`: an interactive turn asks the agent for its asking mode, but
        // a write the user allowed must still land.
        let opts = sandbox::Options {
            hide_secret_files: self.hide_secret_files,
            extra_roots: self.project_folders.clone(),
            // Per project, kept outside the workspace (Settings › ล็อกเทสต์).
            lock_tests: chorus_core::trust::LockedTests::default_location().is_locked(&self.cwd),
        };
        let command = match sandbox::wrap_with(bridge, &self.cwd, profile, opts) {
            Ok(c) => c,
            Err(why) => {
                anyhow::ensure!(
                    profile != sandbox::Profile::ReadOnly,
                    "Cannot enforce read-only sandbox: {why}"
                );
                if self.log_permissions {
                    eprintln!("  ⚠  ไม่ได้เปิด sandbox ({why}) — เหลือแค่ย้อนไฟล์หลังเทิร์น");
                }
                bridge.to_vec()
            }
        };

        // Codex applies its own Seatbelt profile for every mode except
        // `agent-full-access`, and macOS refuses a sandbox inside a sandbox
        // (`sandbox_apply: Operation not permitted`) — every shell command it
        // ran died. When ours is the wall around the bridge, ask Codex not to
        // build a second one; ours still confines writes.
        let sandboxed = command.as_slice() != bridge;
        // "ให้ทำเลย" is the one mode where nobody answers the agent's asks;
        // a turn that reads something from outside gets asked anyway (E2).
        let free_hand = mode == "agent";
        let walled = sandboxed
            && mode == AUTO_MODE
            && crate::accounts::split(agent_name).0.contains("antigravity");
        // Auto turns work like "agent" but a person still answers whatever the
        // agent asks. The mode is pinned rather than left to the account's
        // settings: Codex would build its own sandbox inside ours, and Claude
        // would inherit `dontAsk`/`plan` and refuse every write in silence.
        let mode = if mode == AUTO_MODE { "agent" } else { mode };
        let mode = if sandboxed && crate::accounts::split(agent_name).0 == "codex" {
            "agent-full-access"
        } else if crate::accounts::split(agent_name).0.contains("claude") {
            claude_mode(mode)
        } else {
            mode
        };

        let mut env = crate::accounts::env_for(agent_name);
        if self.memory_review_turn {
            // No browser and none of the project's secrets.
            env.extend(provider_memory_env(agent_name, false));
            return Ok(BridgeLaunch {
                cfg: CodexConfig {
                    command,
                    mcp_servers,
                    mode: Some(mode.to_string()),
                    model: self.model_pin(agent_name),
                    log: acp_log(),
                    env,
                },
                free_hand,
                walled,
                mode: mode.to_string(),
                named: Vec::new(),
                requested: Default::default(),
                project_env: Default::default(),
            });
        }
        env.extend(provider_browser_env(agent_name, self.claude_chrome));
        env.extend(provider_memory_env(agent_name, self.claude_auto_memory));
        // Secrets the prompt names reach the agent's shell as variables; the
        // model only ever sees `$CHORUS_SECRET_…`.
        let vault = secrets::user_vault();
        let named = secrets::referenced(text);
        env.extend(vault.resolve(&named));
        // Secrets the agent asked for in an earlier turn (`chorus_request_secret`):
        // a running bridge's environment cannot change, so they arrive now.
        let requested = vault.requested(&secrets::project_scope(self.project_dir()));
        env.extend(requested.env.iter().cloned());
        // Only when the sandbox really hides `.env`: otherwise the agent can
        // read it anyway and being told it cannot would be a lie.
        let project_env = if self.hide_secret_files && sandboxed {
            secrets::project_env(self.project_dir(), vault)
        } else {
            secrets::ProjectEnv::default()
        };
        env.extend(project_env.env.iter().cloned());
        let cli_paths = integration_catalog::cli_paths_for(self.project_dir())
            .context("load enabled catalog CLI tools")?;
        if !cli_paths.is_empty() {
            let mut paths = cli_paths;
            if let Some(existing) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            let joined = std::env::join_paths(paths).context("compose managed tool PATH")?;
            env.retain(|(name, _)| name != "PATH");
            env.push(("PATH".to_string(), joined.to_string_lossy().into_owned()));
        }
        let cfg = CodexConfig {
            command,
            mcp_servers,
            mode: Some(mode.to_string()),
            model: self.model_pin(agent_name),
            log: acp_log(),
            // `codex@work` runs the same CLI with its own CODEX_HOME.
            env,
        };
        Ok(BridgeLaunch {
            cfg,
            free_hand,
            walled,
            mode: mode.to_string(),
            named,
            requested,
            project_env,
        })
    }

    /// Start the bridge for `agent_name` in the background so the first turn
    /// does not pay for npx, `initialize` and `session/new`. Same mode and
    /// sandbox as [`Session::run_auto`], or the warm bridge would not match.
    /// Best-effort: any failure just means a cold start.
    pub fn prewarm(&self, agent_name: &str) {
        if self.forced_bridge.is_none() {
            chorus_acp::bridges::install_in_background(agent_name);
        }
        let bridge = self.resolve_bridge(agent_name, &[]);
        let (mode, profile) = (AUTO_MODE, Policy::AllowAll.sandbox_profile());
        if let Ok(l) = self.bridge_launch(agent_name, &bridge, "", mode, profile) {
            let key = chorus_acp::codex::warm::key(&self.cwd, &l.cfg);
            let waiting = crate::live::peek(&self.store_key(), self.sess);
            if waiting.is_some_and(|(b, k)| b.agent == agent_name && Some(k) == key) {
                return;
            }
            chorus_acp::codex::warm::prewarm(&self.cwd, &l.cfg);
        }
    }

    /// Like [`run_turn`], but each permission request is put to `decide`
    /// (the shell shows a dialog and blocks until the user answers). The
    /// history/ledger/persistence path is identical.
    pub fn run_turn_decide(
        &mut self,
        agent_name: &str,
        provider: &str,
        user_text: &str,
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnReport> {
        self.run_turn_decide_with_attachments(agent_name, provider, user_text, &[], decide)
    }

    pub fn run_turn_decide_with_attachments(
        &mut self,
        agent_name: &str,
        provider: &str,
        user_text: &str,
        attachment_ids: &[i64],
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnReport> {
        let _turn = self.begin_turn(true)?;
        let masked = mask_secrets(user_text);
        let user_text = masked.as_str();
        self.answering(agent_name);
        // Every action that changes something goes through the same dialog
        // as a file write (the shell registers it with `set_computer_asker`).
        let access = if self.computer_use {
            computer::Access::Ask
        } else {
            computer::Access::Off
        };
        let _computer = computer::turn(self.store.conn(), self.sess, access);
        let _browser = chorus_core::browser::turn(self.store.conn(), self.sess, chorus_core::browser::Access::Act);
        self.check_user_commit().ok();
        let agent_actor = actor::intern(self.store.conn(), agent_name, provider)?;
        let has_history = !ledger::history(self.store.conn(), self.sess, 1)?.is_empty();
        let new = NewText {
            instruction: user_text.to_string(),
            brief: None,
            known_to: self.head_seq(),
        };
        let prompt = if has_history {
            let ctx = self.assemble_context_for(120_000, Some(user_text))?;
            format!(
                "{ctx}\n\n---\nThat is the session so far, reconstructed from the shared \
                 ledger. Continue from here.\n\nNew instruction:\n{user_text}"
            )
        } else {
            self.with_global_memory(self.first_turn_prompt(user_text))?
        };
        let event = NewEvent::new(self.sess, EventKind::Msg, self.user, user_text);
        let user_seq = if attachment_ids.is_empty() {
            ledger::append(self.store.conn(), &event)?
        } else {
            attachments::link_to_event(self.store.conn_mut(), self.sess, &event, attachment_ids)?
        };
        self.announce(user_seq);
        let bridge = self.resolve_bridge(agent_name, &[]);

        // A dialog the agent never opens protects nothing. Codex writes files
        // without sending a single `session/request_permission`, so "the user
        // pressed Deny" has to mean something on this side too: watch for a
        // deny, and if the workspace changed anyway, put it back.
        //
        // The revert is all-or-nothing for the turn. Undoing an edit the user
        // allowed is the lesser wrong: keeping one they refused is the failure
        // that makes the dialog a lie, and the ledger still has every event.
        let denied = std::cell::Cell::new(false);
        let asked = std::cell::Cell::new(false);
        let mut watch = |ask: &PermissionAsk| {
            asked.set(true);
            let d = decide(ask);
            if d == Permission::Deny && !chorus_acp::was_cancelled() {
                denied.set(true);
            }
            d
        };
        self.project_memory(agent_name);
        let guard = self.snapshot("turn guard").ok();
        self.last_turn_guard = guard.clone();
        // After this turn's snapshot, not before: bound earlier, the message
        // got the previous turn's sha and a rewind lost that turn's edits.
        self.mark_rewind_point(user_seq, user_text);
        if self.agent_turn_start_guard.is_none() {
            self.agent_turn_start_guard = guard.clone();
        }
        let outcome = self.one_turn_decide(
            agent_name,
            &bridge,
            TurnText { full: &prompt, new: Some(&new) },
            Policy::ReadOnly.mode_id(),
            sandbox::Profile::Workspace,
            attachment_ids,
            &mut watch,
        );
        let outcome = outcome.and_then(|o| {
            if denied.get() || !asked.get() {
                if let Some(base) = guard.as_deref() {
                    self.revert_if_touched(agent_name, base, denied.get())?;
                }
            }
            Ok(o)
        });
        let (outcome, agent_seqs) = self.settle(outcome, agent_actor, user_seq)?;
        self.turn_end_git_head = real_git_head(&self.cwd);
        Ok(TurnReport {
            user_seq,
            agent_seqs,
            message: mask_secrets(&outcome.message),
            context_used: outcome.context_used,
            context_window: outcome.context_window,
            stop_reason: outcome.stop_reason,
        })
    }

    /// Render the single memory into the file the agent reads on startup
    /// (`CLAUDE.md` / `AGENTS.md` / `GEMINI.md`), unless the user has taken
    /// that file over by hand. Best-effort — a projection failure never
    /// blocks a turn.
    fn project_memory(&self, agent_name: &str) {
        let target = match agent_name.to_lowercase() {
            n if n.contains("claude") => AgentFile::Claude,
            n if n.contains("gemini") => AgentFile::Gemini,
            _ => AgentFile::Codex,
        };
        // Instruction files in the user's repo are off by default: the agent
        // listed them as project files, `git status` showed them, and every
        // fact in them already reaches the agent in the prompt (memory and
        // task state ride in `assemble_context`; the first turn carries
        // memory in `first_turn_prompt`). Skills still go where the loaders
        // look — they cannot reach an agent any other way.
        if !memory_files_enabled() {
            self.project_skills(&skills::discover(self.project_dir()), target == AgentFile::Claude);
            // Take back the files Chorus wrote earlier, only while they are
            // still exactly ours (marker present, hash unchanged).
            for f in [AgentFile::Claude, AgentFile::Codex, AgentFile::Gemini] {
                let path = self.cwd.join(f.filename());
                let existing = std::fs::read_to_string(&path).ok();
                if matches!(projector::drift(existing.as_deref()), Drift::Untouched) {
                    let _ = std::fs::remove_file(&path);
                }
            }
            return;
        }
        let path = self.cwd.join(target.filename());

        let existing = std::fs::read_to_string(&path).ok();
        match projector::drift(existing.as_deref()) {
            Drift::Foreign | Drift::Edited => return, // never clobber a human's file
            Drift::Missing | Drift::Untouched => {}
        }

        let project =
            std::fs::read_to_string(self.project_dir().join(".chorus/project.md")).unwrap_or_default();
        let facts = memory::top(self.mem_store().conn(), 1, 24)
            .map(|f| memory::render(&f))
            .unwrap_or_default();
        let task = self.task_state().map(|t| t.render()).unwrap_or_default();

        // Skills are projected as real files where each agent's loader looks:
        // `.claude/skills/` for Claude, `.agents/skills/` for Codex and
        // Antigravity. No index in the instruction file any more — both
        // loaders read name + description themselves, so an index would pay
        // for the same skills twice.
        let found = skills::discover(self.project_dir());
        self.project_skills(&found, target == AgentFile::Claude);
        let skill_index = String::new();

        if project.trim().is_empty()
            && facts.trim().is_empty()
            && task.trim().is_empty()
            && skill_index.trim().is_empty()
        {
            return; // nothing to project yet
        }

        let out = projector::render(
            target,
            &Projection {
                project,
                facts,
                task_state: task,
                skills: skill_index,
            },
        );
        let _ = std::fs::write(&path, out);
    }

    /// Write each skill where the agent's loader will find it
    /// (`.claude/skills/` for Claude, `.agents/skills/` for Codex/Antigravity).
    ///
    /// Same contract as the instruction files: our copies carry the generated
    /// marker, and a skill the user wrote (or edited) by hand under
    /// `.claude/skills/` is left exactly as it is. Overwriting someone's own
    /// skill because a file of ours happens to share its name would be the
    /// worst kind of "one set of skills".
    fn project_skills(&self, found: &[skills::Skill], claude: bool) {
        for k in found {
            let path = self.cwd.join(if claude { k.claude_path() } else { k.agents_path() });
            let existing = std::fs::read_to_string(&path).ok();
            match projector::drift_raw(existing.as_deref()) {
                Drift::Foreign | Drift::Edited => continue,
                Drift::Missing | Drift::Untouched => {}
            }
            if let Some(dir) = path.parent() {
                if std::fs::create_dir_all(dir).is_err() {
                    continue;
                }
            }
            let _ = std::fs::write(&path, projector::render_raw(&k.body));
        }
    }

    fn persist_outcome(
        &self,
        outcome: &TurnOutcome,
        agent_actor: i64,
        parent: i64,
    ) -> Result<Vec<i64>> {
        let c = self.store.conn();
        // Provider subagents first, so the parent's spawn and result events
        // can name the child session their transcript lives in.
        let children = self.persist_provider_children(outcome, agent_actor)?;
        let mut seqs = Vec::new();
        // The bridge's turn cost goes on one event only, or the session total
        // would count it once per message.
        let mut cost = outcome.cost_usd;
        for ev in &outcome.events {
            let (kind, body) = event_row(ev, &children);
            let mut ne =
                NewEvent::new(self.sess, kind, agent_actor, mask_secrets(&body)).parent(parent);
            if matches!(ev, AgentEvent::Message(_)) {
                ne.tok_out = outcome.context_used;
                ne.model_id = outcome.model.clone();
                ne.cost_usd = cost.take();
            }
            seqs.push(ledger::append(c, &ne)?);
        }
        self.close_intents(outcome);
        // Bridges report context pressure, not an in/out split, so the token
        // columns stay at what is known (nothing yet); cost adds to the total.
        usage::record_turn(
            c,
            self.sess,
            outcome.context_used,
            outcome.context_window,
            0,
            0,
            outcome.cost_usd,
        )?;
        seqs.extend(self.flush_loop_notes());
        self.account_memory(outcome);
        // The agent's own plan is the task list the shell shows (the ACP
        // `plan` frame replaces the whole list each time, so the last one
        // wins). It goes through the same checklist as `chorus_update_checklist`.
        if let Some(plan) = &outcome.plan {
            let items: Vec<chorus_core::agent_control::ChecklistItem> = plan
                .iter()
                .map(|e| chorus_core::agent_control::ChecklistItem {
                    text: mask_secrets(&e.content),
                    done: e.status == "completed",
                    in_progress: e.status == "in_progress",
                })
                .collect();
            chorus_core::agent_control::update_checklist(c, self.sess, &items)?;
        }
        // Speed for the metrics strip: what the agent streamed over the time
        // it spent streaming. Memory only.
        let streamed = outcome
            .events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Message(m) => Some(m.as_str()),
                _ => None,
            })
            .chain(std::iter::once(outcome.thoughts.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
        crate::metrics::record_speed(&self.store_key(), self.sess, &streamed, outcome.stream_ms);
        crate::metrics::record_timing(&self.store_key(), self.sess, outcome.ttft_ms, outcome.prompt_usage.as_ref());
        if let Some(&last) = seqs.last() {
            self.announce(last);
        }
        Ok(seqs)
    }

    /// Close the intents of this turn that reported back: a done mark for a
    /// call that went through, a failed mark for one that did not. Whatever
    /// has no result stays open, which is how a handoff knows it may be
    /// half-done.
    fn close_intents(&self, outcome: &TurnOutcome) {
        let open: Vec<(String, i64)> = self
            .open_intents
            .lock()
            .map(|mut o| std::mem::take(&mut *o))
            .unwrap_or_default();
        if open.is_empty() {
            return;
        }
        let c = self.store.conn();
        let Ok(who) = actor::intern(c, "chorus", "system") else {
            return;
        };
        let mut open = open;
        for ev in &outcome.events {
            let AgentEvent::ToolResult { title, status, .. } = ev else {
                continue;
            };
            let Some(i) = open.iter().position(|(t, _)| t == title) else {
                continue;
            };
            let (_, intent) = open.remove(i);
            let body = chorus_core::journal::done_body(intent, chorus_core::journal::status_ok(status));
            if let Ok(seq) = ledger::append(c, &NewEvent::new(self.sess, EventKind::Decision, who, body)) {
                self.announce(seq);
            }
        }
        // A call that never reported stays open in the ledger, which is
        // where the next handoff reads it.
    }

    /// A turn was stopped or cut off, but the work before that happened: it is
    /// on disk, so it has to be in the thread and in what the next agent reads.
    /// Best-effort: the turn's own error is the one worth reporting.
    fn keep_partial(&self, agent_actor: i64, parent: i64) {
        let partial = self.partial_turn.lock().ok().and_then(|mut p| p.take());
        if let Some(partial) = partial.filter(|p| !p.events.is_empty()) {
            if let Err(e) = self.persist_outcome(&partial, agent_actor, parent) {
                eprintln!("chorus: could not keep the unfinished turn: {e:#}");
            }
        }
        if chorus_acp::was_cancelled() {
            self.note_stopped();
        }
    }

    /// Say in the thread that the person stopped the turn, so a cut-off
    /// answer does not read as a finished one, to them or to the next agent.
    fn note_stopped(&self) {
        if let Ok(mut notes) = self.loop_notes.lock() {
            notes.push(STOPPED_NOTE.to_string());
        }
        self.flush_loop_notes();
    }

    /// Write the loop guard's notices to the ledger as messages from
    /// "chorus", not from the agent: the agent did not say them, and the next
    /// agent should read them as what the harness observed.
    fn flush_loop_notes(&self) -> Vec<i64> {
        let notes: Vec<String> = self
            .loop_notes
            .lock()
            .map(|mut n| std::mem::take(&mut *n))
            .unwrap_or_default();
        if notes.is_empty() {
            return Vec::new();
        }
        let c = self.store.conn();
        let Ok(who) = actor::intern(c, "chorus", "system") else {
            return Vec::new();
        };
        let seqs: Vec<i64> = notes
            .iter()
            .filter_map(|n| {
                ledger::append(c, &NewEvent::new(self.sess, EventKind::Msg, who, n.clone())).ok()
            })
            .collect();
        if let Some(&last) = seqs.last() {
            self.announce(last);
        }
        seqs
    }

    /// Store each provider subagent of the turn as its own `kind=provider`
    /// child session with its whole transcript. The parent keeps only the
    /// spawn and the final result (its [`AgentEvent::SubagentState`]), which
    /// is all its assembled context ever needs; a nested child hangs under
    /// the child that launched it. Returns bridge key → child session id.
    fn persist_provider_children(
        &self,
        outcome: &TurnOutcome,
        agent_actor: i64,
    ) -> Result<std::collections::HashMap<String, i64>> {
        use chorus_core::agent_control::{record_provider_subagent, SubagentStatus};
        let c = self.store.conn();
        let mut sessions = std::collections::HashMap::new();
        // `children` is in spawn order, so a parent is always recorded first.
        for child in &outcome.children {
            let parent_sess = sessions
                .get(&child.parent_session_id)
                .copied()
                .unwrap_or(self.sess);
            let status =
                SubagentStatus::from_str(&child.state).unwrap_or(SubagentStatus::Completed);
            let sub = record_provider_subagent(
                c,
                parent_sess,
                &child.name,
                &child.task,
                status,
                (!child.message.is_empty()).then_some(child.message.as_str()),
            )?;
            let Some(child_sess) = sub.child_sess else {
                continue;
            };
            sessions.insert(child.session_id.clone(), child_sess);
            let mut prev: Option<i64> = None;
            if !child.task.is_empty() {
                // What the child was asked, as the parent agent said it.
                let ne = NewEvent::new(
                    child_sess,
                    EventKind::Msg,
                    agent_actor,
                    mask_secrets(&child.task),
                );
                prev = Some(ledger::append(c, &ne)?);
            }
            for ev in &child.events {
                let (kind, body) = event_row(ev, &sessions);
                let mut ne = NewEvent::new(child_sess, kind, agent_actor, mask_secrets(&body));
                if let Some(p) = prev {
                    ne = ne.parent(p);
                }
                prev = Some(ledger::append(c, &ne)?);
            }
            // Claude's answer is the `Task` tool's result, which need not be
            // the child's last chunk of prose; the child's own transcript
            // ends with what it handed back.
            let last_msg = child.events.iter().rev().find_map(|e| match e {
                AgentEvent::Message(m) => Some(m.trim()),
                _ => None,
            });
            if !child.message.trim().is_empty() && last_msg != Some(child.message.trim()) {
                let mut ne = NewEvent::new(
                    child_sess,
                    EventKind::Msg,
                    agent_actor,
                    child.message.clone(),
                );
                if let Some(p) = prev {
                    ne = ne.parent(p);
                }
                ledger::append(c, &ne)?;
            }
        }
        Ok(sessions)
    }

    /// Tell the shell this session's ledger now reaches `seq`. A hint only:
    /// the shell pulls the rows itself on its read-only handle.
    /// Let agents see and drive this Mac through the `computer` MCP tool.
    /// What each turn may then do follows its policy (`computer_access`).
    pub fn set_computer_use(&mut self, on: bool) {
        self.computer_use = on;
        computer::set_enabled(self.store.conn(), self.sess, on);
    }

    /// Claude uses the user's Chrome through its own extension (Settings).
    pub fn set_claude_chrome(&mut self, on: bool) {
        self.claude_chrome = on;
    }

    /// Allow Claude Code's own auto memory instead of switching it off
    /// (Settings › off by default; see `provider_memory_env`).
    pub fn set_claude_auto_memory(&mut self, on: bool) {
        self.claude_auto_memory = on;
    }

    /// Hide `.env*` and key files from the agent (Settings › on by default).
    pub fn set_hide_secret_files(&mut self, on: bool) {
        self.hide_secret_files = on;
    }

    /// Every folder of the session's project. The working directory itself,
    /// duplicates and folders that do not exist are dropped.
    pub fn set_project_folders(&mut self, folders: &[PathBuf]) {
        let own = self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone());
        let mut keep: Vec<PathBuf> = Vec::new();
        for f in folders {
            let Ok(c) = f.canonicalize() else { continue };
            if c != own && c.is_dir() && !keep.contains(&c) {
                keep.push(c);
            }
        }
        // A copy is there so that its session and the ones in the project
        // write apart; it reads the project's folders and changes only itself.
        self.read_folders = Vec::new();
        if let Some(project) = &self.copy_of {
            keep.retain(|f| f != project);
            self.read_folders = std::mem::take(&mut keep);
        }
        self.project_folders = keep;
        chorus_core::variants::set_roots(self.store.conn(), self.sess, self.image_roots());
        chorus_core::browser::set_roots(self.store.conn(), self.sess, self.image_roots());
    }

    /// Where an agent may point `chorus_offer_variants` at an image: the
    /// working directory first, then the project's other folders.
    fn image_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone())];
        roots.extend(self.project_folders.iter().cloned());
        roots
    }

    pub fn project_folders(&self) -> &[PathBuf] {
        &self.project_folders
    }

    /// Who answers `chorus_ask_user` for this session. Unlike the computer
    /// asker it outlives a turn: a question is not a permission, so it works
    /// in "allow everything" turns too.
    pub fn set_question_asker(&self, asker: Option<chorus_core::ask_user::Asker>) {
        chorus_core::ask_user::set_asker(self.store.conn(), self.sess, asker);
    }

    /// Who types in a credential when an agent calls `chorus_request_secret`.
    /// The value goes straight to the vault; the agent only learns a name.
    pub fn set_secret_asker(&self, asker: Option<chorus_core::request_secret::Asker>) {
        chorus_core::request_secret::set_asker(
            self.store.conn(),
            self.sess,
            &secrets::project_scope(self.project_dir()),
            asker,
        );
    }

    /// Who picks when an agent calls `chorus_offer_variants`.
    pub fn set_variants_asker(&self, asker: Option<chorus_core::variants::Asker>) {
        chorus_core::variants::set_asker(self.store.conn(), self.sess, self.image_roots(), asker);
    }

    /// The shell's browser, for the agent's `browser` tool.
    pub fn set_browser(&self, driver: Option<chorus_core::browser::Driver>) {
        chorus_core::browser::set_driver(self.store.conn(), self.sess, self.project_dir(), self.image_roots(), driver);
    }

    /// Who answers "may the agent click here?" during an interactive turn.
    pub fn set_computer_asker(&self, asker: Option<computer::Asker>) {
        computer::set_asker(self.store.conn(), self.sess, asker);
    }

    /// What counts as "outside" for this session: anything but its own folders.
    fn taint_judge(&self) -> chorus_core::taint::Judge {
        let mut roots = vec![self.cwd.clone()];
        roots.extend(self.project_folders.iter().chain(&self.copy_of).chain(&self.read_folders).cloned());
        let imported = chorus_core::taint::imported_sessions_exist(self.store.conn()).unwrap_or(false);
        chorus_core::taint::Judge::new(roots, imported)
    }

    /// Which turns of this session read something from outside, derived from
    /// their tool calls in the ledger (`[{"user_seq","last_seq","label"}]`).
    /// A turn runs from a user message to the next one.
    pub fn turn_taints(&self) -> Result<Vec<TurnTaint>> {
        let judge = self.taint_judge();
        let mut out = Vec::new();
        let mut open: Option<(i64, Vec<String>, i64)> = None;
        let flush = |open: Option<(i64, Vec<String>, i64)>, out: &mut Vec<TurnTaint>| {
            if let Some((user_seq, calls, last_seq)) = open {
                if let Some(t) = judge.taint_of_bodies(calls.iter().map(String::as_str)) {
                    out.push(TurnTaint { user_seq, last_seq, label: t.label(), sources: t.sources });
                }
            }
        };
        // Bodies only for tool calls: the rest of a long session is not read.
        let c = self.store.conn();
        let own_only = is_chorus_child(&self.store, self.sess);
        for e in ledger::history(c, self.sess, 10_000)? {
            if own_only && e.sess != self.sess {
                continue;
            }
            if e.kind == EventKind::Msg && e.actor == self.user {
                flush(open.take(), &mut out);
                open = Some((e.seq, Vec::new(), e.seq));
                continue;
            }
            if let Some((_, calls, last)) = open.as_mut() {
                *last = e.seq;
                if e.kind == EventKind::ToolCall {
                    calls.push(ledger::body(c, &e)?);
                } else if e.kind == EventKind::Decision {
                    if let Some(host) = ledger::body(c, &e)?.strip_prefix(chorus_core::journal::BROWSED) {
                        calls.push(format!("fetch: {host}"));
                    }
                }
            }
        }
        flush(open.take(), &mut out);
        Ok(out)
    }

    /// A turn that promises not to change anything (plan mode, read-only,
    /// the orchestrator's own turn) may only look; "allow" may act.
    fn computer_access(&self, policy: Policy) -> computer::Access {
        if !self.computer_use {
            computer::Access::Off
        } else if self.plan_turn || self.lead_policy.is_some() || policy.restrictive() {
            computer::Access::Look
        } else if self.auto_asker.is_some() {
            computer::Access::Ask
        } else {
            computer::Access::Act
        }
    }

    /// The same promise for the browser, which is always there to look with.
    fn browser_access(&self, policy: Policy) -> chorus_core::browser::Access {
        if self.plan_turn || self.lead_policy.is_some() || policy.restrictive() {
            chorus_core::browser::Access::Look
        } else {
            chorus_core::browser::Access::Act
        }
    }

    /// Remember the workspace as it was when the user sent `seq` — the turn
    /// guard taken just before it — so the message can later be rewound to.
    /// A failed bind only costs that message its code rewind; never the turn.
    fn mark_rewind_point(&self, seq: i64, text: &str) {
        let Some(sha) = self.last_turn_guard.as_deref().filter(|s| !s.is_empty()) else {
            return;
        };
        let label: String = text.chars().take(80).collect();
        if let Err(e) = CheckpointDag::bind(&self.store, self.sess, seq, sha, &label) {
            eprintln!("chorus: no rewind point for message {seq}: {e}");
        }
    }

    /// Go back to just before the user's message `seq`. With `conversation`,
    /// the chat continues in a fork that ends right before it — nothing is
    /// deleted and the original stays one click away (rule 2.2). With `code`,
    /// the workspace returns to how it was when that message was sent, after
    /// a snapshot of the current tree so the rewind itself can be undone.
    pub fn rewind_before(
        &mut self,
        seq: i64,
        code: bool,
        conversation: bool,
    ) -> Result<RewindReport> {
        anyhow::ensure!(code || conversation, "nothing to rewind");
        let c = self.store.conn();
        let hist = ledger::history(c, self.sess, 1_000_000)?;
        let i = hist
            .iter()
            .position(|e| e.seq == seq)
            .context("that message is not in this session")?;
        let ev = &hist[i];
        anyhow::ensure!(
            ev.kind == EventKind::Msg && ev.actor == self.user,
            "only a message the user sent can be rewound to"
        );
        let text = ledger::body(c, ev)?;

        let (mut backup, mut code_restored) = (None, false);
        if code {
            let ck = self
                .checkpoint
                .as_ref()
                .context("this workspace has no shadow repo, so its files cannot be rewound")?;
            let rec = CheckpointDag::get_turn_checkpoint(&self.store, seq)?.context(
                "no file snapshot for this message (sent before rewind existed) — \
                 rewind the conversation only",
            )?;
            let _folder = crate::turns::hold(&self.store_key(), self.sess, &[&self.cwd])?;
            backup = Some(ck.snapshot("before rewind")?);
            ck.restore(&rec.commit_sha)?;
            code_restored = true;
        }

        if !conversation {
            return Ok(RewindReport {
                session_id: self.sess,
                text,
                code_restored,
                backup,
            });
        }
        // Fork right before the message; seqs are global, so the previous
        // event may live in a parent session and the fork still reads it.
        let at = if i > 0 { hist[i - 1].seq } else { seq - 1 };
        let title: String = c
            .query_row(
                "SELECT title FROM session WHERE id = ?1",
                [self.sess],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let fork = ledger::fork(c, self.sess, at, &format!("{title} (ย้อนกลับ)"))?;
        Ok(RewindReport {
            session_id: fork,
            text,
            code_restored,
            backup,
        })
    }

    /// Say who is on it: Orchestra picks its lead, and a relay moves on.
    fn answering(&self, agent: &str) {
        chorus_core::agent_control::note_answering(self.store.conn(), self.sess, agent);
        chorus_acp::push(&self.store_key(), self.sess, 0, "agent", agent);
    }

    fn announce(&self, seq: i64) {
        chorus_acp::push(&self.store_key(), self.sess, seq, "events", "");
    }

    /// Newest seq written in this session (0 = none).
    fn head_seq(&self) -> i64 {
        head_seq(&self.store, self.sess)
    }

    /// A read-only view of this session for the shell's second handle: it
    /// pulls deltas, usage and the live diff while a turn holds this one.
    /// Opening it touches nothing — no snapshot, no migration.
    pub fn reader(&self) -> Result<SessionReader> {
        let path = self
            .store
            .conn()
            .path()
            .filter(|p| !p.is_empty())
            .context("reader needs a file-backed store")?
            .to_string();
        Ok(SessionReader {
            store: Store::open_read_only(Path::new(&path)).context("open read-only store")?,
            sess: self.sess,
            checkpoint: Checkpoint::open(&self.cwd).ok(),
            base_ckpt: self.base_ckpt.clone(),
        })
    }

    /// The actor name of the most recent non-user event, if any.
    fn last_agent(&self) -> Option<String> {
        let c = self.store.conn();
        let events = ledger::history(c, self.sess, 200).ok()?;
        events
            .iter()
            .rev()
            .filter(|e| e.actor != self.user)
            .find_map(|e| actor::name(c, e.actor).ok())
    }

    /// The whole session, oldest first, as `(seq, kind name, actor name,
    /// body)` — the shape the FFI/UI wants without exposing core types.
    pub fn transcript_labeled(&self) -> Result<Vec<LabeledEvent>> {
        self.events_since(0)
    }

    /// Labeled events with `seq > after` — the delta a UI polls for so it
    /// only ever pulls what it hasn't seen.
    pub fn events_since(&self, after: i64) -> Result<Vec<LabeledEvent>> {
        labeled_since(&self.store, self.sess, after)
    }

    /// The whole session so far, oldest first, with bodies resolved.
    pub fn transcript(&self) -> Result<Vec<(chorus_core::Event, String)>> {
        let c = self.store.conn();
        let own_only = is_chorus_child(&self.store, self.sess);
        let events = ledger::history(c, self.sess, 10_000)?;
        events
            .into_iter()
            .filter(|e| !own_only || e.sess == self.sess)
            .map(|e| {
                let body = ledger::body(c, &e)?;
                Ok((e, body))
            })
            .collect()
    }

    /// Hand over with no human input at all: goal, done, pending and constraints
    /// come from `task_state()`, the diff from the checkpoint. This is the whole
    /// point of keeping task state in the ledger — the user should never have to
    /// retype what the app already knows.
    ///
    /// Reason is `HandoffReason::Manual` — a deliberate switch with no forced
    /// cause, which is exactly what a one-click handoff is: nobody hit a limit,
    /// the user just wants a different agent on it.
    pub fn handoff_auto(
        &mut self,
        to: &str,
        provider: &str,
        policy: Policy,
    ) -> Result<HandoffResult> {
        let ts = self.task_state()?;
        self.handoff(
            to,
            provider,
            HandoffReason::Manual,
            &ts.goal,
            ts.done,
            ts.pending,
            ts.constraints,
            String::new(),
            policy,
        )
    }
}

/// Stop reasons that mean the agent hit its own limit mid-answer — relay
/// onward. A `cancelled` (a denied permission) is a real outcome, not this.
/// A turn whose whole answer is the provider refusing its model (see
/// [`chorus_core::handoff::is_refused_configuration`]).
fn refused(message: &str) -> bool {
    chorus_core::handoff::is_refused_configuration(message)
}

fn is_transient_stop(stop: &str) -> bool {
    matches!(stop, "max_tokens" | "context_exhausted" | "error")
}

/// `(seq, kind name, actor name, body, model id, cost_usd)` — the row shape the FFI
/// and UI want without exposing core types.
pub type LabeledEvent = (
    i64,
    &'static str,
    String,
    String,
    Option<String>,
    Option<f64>,
);

/// Events in `sess`'s history (fork chain included) with `seq > after`.
/// Filters before resolving bodies, so a delta pull never decompresses the
/// blobs of rows the caller already has.
fn labeled_since(store: &Store, sess: i64, after: i64) -> Result<Vec<LabeledEvent>> {
    let c = store.conn();
    let mut out = Vec::new();
    let own_only = is_chorus_child(store, sess);
    for e in ledger::history(c, sess, 10_000)? {
        if e.seq <= after || (own_only && e.sess != sess) {
            continue;
        }
        let body = ledger::body(c, &e)?;
        let actor = actor::name(c, e.actor).unwrap_or_else(|_| "?".into());
        out.push((
            e.seq,
            kind_name(e.kind),
            actor,
            body,
            e.model_id,
            e.cost_usd,
        ));
    }
    Ok(out)
}

/// A Chorus subagent's session forks from its lead so its *context* carries
/// the lead's history, but the sub-session view shows only what the child did.
/// Compare forks and user forks are not children and keep their full chain.
fn is_chorus_child(store: &Store, sess: i64) -> bool {
    store.conn().query_row(
        "SELECT 1 FROM subagent WHERE child_sess = ?1 AND kind = 'chorus'",
        [sess],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

fn head_seq(store: &Store, sess: i64) -> i64 {
    store
        .conn()
        .query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM event WHERE sess = ?1",
            [sess],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
}

/// The shell's second handle onto one session: read-only SQLite (WAL lets it
/// read while the turn writes on the [`Session`]'s connection) plus the shadow
/// repo for a diff that never writes the shared index. Nothing here writes,
/// so it can live on its own thread beside a running turn (CLAUDE.md 7.7).
pub struct SessionReader {
    store: Store,
    sess: i64,
    checkpoint: Option<Checkpoint>,
    base_ckpt: String,
}

impl SessionReader {
    /// For a session that need not be open. No diff when it has no base yet.
    pub fn open(db: &Path, sess: i64) -> Result<Self> {
        let store = Store::open_read_only(db).context("open read-only store")?;
        let cwd: String =
            store.conn().query_row("SELECT cwd FROM session WHERE id = ?1", [sess], |r| r.get(0)).context("no such session")?;
        let base = usage::review_base(store.conn(), sess)?;
        Ok(Self {
            checkpoint: base.as_ref().and_then(|_| Checkpoint::open(Path::new(&cwd)).ok()),
            base_ckpt: base.unwrap_or_default(),
            store,
            sess,
        })
    }

    pub fn session_id(&self) -> i64 {
        self.sess
    }

    /// The delta since `after` — what a push said is waiting.
    pub fn events_since(&self, after: i64) -> Result<Vec<LabeledEvent>> {
        labeled_since(&self.store, self.sess, after)
    }

    /// Newest seq in this session (0 = none).
    pub fn head_seq(&self) -> i64 {
        head_seq(&self.store, self.sess)
    }

    pub fn usage(&self) -> Result<Option<usage::SessionUsage>> {
        Ok(usage::last_known(self.store.conn(), self.sess)?)
    }

    pub fn review_base(&self) -> String {
        usage::review_base(self.store.conn(), self.sess)
            .ok()
            .flatten()
            .unwrap_or_else(|| self.base_ckpt.clone())
    }

    /// Same patch as [`Session::working_diff`], staged in a private index.
    pub fn working_diff(&self) -> String {
        self.working_diff_scoped("session", false)
    }

    pub fn working_diff_scoped(&self, _scope: &str, include_projected: bool) -> String {
        let base = self.review_base();
        self.checkpoint
            .as_ref()
            .and_then(|ck| ck.peek_diff_since_user_opts(&base, include_projected).ok())
            .unwrap_or_default()
    }

    pub fn diff_stats(
        &self,
        _scope: &str,
        include_projected: bool,
    ) -> Result<chorus_core::checkpoint::DiffSummaryReport> {
        let base = self.review_base();
        let ck = self.checkpoint.as_ref().context("no shadow repo")?;
        Ok(ck.peek_diff_file_stats(&base, include_projected)?)
    }

    pub fn file_diff(&self, _scope: &str, path: &str) -> Result<String> {
        let base = self.review_base();
        let ck = self.checkpoint.as_ref().context("no shadow repo")?;
        Ok(ck.peek_file_diff(&base, path)?)
    }
}

fn kind_name(k: EventKind) -> &'static str {
    match k {
        EventKind::Msg => "msg",
        EventKind::ToolCall => "tool_call",
        EventKind::ToolResult => "tool_result",
        EventKind::Diff => "diff",
        EventKind::Decision => "decision",
        EventKind::Handoff => "handoff",
        EventKind::Summary => "summary",
    }
}

/// A minimal unified diff for the ledger. Not a patch tool — just enough
/// that the change is legible and `handoff::files_touched` can find the path.
fn render_diff(path: &str, old: &str, new: &str) -> String {
    let mut s = format!("--- {path}\n+++ {path}\n");
    for line in old.lines() {
        s.push_str("- ");
        s.push_str(line);
        s.push('\n');
    }
    for line in new.lines() {
        s.push_str("+ ");
        s.push_str(line);
        s.push('\n');
    }
    s.truncate(s.trim_end().len());
    s
}

/// One row of the session picker. Deliberately not `Session::list` — it
/// carries no shadow-git handle, no MCP server, nothing that costs anything
/// to open, because `list_sessions` opens the store *once* for however many
/// rows it returns, not a `Session` per row.
pub struct SessionSummary {
    pub id: i64,
    pub title: String,
    pub cwd: String,
    pub started_ms: i64,
    /// `t` of the newest event (an offset in ms from `started_ms`), or 0
    /// when the session has no events yet.
    pub last_ms: i64,
    pub events: i64,
    /// Distinct actor names that are not "user", in first-seen order —
    /// which agents actually spoke in this session, not which ones a UI
    /// might let the user pick.
    pub agents: Vec<String>,
    /// The first user message, clipped to ~90 chars — enough to tell
    /// sessions apart at a glance in a list. Empty if nobody has said
    /// anything yet.
    pub goal: String,
    pub forked_from: Option<i64>,
    pub cost_usd: Option<f64>,
    /// `cwd` is the session's own copy of the project.
    pub copy: bool,
}

/// List every session in `db`, newest activity first. Two SQL statements
/// total, regardless of how many sessions or events exist: one aggregate
/// (event count + newest `t` per session) and one ordered scan of `event`
/// joined to `actor` that builds every session's agent list and goal in a
/// single pass. Opening a `Session` — and its shadow-git checkpoint, MCP
/// listener — per row would make a picker screen the slowest thing in the
/// app; this function exists so it never has to.
/// Rename a session in a store, without opening it.
pub fn rename_session(db: &Path, id: i64, title: &str) -> Result<()> {
    let store = Store::open(db).context("open store")?;
    Ok(ledger::rename_session(
        store.conn(),
        id,
        &mask_secrets(title),
    )?)
}

/// The folder of session `id` when it is a copy no other session uses (a
/// rewound chat goes on in the same copy as the one it came from).
fn own_copy(store: &Store, id: i64) -> Result<Option<PathBuf>> {
    let c = store.conn();
    let Ok(cwd) = c.query_row("SELECT cwd FROM session WHERE id = ?1", [id], |r| r.get::<_, String>(0)) else {
        return Ok(None);
    };
    let others: i64 = c.query_row(
        "SELECT COUNT(*) FROM session WHERE cwd = ?1 AND id <> ?2
         AND id NOT IN (SELECT child_sess FROM subagent WHERE parent_sess = ?2 AND child_sess IS NOT NULL)",
        (&cwd, id),
        |r| r.get(0),
    )?;
    let cwd = PathBuf::from(cwd);
    Ok((others == 0 && chorus_core::session_copy::origin(&cwd).is_some()).then_some(cwd))
}

/// Files that exist only in the copy of session `id` and go with it when the
/// session is deleted. Empty for a session without a copy of its own.
pub fn unmerged_files(db: &Path, id: i64) -> Result<Vec<String>> {
    let store = Store::open(db).context("open store")?;
    match own_copy(&store, id)? {
        Some(cwd) => unmerged(&cwd),
        None => Ok(Vec::new()),
    }
}

fn unmerged(copy: &Path) -> Result<Vec<String>> {
    let s = chorus_core::session_copy::status(copy)?;
    Ok(s.files.into_iter().chain(s.left_out).collect())
}

/// Delete a session from a store (see [`ledger::delete_session`]) and the copy
/// it worked in. Refuses while the copy holds work the project does not have,
/// unless `force`.
pub fn delete_session(db: &Path, id: i64, force: bool) -> Result<()> {
    let store = Store::open(db).context("open store")?;
    let copy = own_copy(&store, id)?;
    if let (Some(cwd), false) = (&copy, force) {
        let files = unmerged(cwd)?;
        anyhow::ensure!(files.is_empty(), "สำเนาของ session นี้มีงานที่ยังไม่ได้รวม: {}", files.join(", "));
    }
    ledger::delete_session(store.conn(), id)?;
    if let Some(cwd) = copy {
        remove_copy(&cwd)?;
    }
    Ok(())
}

fn remove_copy(cwd: &Path) -> Result<()> {
    let data = chorus_core::project_data::data_dir(cwd);
    chorus_core::session_copy::remove(cwd).context("ลบสำเนาไม่ได้")?;
    // Normally inside the copy; `CHORUS_DATA_DIR` puts it elsewhere.
    if data.is_dir() {
        let _ = std::fs::remove_dir_all(data);
    }
    Ok(())
}

/// Delete sessions nobody used and their copies (see
/// [`chorus_core::session_cleanup`]). One whose copy holds files is kept.
pub fn delete_empty_sessions(db: &Path, keep: &[i64]) -> Result<Vec<i64>> {
    use chorus_core::session_cleanup as cleanup;
    let store = Store::open(db).context("open store")?;
    let c = store.conn();
    let mut keep = keep.to_vec();
    let mut copies = Vec::new();
    for id in cleanup::empty_sessions(c, &keep)? {
        if let Some(cwd) = own_copy(&store, id)? {
            if unmerged(&cwd).is_ok_and(|f| f.is_empty()) {
                copies.push((id, cwd));
            } else {
                keep.push(id);
            }
        }
    }
    let gone = cleanup::delete_empty_sessions(c, &keep)?;
    for (_, cwd) in copies.iter().filter(|(id, _)| gone.contains(id)) {
        let _ = remove_copy(cwd);
    }
    Ok(gone)
}

pub fn list_sessions(db: &Path) -> Result<Vec<SessionSummary>> {
    let store = Store::open(db).context("open store")?;
    let c = store.conn();

    struct Base {
        id: i64,
        title: String,
        cwd: String,
        started_ms: i64,
        forked_from: Option<i64>,
        events: i64,
        last_ms: i64,
        cost_usd: Option<f64>,
    }

    let mut bases = Vec::new();
    {
        // `event.t` is an offset in ms from *that session's own*
        // `started_ms` (see ledger::append) — comparing it raw across
        // sessions started at different times would rank an old session
        // with a large offset above a genuinely more recent one. Sort by
        // absolute activity time (`started_ms + last_ms`) instead; the
        // `last_ms` column returned to callers stays the session-relative
        // offset the rest of the codebase expects.
        let mut stmt = c.prepare(
            "SELECT s.id, s.title, s.cwd, s.started_ms, s.forked_from, \
             COUNT(e.seq) AS events, COALESCE(MAX(e.t), 0) AS last_ms, \
             u.cost_usd \
             FROM session s LEFT JOIN event e ON e.sess = s.id \
             LEFT JOIN session_usage u ON u.sess = s.id \
             GROUP BY s.id \
             ORDER BY (s.started_ms + COALESCE(MAX(e.t), 0)) DESC, s.started_ms DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            bases.push(Base {
                id: r.get(0)?,
                title: r.get(1)?,
                cwd: r.get(2)?,
                started_ms: r.get(3)?,
                forked_from: r.get(4)?,
                events: r.get(5)?,
                last_ms: r.get(6)?,
                cost_usd: r.get(7)?,
            });
        }
    }

    // One pass over every event, ordered so "first-seen" and "first user
    // message" both fall out for free without a second per-session query.
    let mut per_sess: std::collections::HashMap<i64, (Vec<String>, Option<String>)> =
        std::collections::HashMap::new();
    {
        let mut stmt = c.prepare(
            "SELECT e.sess, e.kind, a.name, e.body, e.blob \
             FROM event e JOIN actor a ON a.id = e.actor \
             ORDER BY e.sess, e.seq",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let sess: i64 = row.get(0)?;
            let kind: i64 = row.get(1)?;
            let actor_name: String = row.get(2)?;
            let body: Option<String> = row.get(3)?;
            let blob: Option<String> = row.get(4)?;
            let entry = per_sess.entry(sess).or_default();
            if actor_name != "user" {
                push_unique(&mut entry.0, &actor_name);
            } else if entry.1.is_none() && EventKind::from_i64(kind) == Some(EventKind::Msg) {
                let text = match body {
                    Some(b) => b,
                    None => match blob {
                        Some(id) => chorus_core::blob::get_text(c, &chorus_core::BlobId(id))?,
                        None => String::new(),
                    },
                };
                entry.1 = Some(clip(&text, 90));
            }
        }
    }

    // Most rows share the project folder: look each folder up once.
    let mut copies: std::collections::HashMap<String, bool> = Default::default();
    let mut is_copy = |cwd: &str| -> bool {
        *copies
            .entry(cwd.to_string())
            .or_insert_with(|| chorus_core::session_copy::origin(Path::new(cwd)).is_some())
    };

    Ok(bases
        .into_iter()
        .map(|b| {
            let (agents, goal) = per_sess.remove(&b.id).unwrap_or_default();
            SessionSummary {
                id: b.id,
                title: b.title,
                copy: is_copy(&b.cwd),
                cwd: b.cwd,
                started_ms: b.started_ms,
                last_ms: b.last_ms,
                events: b.events,
                agents,
                goal: goal.unwrap_or_default(),
                forked_from: b.forked_from,
                cost_usd: b.cost_usd,
            }
        })
        .collect())
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    /// The app attaches every session to a project's memory. That must not
    /// swap the session's own MCP server for one without its tools.
    #[test]
    fn attaching_project_memory_keeps_the_sessions_own_mcp_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::create(&dir.path().join("s.db"), dir.path(), "s").unwrap();
        let before = s.mcp.as_ref().unwrap().url().to_string();
        s.set_memory_db(&dir.path().join("project/memory.db")).unwrap();
        assert_eq!(s.mcp.as_ref().unwrap().url(), before);
    }

    #[test]
    fn claude_gets_its_own_mode_names() {
        assert_eq!(claude_mode(Policy::AllowAll.mode_id()), "acceptEdits");
        assert_eq!(claude_mode(Policy::ReadOnly.mode_id()), "default");
        assert_eq!(claude_mode(Policy::DenyAll.mode_id()), "default");
    }

    #[test]
    fn a_session_grant_covers_the_same_request_only() {
        let ask = |tool: &str, kind: &str| PermissionAsk {
            tool: tool.into(),
            kind: kind.into(),
            detail: String::new(),
            prior_tools: Vec::new(),
            tainted_by: None,
        };
        let mut g = PermissionGrants::default();
        assert!(!g.allows(&ask("`git status`", "execute")));
        g.grant(&ask("`git status`", "execute"));
        assert!(g.allows(&ask(" `git status` ", "Execute")));
        assert!(!g.allows(&ask("`git push`", "execute")), "a new command still asks");
        assert!(!g.allows(&ask("`git status`", "edit")));
    }

    #[test]
    fn read_only_never_grants_unknown_or_mixed_permission_kinds() {
        for kind in [
            "read/write",
            "read-write",
            "read_and_delete",
            "thread",
            "execute",
            "",
            "other",
        ] {
            let ask = PermissionAsk {
                tool: "fixture".into(),
                kind: kind.into(),
                detail: "synthetic request".into(),
                prior_tools: Vec::new(),
                tainted_by: None,
            };
            assert_eq!(
                Policy::ReadOnly.decide(&ask),
                Permission::Deny,
                "kind: {kind}"
            );
        }
        for kind in ["read", "READ", "fetch", "search"] {
            let ask = PermissionAsk {
                tool: "fixture".into(),
                kind: kind.into(),
                detail: "synthetic request".into(),
                prior_tools: Vec::new(),
                tainted_by: None,
            };
            assert_eq!(
                Policy::ReadOnly.decide(&ask),
                Permission::Allow,
                "kind: {kind}"
            );
            assert_eq!(Policy::DenyAll.decide(&ask), Permission::Deny);
        }
    }
}

#[cfg(test)]
mod child_tests {
    use super::*;

    #[test]
    fn child_permission_is_never_wider_than_the_parent() {
        assert_eq!(child_policy(Policy::AllowAll, true), Policy::AllowAll);
        assert_eq!(child_policy(Policy::AllowAll, false), Policy::ReadOnly);
        assert_eq!(child_policy(Policy::ReadOnly, true), Policy::ReadOnly);
        assert_eq!(child_policy(Policy::DenyAll, true), Policy::DenyAll);
        assert_eq!(child_policy(Policy::DenyAll, false), Policy::DenyAll);
    }

    #[test]
    fn diff_stat_counts_untracked_files_and_skips_our_own() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.path().join("a.rs"), "one\ntwo\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);

        std::fs::write(dir.path().join("a.rs"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(dir.path().join("new.rs"), "fn x() {}\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".chorus/ckpt")).unwrap();
        std::fs::write(dir.path().join(".chorus/ckpt/HEAD"), "x\n").unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "projected\n").unwrap();

        let (stat, files) = worktree_diff_stat(dir.path());
        assert_eq!(files, vec!["a.rs".to_string(), "new.rs".to_string()]);
        assert_eq!(stat, "2 files changed, 3 insertions(+), 1 deletion(-)");
    }

    #[test]
    fn child_prompt_renders_a_structured_spec() {
        let spec = chorus_core::agent_control::TaskSpec {
            goal: "fix parser".into(),
            files_owned: vec!["src/p.rs".into()],
            done_when: "cargo test".into(),
            ..Default::default()
        };
        let p = child_prompt(None, &spec.encode());
        assert!(p.contains("Goal: fix parser") && p.contains("src/p.rs") && p.contains("cargo test"));
        assert!(!p.contains("spec:"), "the stored marker leaked into the prompt: {p}");
    }

    #[test]
    fn child_prompt_leads_with_the_role() {
        let role = chorus_core::roles::AgentRole::parse(
            "---\nname: r\ndescription: \"d\"\n---\nYou review.",
            "r",
        );
        let p = child_prompt(Some(&role), "check auth");
        assert!(p.ends_with("check auth"), "{p}");
        assert!(p.len() > "check auth".len());
        assert_eq!(child_prompt(None, "t"), "t");
    }
}
