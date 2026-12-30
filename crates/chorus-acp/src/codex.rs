//! A real adapter over the Codex ACP bridge (`@agentclientprotocol/codex-acp`).
//!
//! Spike 1 settled the shape (see CLAUDE.md §7.6 / §8):
//!   - Codex has no native `codex acp`; we drive the npm bridge.
//!   - `session/load` replays history — we ignore the replay, the ledger is
//!     the source of truth.
//!   - Pin `read-only` mode so the model's `on-request` approvals for
//!     anything the sandbox blocks arrive as `session/request_permission`.
//!   - Updates are structured: `tool_call`, `agent_message_chunk`,
//!     `agent_thought_chunk`, `usage_update` — no prose parsing.
//!
//! This module turns one prompt turn into a [`TurnOutcome`]: the text, the
//! tool calls, the token counts, and a `Vec<AgentEvent>` the caller maps
//! onto ledger events. It never touches `chorus-core` — the crate boundary
//! stays one-way.

use crate::{Agent, Inbound, Log};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::io::sink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The published bridge, run through `npx`. Override for a pinned install or
/// a local checkout via `CodexConfig::command`.
pub const DEFAULT_BRIDGE: &[&str] = &["npx", "-y", "@agentclientprotocol/codex-acp"];

/// The Claude bridge. Moved upstream from `@zed-industries/claude-agent-acp`,
/// which stopped at 0.23.1 and knows no model after Opus 4.6.
pub const CLAUDE_BRIDGE: &[&str] = &["npx", "-y", "@agentclientprotocol/claude-agent-acp"];

pub(crate) fn find_binary(name: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        // Relative PATH entries (`.`, `node_modules/.bin`) resolve against the
        // cwd, which may be an untrusted repo.
        for dir in std::env::split_paths(&path_var).filter(|d| d.is_absolute()) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let candidates = [
            home.join(".local/bin").join(name),
            home.join(".cargo/bin").join(name),
            home.join(".bun/bin").join(name),
            home.join(".npm-global/bin").join(name),
            PathBuf::from("/opt/homebrew/bin").join(name),
            PathBuf::from("/usr/local/bin").join(name),
        ];
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// The ACP command for a given agent name. Every one of these speaks the
/// same protocol (`Agent` + this module handle it); they differ only in
/// which process to spawn. An unknown name falls back to the Codex bridge.
///
/// Each can be overridden by environment variable — `CHORUS_CLAUDE_BRIDGE`,
/// `CHORUS_CODEX_BRIDGE`, `CHORUS_ANTIGRAVITY_BRIDGE` — so a package rename (which
/// has already happened once for Claude) or a locally installed binary needs
/// no rebuild. The value is a whitespace-separated command line, e.g.
/// `CHORUS_CLAUDE_BRIDGE="npx -y @agentclientprotocol/claude-agent-acp"`.
///
/// After the override: the copy Chorus installed at a pinned version (see
/// [`crate::bridges`]), one on `PATH`, then `npx`.
pub fn bridge_for(agent_name: &str) -> Vec<String> {
    let n = agent_name.to_lowercase();
    let (env_key, cmd): (&str, &[&str]) = if n.contains("claude") {
        ("CHORUS_CLAUDE_BRIDGE", CLAUDE_BRIDGE)
    } else if n.contains("antigravity") || n.contains("agy") {
        ("CHORUS_ANTIGRAVITY_BRIDGE", &["antigravity-acp"])
    } else {
        ("CHORUS_CODEX_BRIDGE", DEFAULT_BRIDGE)
    };
    if let Ok(v) = std::env::var(env_key) {
        let parts: Vec<String> = v.split_whitespace().map(|s| s.to_string()).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    if let Some(cmd) = crate::bridges::package_for(&n).and_then(|p| p.command()) {
        return cmd;
    }
    if n.contains("claude") {
        for candidate in ["claude-agent-acp", "claude-code-acp"] {
            if let Some(p) = find_binary(candidate) {
                return vec![p.to_string_lossy().to_string()];
            }
        }
    } else if n.contains("antigravity") || n.contains("agy") {
        // The copy built with this app wins over one on PATH: the bridge is
        // ours, not a third-party CLI, and an old install keeps old
        // behaviour silently (a 9 Oct copy in ~/.local/bin still put the
        // prompt in argv and dropped token usage, 18 Oct 2026).
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join("antigravity-acp");
                if candidate.exists() {
                    return vec![candidate.to_string_lossy().to_string()];
                }
            }
        }
        if let Some(p) = find_binary("antigravity-acp") {
            return vec![p.to_string_lossy().to_string()];
        }
        // No cwd-relative `target/*/antigravity-acp` fallback: the process
        // cwd may be a cloned repo, and its committed binary would run as the
        // bridge. Dev builds set CHORUS_ANTIGRAVITY_BRIDGE or install it.
    } else if n.contains("codex") {
        if let Some(p) = find_binary("codex-acp") {
            return vec![p.to_string_lossy().to_string()];
        }
    }
    cmd.iter().map(|s| s.to_string()).collect()
}

/// One decision from the caller's permission engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Allow,
    Deny,
}

/// What the agent is asking permission to do. `tool` is the ACP tool-call
/// title ("Run command", "Edit files", …); `detail` is any reason string.
#[derive(Debug, Clone)]
pub struct PermissionAsk {
    pub tool: String,
    pub kind: String,
    pub detail: String,
    /// `(title, kind)` of every tool call the agent made earlier in this turn
    /// (its subagents' too), in order. Lets the engine tell whether the turn
    /// has already read something from outside before it answers.
    pub prior_tools: Vec<(String, String)>,
    /// Set by the engine, not the bridge: this ask is an action that leaves
    /// the machine (push, PR, a write through an MCP server) in a turn that
    /// has read something from outside. Says why, for the dialog.
    pub tainted_by: Option<String>,
}

/// A structured thing the agent did this turn, ready to become a ledger
/// event. Deliberately small — no ids, no timestamps (the ledger stamps
/// those), no confidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    /// Assistant prose (all `agent_message_chunk`s of the turn, joined).
    Message(String),
    /// A tool the agent invoked.
    ToolCall { title: String, kind: String },
    /// The resolution of a tool call.
    ToolResult {
        title: String,
        status: String,
        /// Exit code, when the bridge reports one in `rawOutput`. ACP has no
        /// standard field for it, so this is best-effort.
        exit: Option<i32>,
        /// What the tool printed (text content or `rawOutput`), capped.
        output: String,
    },
    /// A provider subagent started (Codex `subagent_spawned`, Claude `Task`).
    /// Its own events are in [`TurnOutcome::children`], not here.
    SubagentSpawned {
        session_id: String,
        parent_session_id: String,
        name: String,
        task: String,
    },
    /// The child's terminal state and final result — the only part of the
    /// child the parent's context ever sees.
    SubagentState {
        session_id: String,
        state: String,
        message: String,
    },
    /// A file edit the agent proposed, as a unified-diff-ready triple.
    Diff {
        path: String,
        old: String,
        new: String,
    },
}

/// One entry of an ACP execution plan (`session/update` →
/// `sessionUpdate: "plan"`, agentclientprotocol.com/protocol/v1/agent-plan).
/// `status` is `pending` | `in_progress` | `completed`; `priority` is
/// `high` | `medium` | `low`. An update always carries the *whole* plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
    pub priority: String,
}

/// The result of one `prompt` turn.
///
/// Codex reports usage as cumulative *context* pressure, not a per-turn
/// in/out split — `context_used` of `context_window` — so that's what we
/// surface. The relay logic watches `context_used / context_window` to
/// decide when a handoff for `ContextExhausted` is due.
#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub message: String,
    pub thoughts: String,
    pub events: Vec<AgentEvent>,
    /// Provider subagents that ran inside this turn, in spawn order (a
    /// parent always before its nested children). See [`ChildOutcome`].
    pub children: Vec<ChildOutcome>,
    /// The model selected and reported for this ACP session, when available.
    pub model: Option<String>,
    pub context_used: Option<i64>,
    pub context_window: Option<i64>,
    /// Dollar cost the bridge reported for this turn (`usage_update.cost`,
    /// USD only). Codex sends none; claude-agent-acp sends the SDK's total.
    pub cost_usd: Option<f64>,
    /// The agent's last reported plan of the turn, if it sent one. `None` =
    /// no plan frame at all (an empty `Some` is the agent clearing its plan).
    pub plan: Option<Vec<PlanEntry>>,
    /// Milliseconds the agent spent actually streaming text/thought chunks
    /// (gaps over [`STREAM_GAP_MS`] — tool runs, waiting — are not counted).
    /// With the streamed text this gives an *estimated* tokens/second.
    pub stream_ms: u64,
    /// Milliseconds from sending the prompt to the first text/thought chunk
    /// (time to first token). `None` when the turn streamed nothing.
    pub ttft_ms: Option<u64>,
    /// The token counts the bridge put in the `session/prompt` reply, when it
    /// sent any (`usage`: both Claude and Codex bridges do).
    pub prompt_usage: Option<PromptUsage>,
    pub stop_reason: String,
}

/// `session/prompt` reply `usage` (ACP `Usage`). Every field is optional: a
/// bridge reports what it has. Both bridges report `input` **without** cache
/// reads/writes, so the cache hit rate is `cached_read / (input + cached_read
/// + cached_write)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptUsage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cached_read: Option<i64>,
    pub cached_write: Option<i64>,
}

impl PromptUsage {
    pub fn from_json(v: &Value) -> Option<Self> {
        let n = |k: &str| v.get(k).and_then(Value::as_i64).filter(|n| *n >= 0);
        let u = Self {
            input: n("inputTokens"),
            output: n("outputTokens"),
            cached_read: n("cachedReadTokens"),
            cached_write: n("cachedWriteTokens"),
        };
        (u != Self::default()).then_some(u)
    }

    /// Share of the prompt that came from the provider's cache, 0–100.
    /// `None` unless the bridge reported cache reads at all (a reported 0 is
    /// a real 0%): no number is better than a guessed one.
    pub fn cache_hit_pct(&self) -> Option<f64> {
        let read = self.cached_read?;
        let total = self.input.unwrap_or(0) + read + self.cached_write.unwrap_or(0);
        (total > 0).then(|| read as f64 * 100.0 / total as f64)
    }
}

/// A silence longer than this between two text chunks is not generation time.
pub const STREAM_GAP_MS: u128 = 2_000;

/// How to start the bridge.
#[derive(Clone)]
pub struct CodexConfig {
    pub command: Vec<String>,
    /// Written into `session/new`; empty is valid.
    pub mcp_servers: Value,
    /// The mode id to pin. `read-only` routes approvals to us.
    pub mode: Option<String>,
    /// The model id to select, as the agent itself reports it (see
    /// [`ModelInfo`]). `None` leaves the agent on its own default.
    pub model: Option<String>,
    /// Transcript sink. `None` discards every frame.
    pub log: Option<Log>,
    /// Extra environment for the bridge process (account selection).
    pub env: Vec<(String, String)>,
}

impl Default for CodexConfig {
    fn default() -> Self {
        Self {
            command: DEFAULT_BRIDGE.iter().map(|s| s.to_string()).collect(),
            mcp_servers: json!([]),
            mode: Some("read-only".into()),
            model: None,
            log: None,
            env: Vec::new(),
        }
    }
}

/// A model the agent says it can run, as reported by `session/new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub is_current: bool,
}

/// Pull `models.availableModels` out of a `session/new` / `session/load` reply.
///
/// The old comment in `agents.rs` said ACP has no way to ask an agent what
/// models it offers. That was true of the *methods* and false of the replies:
/// codex-acp answers `session/new` with the whole list plus `currentModelId`,
/// and a probe against the real bridge showed the hardcoded guesses
/// (`gpt-5.1-codex`) matching nothing it actually runs. Ask, do not guess.
pub fn models_from(res: &Value) -> Vec<ModelInfo> {
    let Some(m) = res.get("models").filter(|m| !m.is_null()) else {
        return models_from_options(res);
    };
    let current = m
        .get("currentModelId")
        .and_then(Value::as_str)
        .unwrap_or("");
    m.get("availableModels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let id = v.get("modelId").or_else(|| v.get("id"))?.as_str()?;
                    let name = v.get("name").and_then(Value::as_str).unwrap_or(id);
                    Some(ModelInfo {
                        id: id.to_string(),
                        name: name.to_string(),
                        is_current: id == current,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `model` config option, where claude-agent-acp lists its models since it
/// dropped `models` (seen in 0.120.1).
fn models_from_options(res: &Value) -> Vec<ModelInfo> {
    let current = current_config(res, "model").unwrap_or_default();
    let options = res.get("configOptions").and_then(Value::as_array);
    let Some(list) = options
        .and_then(|o| o.iter().find(|c| c["id"] == "model"))
        .and_then(|c| c["options"].as_array())
    else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| {
            let id = v["value"].as_str()?;
            Some(ModelInfo {
                id: id.to_string(),
                name: v["name"].as_str().unwrap_or(id).to_string(),
                is_current: id == current,
            })
        })
        .collect()
}

/// What actually happened when we tried to pin the session's mode.
///
/// This is a *report*, not a courtesy: `--read-only` is a safety promise, and
/// the only honest way to keep it is to know whether the agent accepted the
/// restriction. Codex answers the legacy `session/set_mode` with `{}` and
/// leaves the mode untouched, so "the call returned Ok" proves nothing —
/// `effective` is filled in only from a mode the agent itself reported back.
#[derive(Debug, Clone, Default)]
pub struct ModeOutcome {
    pub requested: String,
    /// The mode the agent says is now current. `None` = it would not say.
    pub effective: Option<String>,
    /// Which mechanism answered: "config_option", "set_mode", or "none".
    pub via: &'static str,
}

impl ModeOutcome {
    /// Did the agent confirm the mode we asked for? `false` also covers
    /// "it never told us", which for a safety flag must count as a failure.
    pub fn confirmed(&self) -> bool {
        self.effective.as_deref() == Some(self.requested.as_str())
    }
}

/// A live Codex session over ACP.
pub struct CodexAgent {
    agent: Agent,
    session_id: String,
    cwd: PathBuf,
    mode: ModeOutcome,
    models: Vec<ModelInfo>,
    model: Option<String>,
    image_prompt: bool,
    embedded_context_prompt: bool,
    /// Dollars reported for this session so far. The bridge sends a running
    /// total, so a second turn's cost is what was added to it.
    cost_seen: f64,
    /// Frames received since the last prompt was sent.
    frames: usize,
    /// What the agent had said and done when its last prompt failed or was
    /// stopped, so the caller can still record it.
    partial: Option<TurnOutcome>,
}

impl CodexAgent {
    /// Start a fresh session: spawn → initialize → `session/new` → pin mode.
    ///
    /// Takes a pre-warmed spare (see [`warm`]) when one was started with
    /// exactly this config; it is a session nobody has prompted yet, so the
    /// ledger stays the only history either way.
    pub fn start(cwd: &Path, cfg: CodexConfig) -> Result<Self> {
        if let Some(mut this) = warm::take(cwd, &cfg) {
            this.agent.adopt();
            this.use_model(cfg.model.as_deref());
            return Ok(this);
        }
        Self::start_cold(cwd, cfg)
    }

    fn start_cold(cwd: &Path, cfg: CodexConfig) -> Result<Self> {
        let mut this = Self::spawn_and_init(cwd, &cfg)?;
        let new = this.agent.request(
            "session/new",
            json!({ "cwd": this.cwd.to_string_lossy(), "mcpServers": cfg.mcp_servers }),
        )?;
        let res = this.pump(new, Duration::from_secs(60))?;
        this.session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("session/new returned no sessionId: {res}"))?
            .to_string();
        this.models = models_from(&res);
        this.model = current_config(&res, "model");
        this.mode = this.pin_mode(cfg.mode.as_deref());
        this.model = this.pin_model(cfg.model.as_deref());
        Ok(this)
    }

    /// Reattach to an existing session. The bridge replays history on load;
    /// we drain and discard it — the ledger already holds that history.
    pub fn load(cwd: &Path, session_id: &str, cfg: CodexConfig) -> Result<Self> {
        let mut this = Self::spawn_and_init(cwd, &cfg)?;
        this.session_id = session_id.to_string();
        let load = this.agent.request(
            "session/load",
            json!({
                "sessionId": session_id,
                "cwd": this.cwd.to_string_lossy(),
                "mcpServers": cfg.mcp_servers,
            }),
        )?;
        // Swallow the replayed session/update frames.
        let _ = this.pump(load, Duration::from_secs(120))?;
        this.mode = this.pin_mode(cfg.mode.as_deref());
        this.model = this.pin_model(cfg.model.as_deref());
        Ok(this)
    }

    /// Take over a process an earlier turn left with [`Self::release`]. `false`
    /// when it cannot be trusted with another turn: it died, or it did
    /// something while nobody was listening.
    pub fn resume(&mut self) -> bool {
        let quiet = self.agent.take_queued().iter().all(|f| {
            let acted = matches!(
                f["params"]["update"]["sessionUpdate"].as_str(),
                Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update")
            );
            f.get("method").is_none() || (f.get("id").is_none() && !acted)
        });
        if !quiet || !self.agent.is_alive() {
            return false;
        }
        self.agent.adopt();
        true
    }

    /// Leave the process running, belonging to no turn.
    pub fn release(&self) {
        self.agent.release();
    }

    pub fn is_alive(&mut self) -> bool {
        self.agent.is_alive()
    }

    pub fn pid(&self) -> u32 {
        self.agent.pid()
    }

    /// How many frames the last prompt got back. Zero after a failure means
    /// the agent never started on it, so sending it again repeats nothing.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Switch the session to `want`, if it is not there already. `false` when
    /// the agent would not.
    pub fn use_model(&mut self, want: Option<&str>) -> bool {
        if want.is_none() || want == self.model.as_deref() {
            return true;
        }
        self.model = self.pin_model(want);
        self.model.is_some()
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// What the agent did with our mode request. Callers that promised the
    /// user a restriction must check this before running a turn.
    pub fn mode(&self) -> &ModeOutcome {
        &self.mode
    }

    /// The unfinished turn of a prompt that returned an error, once.
    pub fn take_partial(&mut self) -> Option<TurnOutcome> {
        self.partial.take()
    }

    /// The models this agent reported when the session opened. Empty when the
    /// bridge does not report any — callers must treat that as "unknown",
    /// never as "none".
    pub fn models(&self) -> &[ModelInfo] {
        &self.models
    }

    /// Capabilities advertised by the active bridge during `initialize`.
    pub fn supports_image_prompt(&self) -> bool {
        self.image_prompt
    }

    pub fn supports_embedded_context(&self) -> bool {
        self.embedded_context_prompt
    }

    /// The model the agent says this session is running, after any selection.
    /// `None` when it would not say.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Ask the agent to switch model, and report what it says is current.
    ///
    /// Same mechanism as the mode, and the same reason for checking the reply:
    /// a picker that silently does nothing is worse than no picker. Unlike the
    /// mode, this one has no fallback path — `session/set_mode` is about modes
    /// only — so an agent without config options keeps its own default and
    /// says so by returning `None`.
    fn pin_model(&mut self, model: Option<&str>) -> Option<String> {
        let want = model?;

        // Two namespaces, and picking the wrong one gets "Invalid params".
        //
        // `session/set_model` takes the ids from `models.availableModels` —
        // for Codex those carry a reasoning level, `gpt-5.5[low]`. The `model`
        // *config option* takes bare ids, `gpt-5.5`, with the level as a
        // separate `reasoning_effort` option. We show the user the
        // availableModels ids, because those are the ones that say what will
        // actually run, so try that method first and fall back to the config
        // option with the bracket stripped. (Measured against codex-acp on
        // 12 Sep 2026: set_config_option with a bracketed id is rejected.)
        if let Ok(id) = self.agent.request(
            "session/set_model",
            json!({ "sessionId": self.session_id, "modelId": want }),
        ) {
            if self.pump(id, Duration::from_secs(20)).is_ok() {
                return Some(want.to_string());
            }
        }

        let bare = want.split('[').next().unwrap_or(want);
        let id = self
            .agent
            .request(
                "session/set_config_option",
                json!({ "sessionId": self.session_id, "configId": "model", "value": bare }),
            )
            .ok()?;
        let res = self.pump(id, Duration::from_secs(20)).ok()?;
        current_config(&res, "model")
    }

    /// Run one prompt turn. `decide` is called for every
    /// `session/request_permission`; returning [`Permission::Deny`] cancels
    /// that action (and usually the turn).
    pub fn prompt(
        &mut self,
        text: &str,
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnOutcome> {
        self.prompt_blocks(vec![json!({ "type": "text", "text": text })], decide)
    }

    /// Send ordered ACP content blocks after checking the bridge's live prompt capabilities.
    pub fn prompt_blocks(
        &mut self,
        prompt: Vec<Value>,
        decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
    ) -> Result<TurnOutcome> {
        for block in &prompt {
            match block.get("type").and_then(Value::as_str) {
                Some("text" | "resource_link") => {}
                Some("image") if self.image_prompt => {}
                Some("resource") if self.embedded_context_prompt => {}
                Some(kind) => return Err(anyhow!("bridge does not accept {kind} prompt content")),
                None => return Err(anyhow!("prompt content is missing its type")),
            }
        }
        let mut acc = Accumulator {
            root_session_id: self.session_id.clone(),
            started: Some(std::time::Instant::now()),
            ..Default::default()
        };
        let cwd = self.cwd.clone();

        let mut frames = 0usize;
        self.frames = 0;
        self.partial = None;
        // Stop pressed while a process that was already running was being
        // taken over: it was not this turn's yet, so nothing killed it.
        if crate::scope::current().is_some_and(crate::scope::is_marked) {
            return Err(anyhow!("cancelled before the agent started"));
        }
        let id = self.agent.request(
            "session/prompt",
            json!({
                "sessionId": self.session_id,
                "prompt": prompt,
            }),
        )?;

        let mut handle = |a: &Agent, inbound: Inbound| {
            frames += 1;
            match inbound {
            Inbound::Notification { method, params } => {
                if method == "session/update" {
                    acc.absorb(&params);
                    a.set_in_tool(acc.in_tool());
                }
            }
            Inbound::Request { id, method, params } => {
                // A child blocked on our answer shows as `waiting` meanwhile.
                let child = (method == "session/request_permission")
                    .then(|| acc.child_for_request(&params))
                    .flatten();
                if let Some(c) = &child {
                    acc.set_waiting(c, true);
                }
                let prior = if method == "session/request_permission" {
                    acc.tool_calls()
                } else {
                    Vec::new()
                };
                let reply = handle_request(&cwd, &method, &params, &prior, decide);
                if let Some(c) = &child {
                    acc.set_waiting(c, false);
                }
                let _ = match reply {
                    RequestReply::Result(v) => a.respond(&id, v),
                    RequestReply::Error(code, msg) => a.respond_err(&id, code, &msg),
                };
            }
            }
        };

        self.agent.set_in_tool(false);
        let res = self.agent.wait_for(id, crate::TURN_LIMIT, &mut handle);
        if res.is_ok() {
            self.agent.drain(Duration::from_millis(400), &mut handle);
        }
        self.frames = frames;
        let res = match res.context("session/prompt") {
            Ok(res) => res,
            Err(e) => {
                acc.stop_reason = "cancelled".to_string();
                let mut partial = acc.finish();
                partial.model = self.model.clone();
                self.partial = Some(partial);
                return Err(e);
            }
        };

        acc.stop_reason = res
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        acc.prompt_usage = res.get("usage").and_then(PromptUsage::from_json);
        let mut outcome = acc.finish();
        outcome.model = self.model.clone();
        if let Some(total) = outcome.cost_usd {
            let before = std::mem::replace(&mut self.cost_seen, total);
            outcome.cost_usd = Some(if total >= before { total - before } else { total });
        }
        Ok(outcome)
    }

    // ---- internals ----------------------------------------------------

    fn spawn_and_init(cwd: &Path, cfg: &CodexConfig) -> Result<Self> {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let log: Log = cfg
            .log
            .clone()
            .unwrap_or_else(|| Arc::new(Mutex::new(Box::new(sink()))));
        let agent = Agent::spawn_env(&cfg.command, &cfg.env, log)
            .with_context(|| format!("spawn codex bridge: {}", cfg.command.join(" ")))?;
        let mut this = Self {
            agent,
            session_id: String::new(),
            cwd,
            mode: ModeOutcome::default(),
            models: Vec::new(),
            model: None,
            image_prompt: false,
            embedded_context_prompt: false,
            cost_seen: 0.0,
            frames: 0,
            partial: None,
        };

        let init = this.agent.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false,
                    "subagents": {}
                },
                "clientInfo": { "name": "chorus", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        let res = this
            .pump(init, Duration::from_secs(30))
            .context("initialize")?;
        let pv = res.get("protocolVersion").and_then(Value::as_i64);
        if pv != Some(1) {
            return Err(anyhow!("bridge spoke protocolVersion {pv:?}, expected 1"));
        }
        let prompt_caps = &res["agentCapabilities"]["promptCapabilities"];
        this.image_prompt = prompt_caps["image"].as_bool().unwrap_or(false);
        this.embedded_context_prompt = prompt_caps["embeddedContext"].as_bool().unwrap_or(false);
        Ok(this)
    }

    /// Pin the session's mode, and find out whether it took.
    ///
    /// Two mechanisms, in the order ACP is moving: `session/set_config_option`
    /// first, because the spec requires the agent to answer it with the
    /// complete option list — that reply is the only confirmation the protocol
    /// offers, and without a confirmation a safety flag is decoration. The
    /// legacy `session/set_mode` is the fallback for agents that predate config
    /// options; it answers `{}`, so a success there leaves `effective` unset
    /// and [`ModeOutcome::confirmed`] false, which is the truthful answer.
    ///
    /// Measured against @agentclientprotocol/codex-acp on 12 Sep 2026:
    /// `set_mode` returns `{}` and the mode stays `agent` — the agent then
    /// writes files with no permission request at all. That is the whole
    /// reason this returns a report instead of nothing.
    fn pin_mode(&mut self, mode: Option<&str>) -> ModeOutcome {
        let Some(mode) = mode else {
            return ModeOutcome {
                requested: String::new(),
                effective: None,
                via: "none",
            };
        };
        let requested = mode.to_string();

        if let Ok(id) = self.agent.request(
            "session/set_config_option",
            json!({ "sessionId": self.session_id, "configId": "mode", "value": mode }),
        ) {
            if let Ok(res) = self.pump(id, Duration::from_secs(15)) {
                if let Some(v) = current_config(&res, "mode") {
                    return ModeOutcome {
                        requested,
                        effective: Some(v),
                        via: "config_option",
                    };
                }
            }
        }

        if let Ok(id) = self.agent.request(
            "session/set_mode",
            json!({ "sessionId": self.session_id, "modeId": mode }),
        ) {
            if self.pump(id, Duration::from_secs(15)).is_ok() {
                return ModeOutcome {
                    requested,
                    effective: None,
                    via: "set_mode",
                };
            }
        }
        ModeOutcome {
            requested,
            effective: None,
            via: "none",
        }
    }

    /// Wait for the response to `id`, discarding any `session/update` frames
    /// that arrive alongside it (used for setup calls, not prompt turns).
    fn pump(&self, id: i64, timeout: Duration) -> Result<Value> {
        let mut ignore = |_: &Agent, _: Inbound| {};
        self.agent.wait_for(id, timeout, &mut ignore)
    }
}

/// Dig the current value of the `mode` config option out of an agent reply.
/// Accepts both shapes the bridges use: the flat `configOptions` list from
/// `set_config_option`, and the `modes.currentModeId` that `session/new` and
/// `session/load` return.
fn current_config(res: &Value, id: &str) -> Option<String> {
    if let Some(opts) = res.get("configOptions").and_then(Value::as_array) {
        for o in opts {
            if o.get("id").and_then(Value::as_str) == Some(id) {
                if let Some(v) = o.get("currentValue").and_then(Value::as_str) {
                    return Some(v.to_string());
                }
            }
        }
    }
    match id {
        "mode" => res
            .get("modes")
            .and_then(|m| m.get("currentModeId"))
            .and_then(Value::as_str)
            .map(str::to_string),
        "model" => res
            .get("models")
            .and_then(|m| m.get("currentModelId"))
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

enum RequestReply {
    Result(Value),
    Error(i64, String),
}

fn handle_request(
    cwd: &Path,
    method: &str,
    params: &Value,
    prior: &[(String, String)],
    decide: &mut dyn FnMut(&PermissionAsk) -> Permission,
) -> RequestReply {
    match method {
        "fs/read_text_file" => match read_text_file(cwd, params) {
            Ok(v) => RequestReply::Result(v),
            Err(e) => RequestReply::Error(-32000, e.to_string()),
        },
        "fs/write_text_file" => {
            let ask = PermissionAsk {
                tool: "write file".into(),
                kind: "edit".into(),
                detail: params
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                prior_tools: Vec::new(),
                tainted_by: None,
            };
            if decide(&ask) == Permission::Deny {
                return RequestReply::Error(-32001, "denied by permission engine".into());
            }
            match write_text_file(cwd, params) {
                Ok(()) => RequestReply::Result(json!({})),
                Err(e) => RequestReply::Error(-32000, e.to_string()),
            }
        }
        "session/request_permission" => {
            let mut ask = permission_ask(params);
            ask.prior_tools = prior.to_vec();
            let want_kind = match decide(&ask) {
                Permission::Allow => "allow_once",
                Permission::Deny => "reject_once",
            };
            let options = params.get("options").and_then(Value::as_array);
            let chosen = options.and_then(|arr| {
                arr.iter()
                    .find(|o| o.get("kind").and_then(Value::as_str) == Some(want_kind))
                    .or_else(|| arr.first())
                    .and_then(|o| o.get("optionId"))
                    .and_then(Value::as_str)
            });
            match chosen {
                Some(oid) => RequestReply::Result(
                    json!({ "outcome": { "outcome": "selected", "optionId": oid } }),
                ),
                None => RequestReply::Result(json!({ "outcome": { "outcome": "cancelled" } })),
            }
        }
        _ => RequestReply::Error(-32601, format!("chorus does not implement {method}")),
    }
}

fn permission_ask(params: &Value) -> PermissionAsk {
    let tc = params.get("toolCall");
    PermissionAsk {
        tool: tc
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("action")
            .to_string(),
        kind: tc
            .and_then(|t| t.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        detail: params
            .get("_meta")
            .and_then(|m| m.get("permission"))
            .and_then(|p| p.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        prior_tools: Vec::new(),
        tainted_by: None,
    }
}

/// Serve a read only from inside `cwd` — the client holds the files.
fn read_text_file(cwd: &Path, params: &Value) -> Result<Value> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("no path"))?;
    let canon = resolve_inside(cwd, path)?;
    Ok(json!({ "content": std::fs::read_to_string(&canon)? }))
}

fn write_text_file(cwd: &Path, params: &Value) -> Result<()> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("no path"))?;
    let content = params.get("content").and_then(Value::as_str).unwrap_or("");
    // A write may create a new file, so resolve the parent, not the target.
    let target = PathBuf::from(path);
    let parent = target.parent().unwrap_or(cwd);
    let parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    if !parent.starts_with(cwd) {
        return Err(anyhow!(
            "refused: {} is outside {}",
            target.display(),
            cwd.display()
        ));
    }
    std::fs::write(&target, content)?;
    Ok(())
}

fn resolve_inside(cwd: &Path, path: &str) -> Result<PathBuf> {
    let canon = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| anyhow!("{path}: {e}"))?;
    if !canon.starts_with(cwd) {
        return Err(anyhow!(
            "refused: {} is outside {}",
            canon.display(),
            cwd.display()
        ));
    }
    Ok(canon)
}

/// A digest of a `tool_call` frame's arguments: `rawInput` and `locations`.
/// `None` when the frame carries neither (or only empty ones), so a caller
/// never mistakes "no arguments reported" for "same arguments".
fn args_digest(update: &Value) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let nonempty = |v: &&Value| !(v.is_null() || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(|o| o.is_empty()));
    let raw = update.get("rawInput").filter(nonempty);
    let loc = update.get("locations").filter(nonempty);
    if raw.is_none() && loc.is_none() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    raw.map(Value::to_string).hash(&mut h);
    loc.map(Value::to_string).hash(&mut h);
    Some(h.finish())
}

/// Forward one parent-session `session/update` to the live progress sink.
/// Child frames never come here: they would stream into the parent's bubble.
/// `known_title` names the call a `tool_call_update` resolves when the frame
/// itself does not (Claude sends only the id).
fn report_progress(update: &Value, known_title: &str) {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_thought_chunk" => {
            if let Some(t) = chunk_text(update) {
                crate::emit_progress("thought", &t);
            }
        }
        "agent_message_chunk" => {
            if let Some(t) = chunk_text(update) {
                crate::emit_progress("message", &t);
            }
        }
        "tool_call" => {
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            crate::observe_tool(title, args_digest(update));
            let kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
            crate::observe_tool_kind(title, kind);
            crate::emit_progress("tool", &format!("{title}\t{kind}"));
        }
        "tool_call_update" => {
            if let Some(st) = update.get("status").and_then(Value::as_str) {
                if st == "completed" || st == "failed" {
                    let title = update.get("title").and_then(Value::as_str).unwrap_or(known_title);
                    crate::emit_progress("tool_done", &format!("{st}\t{title}"));
                }
            }
        }
        _ => {}
    }
}

/// The one seam where subagent state reaches the live push.
///
/// Kind `subagent`, text a JSON object: `child` / `parent` (provider keys —
/// the parent is the root ACP session id for a top-level child), `name`,
/// `task`, `state` (`running` · `waiting` · `completed` · `failed` ·
/// `cancelled`) and, on child tool calls, `activity`. When issue 03's typed
/// push lands this is the payload of its `status` kind; nothing else in the
/// crate needs to change.
fn push_subagent(child: &Child, activity: Option<&str>) {
    let mut v = json!({
        "child": child.out.session_id,
        "parent": child.out.parent_session_id,
        "name": child.out.name,
        "task": child.out.task,
        "state": child.out.state,
    });
    if let Some(a) = activity {
        v["activity"] = json!(a);
    }
    crate::emit_progress("subagent", &v.to_string());
}

/// A provider subagent's own record of one parent turn: what it was asked,
/// how it ended, and everything it said and did. Its events never appear in
/// the parent's [`TurnOutcome::events`] — the parent gets one
/// [`AgentEvent::SubagentSpawned`] and one [`AgentEvent::SubagentState`]
/// carrying [`ChildOutcome::message`], the child's final result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildOutcome {
    /// Codex: the child's ACP `sessionId`. Claude: the `toolCallId` of the
    /// `Task` call that launched it (Claude children have no session id).
    pub session_id: String,
    /// The root session id, or another child's `session_id` when nested.
    pub parent_session_id: String,
    pub name: String,
    pub task: String,
    /// `completed` · `failed` · `cancelled` once the turn is over.
    pub state: String,
    /// The final result handed back to the parent.
    pub message: String,
    pub events: Vec<AgentEvent>,
}

/// Map each bridge's state words onto the `subagent.status` vocabulary.
/// `idle` (ACP spec) is a reusable child between prompts: still alive.
fn normalize_state(s: &str) -> &'static str {
    match s {
        "completed" | "complete" | "done" => "completed",
        "failed" | "error" | "disconnected" => "failed",
        "cancelled" | "canceled" => "cancelled",
        "waiting" => "waiting",
        _ => "running",
    }
}

fn is_terminal(state: &str) -> bool {
    matches!(state, "completed" | "failed" | "cancelled")
}

/// Claude's subagent launcher: a `Task` (or `Agent`) tool call. The title is
/// the task description, so the tool name comes from `_meta`; a bare "Task"
/// title is what the bridge shows when no description was given.
fn is_task_tool(update: &Value) -> bool {
    let name = update
        .pointer("/_meta/claudeCode/toolName")
        .and_then(Value::as_str);
    matches!(name, Some("Task" | "Agent"))
        || (name.is_none() && update.get("title").and_then(Value::as_str) == Some("Task"))
}

fn parent_tool_use_id(v: &Value) -> Option<&str> {
    v.pointer("/_meta/claudeCode/parentToolUseId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Every text block of a tool result, joined: the `Task` tool's result is the
/// subagent's answer as the parent model received it.
fn content_text(update: &Value) -> String {
    let Some(arr) = update.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    arr.iter()
        .filter_map(|c| {
            c.pointer("/content/text")
                .or_else(|| c.get("text"))
                .and_then(Value::as_str)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// One agent's prose, thoughts and tool history — the parent's, or a child's.
#[derive(Default)]
struct Transcript {
    message: String,
    thoughts: String,
    events: Vec<AgentEvent>,
    /// `toolCallId` → title, so a `tool_call_update` (which carries only the
    /// id) can name the call it resolves.
    titles: std::collections::HashMap<String, String>,
    /// `toolCallId` → the diffs already taken from it. A later frame of the
    /// same call restates the edit (proposed, then applied), it does not add one.
    diffs: std::collections::HashMap<String, Vec<AgentEvent>>,
    /// The calls that have not reported an end.
    running: std::collections::HashSet<String>,
    open_message: bool,
}

impl Transcript {
    fn absorb(&mut self, kind: &str, update: &Value) {
        match kind {
            "agent_message_chunk" => {
                if let Some(t) = chunk_text(update) {
                    self.message.push_str(&t);
                    self.open_message = true;
                }
            }
            "agent_thought_chunk" => {
                if let Some(t) = chunk_text(update) {
                    self.thoughts.push_str(&t);
                }
            }
            "tool_call" => {
                self.flush_message();
                let title = update
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let kind = update
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let id = update
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !id.is_empty() {
                    self.titles.insert(id.to_string(), title.clone());
                    let ended = matches!(
                        update.get("status").and_then(Value::as_str),
                        Some("completed" | "failed")
                    );
                    if !ended {
                        self.running.insert(id.to_string());
                    }
                }
                self.events.push(AgentEvent::ToolCall { title, kind });
            }
            "tool_call_update" => {
                let status = update
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let title = update
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        update
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .and_then(|id| self.titles.get(id).cloned())
                    })
                    .unwrap_or_else(|| "tool".to_string());
                let id = update.get("toolCallId").and_then(Value::as_str).unwrap_or("");
                if matches!(status.as_str(), "completed" | "failed") {
                    self.running.remove(id);
                }
                self.rename(id, &title);
                let diffs: Vec<AgentEvent> = update
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|c| c.get("type").and_then(Value::as_str) == Some("diff"))
                    .map(|c| {
                        let field = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                        AgentEvent::Diff { path: field("path"), old: field("oldText"), new: field("newText") }
                    })
                    .collect();
                if !diffs.is_empty() {
                    for old in self.diffs.remove(id).unwrap_or_default() {
                        if let Some(i) = self.events.iter().rposition(|e| *e == old) {
                            self.events.remove(i);
                        }
                    }
                    if !id.is_empty() {
                        self.diffs.insert(id.to_string(), diffs.clone());
                    }
                    self.events.extend(diffs);
                }
                // Not a result yet: Antigravity says `pending` and
                // `in_progress` on the way, and each became a ledger row.
                if !matches!(status.as_str(), "" | "pending" | "in_progress") {
                    let (exit, output) = tool_output(update);
                    self.events.push(AgentEvent::ToolResult { title, status, exit, output });
                }
            }
            _ => {}
        }
    }

    /// Claude announces a call before its arguments are complete ("Terminal")
    /// and names it in a later update ("cargo test"). Keep the real name.
    fn rename(&mut self, id: &str, title: &str) {
        let Some(known) = self.titles.get_mut(id).filter(|t| *t != title) else {
            return;
        };
        let old = std::mem::replace(known, title.to_string());
        if let Some(AgentEvent::ToolCall { title: t, .. }) = self
            .events
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEvent::ToolCall { title: t, .. } if *t == old))
        {
            *t = title.to_string();
        }
    }

    fn flush_message(&mut self) {
        if self.open_message && !self.message.trim().is_empty() {
            self.events
                .push(AgentEvent::Message(self.message.trim().to_string()));
            self.message.clear();
            self.open_message = false;
        }
    }

    fn last_message(&self) -> Option<&str> {
        self.events.iter().rev().find_map(|e| match e {
            AgentEvent::Message(m) => Some(m.as_str()),
            _ => None,
        })
    }
}

/// A child being followed during the turn.
struct Child {
    out: ChildOutcome,
    t: Transcript,
    /// The `Task` tool's own result text (Claude), preferred over the
    /// child's last message as the final result.
    result: String,
}

/// Folds a turn's `session/update` stream into a [`TurnOutcome`].
///
/// This is the subagent normalizer. Both bridges multiplex children onto the
/// parent's stream, in different dialects:
///
/// - **Codex** sends each child on its own `sessionId`, announced by
///   `subagent_spawned` / `subagent_state_update` on the parent (the ACP
///   draft's `subagent_update` is the same idea, also handled).
/// - **Claude** keeps the parent `sessionId` and tags every child frame with
///   `_meta.claudeCode.parentToolUseId` — the id of the `Task` tool call
///   that launched it. Nothing announces the child but that tool call.
///
/// Either way the frame lands in that child's own [`Transcript`], so child
/// prose never becomes the parent's answer and child tool calls are kept
/// instead of dropped.
#[derive(Default)]
struct Accumulator {
    root_session_id: String,
    main: Transcript,
    children: Vec<Child>,
    child_index: std::collections::HashMap<String, usize>,
    /// `toolCallId` → the child that made the call, for a Claude
    /// `tool_call_update` that arrives without its `_meta` tag.
    tool_owner: std::collections::HashMap<String, String>,
    /// `toolCallId` → ACP kind of calls announced before their arguments were
    /// known; the observers hear about them once the real name arrives.
    unnamed: std::collections::HashMap<String, String>,
    context_used: Option<i64>,
    context_window: Option<i64>,
    cost_usd: Option<f64>,
    plan: Option<Vec<PlanEntry>>,
    stream_ms: u64,
    last_chunk: Option<std::time::Instant>,
    /// When the prompt went out, and how long until the first chunk.
    started: Option<std::time::Instant>,
    ttft_ms: Option<u64>,
    prompt_usage: Option<PromptUsage>,
    stop_reason: String,
}

/// What a call to one of our own MCP tools was for, after its name: both
/// bridges title every one of them alike ("chorus: browser"). Only the action
/// and where it goes: the rest may be text typed into a page.
/// `known` is the call's title so far: Claude's arguments come without one.
fn named_call(update: &Value, known: Option<&str>) -> Option<Value> {
    let title = update.get("title").and_then(Value::as_str).or(known)?;
    let tool = ["mcp__chorus__", "chorus: ", "Tool: chorus/"].iter().find_map(|p| title.strip_prefix(p))?;
    if !["browser", "app", "computer"].contains(&tool) {
        return None;
    }
    let raw = update.get("rawInput")?;
    let args = raw.get("arguments").unwrap_or(raw);
    let of = |k: &str| args.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let action = of("action")?;
    // An address without what follows the path: a query can carry a token.
    let to = of("url").or_else(|| of("app")).map(|s| s.split(['?', '#']).next().unwrap_or(s));
    let mut named = update.clone();
    named["title"] = match to {
        Some(to) => format!("{title} ({action} {})", to.chars().take(80).collect::<String>()),
        None => format!("{title} ({action})"),
    }
    .into();
    Some(named)
}

impl Accumulator {
    /// Whether the agent, or a child of its own, is waiting on a tool.
    fn in_tool(&self) -> bool {
        !self.main.running.is_empty() || self.children.iter().any(|c| !c.t.running.is_empty())
    }

    /// `(title, kind)` of every tool call so far, the agent's own and its
    /// subagents' — what a permission ask is judged against.
    fn tool_calls(&self) -> Vec<(String, String)> {
        std::iter::once(&self.main)
            .chain(self.children.iter().map(|c| &c.t))
            .flat_map(|t| t.events.iter())
            .filter_map(|e| match e {
                AgentEvent::ToolCall { title, kind } => Some((title.clone(), kind.clone())),
                _ => None,
            })
            .collect()
    }

    fn absorb(&mut self, params: &Value) {
        let update = match params.get("update") {
            Some(u) => u,
            None => return,
        };
        let known = update.get("toolCallId").and_then(Value::as_str).and_then(|id| self.main.titles.get(id));
        let named = named_call(update, known.map(String::as_str)).or_else(|| {
            // A later frame of the same call may repeat the bare name.
            let title = update.get("title").and_then(Value::as_str)?;
            let known = known?;
            known.strip_prefix(title)?.strip_prefix(" (")?;
            let mut u = update.clone();
            u["title"] = known.clone().into();
            Some(u)
        });
        let update = named.as_ref().unwrap_or(update);
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let str_of = |k: &str| update.get(k).and_then(Value::as_str);
        match kind {
            "subagent_spawned" => {
                if let Some(child) = str_of("subagentSessionId") {
                    let parent = self.owner_key(session_id);
                    self.spawn(
                        child,
                        &parent,
                        str_of("name").unwrap_or("Agent"),
                        str_of("task").unwrap_or(""),
                    );
                }
                return;
            }
            "subagent_state_update" => {
                if let (Some(child), Some(state)) = (str_of("subagentSessionId"), str_of("state")) {
                    self.ensure_child(child, session_id);
                    self.set_state(child, normalize_state(state));
                }
                return;
            }
            // ACP draft: `update.sessionId` is the child, the envelope's is
            // the parent; one notification both announces and updates.
            "subagent_update" => {
                if let Some(child) = str_of("sessionId") {
                    if !self.child_index.contains_key(child) {
                        let parent = self.owner_key(session_id);
                        self.spawn(
                            child,
                            &parent,
                            str_of("title").unwrap_or("Agent"),
                            str_of("description").unwrap_or(""),
                        );
                    }
                    let state = update.get("state").and_then(|s| {
                        s.as_str()
                            .or_else(|| s.get("state").and_then(Value::as_str))
                    });
                    if let Some(state) = state {
                        self.set_state(child, normalize_state(state));
                    }
                }
                return;
            }
            _ => {}
        }

        let tool_id = str_of("toolCallId").unwrap_or("");
        let target = self.route(session_id, update, tool_id);

        // Claude launches a child with a `Task` tool call; that call and its
        // resolution are the child's lifecycle, not a tool in anyone's history.
        if kind == "tool_call" && !tool_id.is_empty() && is_task_tool(update) {
            let parent = target.unwrap_or_else(|| self.root_session_id.clone());
            let raw = update.get("rawInput");
            let name = raw
                .and_then(|r| r.get("description"))
                .and_then(Value::as_str)
                .or(str_of("title"))
                .unwrap_or("Task");
            let task = raw
                .and_then(|r| r.get("prompt"))
                .and_then(Value::as_str)
                .unwrap_or(name);
            self.spawn(tool_id, &parent, name, task);
            return;
        }
        if kind == "tool_call_update" && self.child_index.contains_key(tool_id) {
            if let Some(st) = str_of("status") {
                let state = normalize_state(st);
                if is_terminal(state) {
                    let text = content_text(update);
                    let i = self.child_index[tool_id];
                    if !text.is_empty() {
                        self.children[i].result = text;
                    }
                    self.set_state(tool_id, state);
                }
            }
            return;
        }

        match target {
            Some(key) => {
                let i = self.child_index[&key];
                if kind == "tool_call" {
                    if !tool_id.is_empty() {
                        self.tool_owner.insert(tool_id.to_string(), key.clone());
                    }
                    let title = str_of("title").unwrap_or("tool");
                    push_subagent(&self.children[i], Some(title));
                }
                // Child `usage_update`s are dropped: Codex copies the root's
                // context into them, Claude sends none.
                self.children[i].t.absorb(kind, update);
            }
            None => {
                self.report(kind, tool_id, update);
                if kind == "usage_update" {
                    self.absorb_usage(update);
                } else if kind == "plan" {
                    // A child's plan is the child's business; only the root's
                    // plan is the user's task list.
                    if let Some(plan) = plan_from(update) {
                        crate::emit_progress("plan", &plan_progress_json(&plan));
                        self.plan = Some(plan);
                    }
                } else {
                    if kind == "agent_message_chunk" || kind == "agent_thought_chunk" {
                        self.note_stream();
                    }
                    self.main.absorb(kind, update);
                }
            }
        }
    }

    /// Live progress and the tool observers, for one frame of the root.
    ///
    /// Claude's first `tool_call` frame has a generic title and empty
    /// arguments; the update that follows, still before the tool runs, has
    /// both. The loop guard, the taint check and the intent journal all judge
    /// by title, so they wait for that one.
    fn report(&mut self, kind: &str, id: &str, update: &Value) {
        let title = update.get("title").and_then(Value::as_str);
        let claude = update.pointer("/_meta/claudeCode").is_some();
        if kind == "tool_call" && claude && !id.is_empty() && args_digest(update).is_none() {
            let tool_kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
            self.unnamed.insert(id.to_string(), tool_kind.to_string());
            crate::emit_progress("tool", &format!("{}\t{tool_kind}", title.unwrap_or("tool")));
            return;
        }
        let known = self.main.titles.get(id).cloned().unwrap_or_default();
        let says = title.is_some() || update.get("status").is_some() || args_digest(update).is_some();
        if kind == "tool_call_update" && says {
            if let Some(tool_kind) = self.unnamed.remove(id) {
                let name = title.unwrap_or(&known);
                crate::observe_tool(name, args_digest(update));
                crate::observe_tool_kind(name, &tool_kind);
                if name != known {
                    crate::emit_progress("tool_title", &format!("{known}\t{name}"));
                }
            }
        }
        report_progress(update, title.unwrap_or(&known));
    }

    /// Which child (if any) a frame belongs to. Creates the child when its
    /// frames arrive before (or without) an announcement, so nothing a child
    /// says can fall through to the parent.
    fn route(&mut self, session_id: &str, update: &Value, tool_id: &str) -> Option<String> {
        if !session_id.is_empty() && session_id != self.root_session_id {
            self.ensure_child(session_id, &self.root_session_id.clone());
            return Some(session_id.to_string());
        }
        if let Some(p) = parent_tool_use_id(update) {
            let p = p.to_string();
            self.ensure_child(&p, &self.root_session_id.clone());
            return Some(p);
        }
        if !tool_id.is_empty() {
            if let Some(owner) = self.tool_owner.get(tool_id) {
                return Some(owner.clone());
            }
        }
        None
    }

    /// The key a notification's envelope `sessionId` stands for: the root
    /// (normalized to `root_session_id`) or a child.
    fn owner_key(&self, session_id: &str) -> String {
        if session_id.is_empty() || !self.child_index.contains_key(session_id) {
            self.root_session_id.clone()
        } else {
            session_id.to_string()
        }
    }

    fn ensure_child(&mut self, key: &str, parent: &str) {
        if !self.child_index.contains_key(key) {
            let parent = self.owner_key(parent);
            self.spawn(key, &parent, "Agent", "");
        }
    }

    fn spawn(&mut self, key: &str, parent: &str, name: &str, task: &str) {
        if let Some(&i) = self.child_index.get(key) {
            // A late announcement for a child whose frames came first.
            let c = &mut self.children[i];
            if c.out.task.is_empty() {
                c.out.name = name.to_string();
                c.out.task = task.to_string();
            }
            return;
        }
        let out = ChildOutcome {
            session_id: key.to_string(),
            parent_session_id: parent.to_string(),
            name: name.to_string(),
            task: task.to_string(),
            state: "running".into(),
            ..Default::default()
        };
        let spawned = AgentEvent::SubagentSpawned {
            session_id: out.session_id.clone(),
            parent_session_id: out.parent_session_id.clone(),
            name: out.name.clone(),
            task: out.task.clone(),
        };
        let t = self.transcript_of(parent);
        t.flush_message();
        t.events.push(spawned);
        self.child_index
            .insert(key.to_string(), self.children.len());
        self.children.push(Child {
            out,
            t: Transcript::default(),
            result: String::new(),
        });
        push_subagent(self.children.last().expect("just pushed"), None);
    }

    /// Move a child to `state`. The first terminal state closes the child:
    /// its final result goes into the parent's transcript as the tool result.
    fn set_state(&mut self, key: &str, state: &str) {
        let Some(&i) = self.child_index.get(key) else {
            return;
        };
        if is_terminal(&self.children[i].out.state) || self.children[i].out.state == state {
            return;
        }
        let c = &mut self.children[i];
        c.out.state = state.to_string();
        push_subagent(c, None);
        if !is_terminal(state) {
            return;
        }
        c.t.flush_message();
        let message = if c.result.is_empty() {
            c.t.last_message().unwrap_or("").to_string()
        } else {
            c.result.clone()
        };
        c.out.message = message.clone();
        let ev = AgentEvent::SubagentState {
            session_id: key.to_string(),
            state: state.to_string(),
            message,
        };
        let parent = c.out.parent_session_id.clone();
        let t = self.transcript_of(&parent);
        t.flush_message();
        t.events.push(ev);
    }

    fn transcript_of(&mut self, key: &str) -> &mut Transcript {
        match self.child_index.get(key) {
            Some(&i) => &mut self.children[i].t,
            None => &mut self.main,
        }
    }

    /// The child a `session/request_permission` is on behalf of, if any.
    fn child_for_request(&self, params: &Value) -> Option<String> {
        let sid = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !sid.is_empty() && sid != self.root_session_id && self.child_index.contains_key(sid) {
            return Some(sid.to_string());
        }
        let tc = params.get("toolCall");
        let p = parent_tool_use_id(params).or_else(|| tc.and_then(parent_tool_use_id));
        if let Some(p) = p.filter(|p| self.child_index.contains_key(*p)) {
            return Some(p.to_string());
        }
        let id = tc
            .and_then(|t| t.get("toolCallId"))
            .and_then(Value::as_str)?;
        self.tool_owner.get(id).cloned()
    }

    /// A child is blocked on a permission answer (`waiting`), or resumed.
    fn set_waiting(&mut self, key: &str, waiting: bool) {
        self.set_state(key, if waiting { "waiting" } else { "running" });
    }

    /// Count the time between consecutive text chunks as generation time,
    /// unless the gap is long enough to be a tool run or a wait.
    fn note_stream(&mut self) {
        let now = std::time::Instant::now();
        if self.ttft_ms.is_none() {
            self.ttft_ms = self.started.map(|t| now.duration_since(t).as_millis() as u64);
        }
        if let Some(prev) = self.last_chunk {
            let gap = now.duration_since(prev).as_millis();
            if gap <= STREAM_GAP_MS {
                self.stream_ms += gap as u64;
            }
        }
        self.last_chunk = Some(now);
    }

    fn absorb_usage(&mut self, update: &Value) {
        // Bridge sends `{used, size}` — cumulative context pressure.
        // Last one in the turn wins.
        if let Some(used) = update.get("used").and_then(Value::as_i64) {
            self.context_used = Some(used);
        }
        if let Some(size) = update.get("size").and_then(Value::as_i64) {
            self.context_window = Some(size);
        }
        let cost = update.get("cost");
        if cost.and_then(|c| c.get("currency")).and_then(Value::as_str) == Some("USD") {
            if let Some(amount) = cost.and_then(|c| c.get("amount")).and_then(Value::as_f64) {
                self.cost_usd = Some(amount);
            }
        }
        // Live context meter: `used\tsize`, either side may be empty.
        if self.context_used.is_some() || self.context_window.is_some() {
            crate::observe_usage(self.context_used, self.context_window);
            let fmt = |v: Option<i64>| v.map(|n| n.to_string()).unwrap_or_default();
            crate::emit_progress(
                "usage",
                &format!("{}\t{}", fmt(self.context_used), fmt(self.context_window)),
            );
        }
    }

    fn finish(mut self) -> TurnOutcome {
        // A child the bridge never closed cannot outlive the turn. Innermost
        // first, so a nested child's result is in its parent before that
        // parent's own result is taken.
        let end = if self.stop_reason == "cancelled" {
            "cancelled"
        } else {
            "completed"
        };
        for i in (0..self.children.len()).rev() {
            let key = self.children[i].out.session_id.clone();
            self.set_state(&key, end);
        }
        self.main.flush_message();
        // If the whole message came after the last tool call, `message` is
        // still populated — keep it as the outcome's headline text.
        let message = if self.main.message.trim().is_empty() {
            self.main.last_message().unwrap_or_default().to_string()
        } else {
            self.main.message.trim().to_string()
        };
        let children = self
            .children
            .into_iter()
            .map(|c| ChildOutcome {
                events: c.t.events,
                ..c.out
            })
            .collect();
        TurnOutcome {
            message,
            thoughts: self.main.thoughts.trim().to_string(),
            events: self.main.events,
            children,
            model: None,
            context_used: self.context_used,
            context_window: self.context_window,
            cost_usd: self.cost_usd,
            plan: self.plan,
            stream_ms: self.stream_ms,
            ttft_ms: self.ttft_ms,
            prompt_usage: self.prompt_usage,
            stop_reason: self.stop_reason,
        }
    }
}

/// The live `plan` push: the checklist shape the shell already draws
/// (`text` / `done` / `in_progress`), so Swift does no status mapping.
pub fn plan_progress_json(plan: &[PlanEntry]) -> String {
    Value::Array(
        plan.iter()
            .map(|e| {
                json!({
                    "text": e.content,
                    "done": e.status == "completed",
                    "in_progress": e.status == "in_progress",
                })
            })
            .collect(),
    )
    .to_string()
}

/// Parse a `plan` frame's `entries`. Unknown statuses read as `pending`;
/// entries without text are skipped (nothing to show).
pub fn plan_from(update: &Value) -> Option<Vec<PlanEntry>> {
    let entries = update.get("entries")?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|e| {
                let content = e.get("content").and_then(Value::as_str)?.trim();
                if content.is_empty() {
                    return None;
                }
                let status = e
                    .get("status")
                    .and_then(Value::as_str)
                    .filter(|s| matches!(*s, "in_progress" | "completed"))
                    .unwrap_or("pending");
                Some(PlanEntry {
                    content: content.to_string(),
                    status: status.to_string(),
                    priority: e
                        .get("priority")
                        .and_then(Value::as_str)
                        .unwrap_or("medium")
                        .to_string(),
                })
            })
            .collect(),
    )
}

fn chunk_text(update: &Value) -> Option<String> {
    let content = update.get("content")?;
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    if let Some(t) = content.get("text").and_then(Value::as_str) {
        return Some(t.to_string());
    }
    // Some builds send content as an array of typed parts or strings.
    if let Some(arr) = content.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|p| {
                if let Some(s) = p.as_str() {
                    Some(s)
                } else {
                    p.get("text").and_then(Value::as_str)
                }
            })
            .collect();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

/// A file-backed transcript log, for callers that want the frames on disk.
pub fn file_log(path: &Path) -> Result<Log> {
    let f = std::fs::File::create(path)?;
    Ok(Arc::new(Mutex::new(Box::new(f))))
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_frame_becomes_the_turns_plan_and_replaces_the_previous_one() {
        let mut acc = Accumulator::default();
        acc.absorb(&json!({"update": {"sessionUpdate": "plan", "entries": [
            {"content": "Read the code", "priority": "high", "status": "pending"},
            {"content": "Write the fix", "priority": "high", "status": "pending"}]}}));
        acc.absorb(&json!({"update": {"sessionUpdate": "plan", "entries": [
            {"content": "Read the code", "priority": "high", "status": "completed"},
            {"content": "Write the fix", "priority": "low", "status": "in_progress"},
            {"content": "  ", "priority": "low", "status": "pending"},
            {"content": "Run tests", "status": "weird"}]}}));
        let plan = acc.finish().plan.expect("plan");
        let got: Vec<_> = plan.iter().map(|e| (e.content.as_str(), e.status.as_str())).collect();
        assert_eq!(
            got,
            [("Read the code", "completed"), ("Write the fix", "in_progress"), ("Run tests", "pending")]
        );
        assert_eq!(plan[2].priority, "medium");
    }

    #[test]
    fn plan_progress_json_uses_the_checklist_shape() {
        let plan = vec![
            PlanEntry { content: "a".into(), status: "completed".into(), priority: "high".into() },
            PlanEntry { content: "b".into(), status: "in_progress".into(), priority: "high".into() },
        ];
        let v: Value = serde_json::from_str(&plan_progress_json(&plan)).unwrap();
        assert_eq!(v[0], json!({"text": "a", "done": true, "in_progress": false}));
        assert_eq!(v[1], json!({"text": "b", "done": false, "in_progress": true}));
    }

    #[test]
    fn a_childs_plan_is_not_the_turns_plan() {
        let mut acc = Accumulator { root_session_id: "root".into(), ..Default::default() };
        acc.absorb(&json!({"sessionId": "kid", "update": {"sessionUpdate": "plan",
            "entries": [{"content": "x", "priority": "low", "status": "pending"}]}}));
        assert!(acc.finish().plan.is_none());
    }

    #[test]
    fn no_plan_frame_means_none() {
        assert!(Accumulator::default().finish().plan.is_none());
    }

    #[test]
    fn usage_update_keeps_context_and_usd_cost() {
        let mut acc = Accumulator::default();
        // Shape claude-agent-acp sends; Codex omits `cost`.
        acc.absorb(
            &json!({"update": {"sessionUpdate": "usage_update", "used": 1200, "size": 200000,
                                      "cost": {"amount": 0.042, "currency": "USD"}}}),
        );
        acc.absorb(
            &json!({"update": {"sessionUpdate": "usage_update", "used": 1500, "size": 200000}}),
        );
        let out = acc.finish();
        assert_eq!(out.context_used, Some(1500));
        assert_eq!(out.context_window, Some(200000));
        assert_eq!(out.cost_usd, Some(0.042));
    }

    #[test]
    fn non_usd_cost_is_ignored() {
        let mut acc = Accumulator::default();
        acc.absorb(
            &json!({"update": {"sessionUpdate": "usage_update", "used": 10,
                                      "cost": {"amount": 5.0, "currency": "EUR"}}}),
        );
        assert_eq!(acc.finish().cost_usd, None);
    }

    #[test]
    fn time_to_first_token_is_measured_from_the_prompt_to_the_first_chunk() {
        let mut acc = Accumulator {
            started: Some(std::time::Instant::now() - Duration::from_millis(300)),
            ..Default::default()
        };
        let chunk = json!({"update": {"sessionUpdate": "agent_message_chunk",
                                       "content": {"type": "text", "text": "hi"}}});
        acc.absorb(&chunk);
        let first = acc.ttft_ms.expect("first chunk sets it");
        assert!((300..2_000).contains(&first), "ttft {first}");
        // A later chunk, however slow, never moves it.
        std::thread::sleep(Duration::from_millis(20));
        acc.absorb(&chunk);
        assert_eq!(acc.finish().ttft_ms, Some(first));
        // No chunk at all (tool-only turn) = no figure, not 0.
        let quiet = Accumulator { started: Some(std::time::Instant::now()), ..Default::default() };
        assert_eq!(quiet.finish().ttft_ms, None);
    }

    #[test]
    fn prompt_usage_reads_the_reply_and_derives_the_cache_hit_rate() {
        // Both bridges: `inputTokens` excludes cache reads/writes.
        let u = PromptUsage::from_json(&json!({
            "inputTokens": 100, "outputTokens": 40, "cachedReadTokens": 800, "cachedWriteTokens": 100
        }))
        .unwrap();
        assert_eq!(u.cache_hit_pct(), Some(80.0));
        // Cache reads reported as 0 is a real 0%.
        let cold = PromptUsage::from_json(&json!({"inputTokens": 50, "cachedReadTokens": 0})).unwrap();
        assert_eq!(cold.cache_hit_pct(), Some(0.0));
        // The bridge did not say anything about the cache: no figure.
        let none = PromptUsage::from_json(&json!({"inputTokens": 50, "outputTokens": 5})).unwrap();
        assert_eq!(none.cache_hit_pct(), None);
        // Nothing usable at all.
        assert!(PromptUsage::from_json(&json!({})).is_none());
        assert!(PromptUsage::from_json(&json!({"inputTokens": -1})).is_none());
    }
}

/// Longest output kept per tool call: head and tail halves, so the start of a
/// listing and the error at the end of a build both survive.
const TOOL_OUTPUT_MAX_BYTES: usize = 32 * 1024;

fn cap_output(s: &str) -> String {
    if s.len() <= TOOL_OUTPUT_MAX_BYTES {
        return s.to_string();
    }
    let half = TOOL_OUTPUT_MAX_BYTES / 2;
    let mut a = half;
    while !s.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = s.len() - half;
    while !s.is_char_boundary(b) {
        b += 1;
    }
    format!("{}\n… [{} bytes omitted] …\n{}", &s[..a], b - a, &s[b..])
}

/// The exit code and printed output of a `tool_call_update`.
///
/// ACP leaves `rawOutput` as "any JSON value" and has no exit-code field
/// (agentclientprotocol.com/protocol/tool-calls), so this reads the shapes
/// bridges are known to send and ignores the rest:
/// - `content: [{type:"content", content:{type:"text", text}}]` — the text;
/// - `rawOutput` as a string, or an object with `exit_code` / `exitCode` /
///   `exit_status` and `aggregated_output` / `formatted_output` / `output` /
///   `stdout` + `stderr`.
fn tool_output(update: &Value) -> (Option<i32>, String) {
    let mut text = String::new();
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for c in content {
            if c.get("type").and_then(Value::as_str) != Some("content") {
                continue;
            }
            let t = c
                .get("content")
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .and_then(|b| b.get("text"))
                .and_then(Value::as_str);
            if let Some(t) = t {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(t);
            }
        }
    }
    let mut exit = None;
    match update.get("rawOutput") {
        Some(Value::String(s)) if text.trim().is_empty() => text = s.clone(),
        Some(Value::Object(o)) => {
            exit = ["exit_code", "exitCode", "exit_status", "exitStatus"]
                .iter()
                .find_map(|k| o.get(*k).and_then(Value::as_i64))
                .and_then(|n| i32::try_from(n).ok());
            if text.trim().is_empty() {
                let pick = |k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty());
                if let Some(s) = ["aggregated_output", "formatted_output", "output"]
                    .iter()
                    .find_map(|k| pick(k))
                {
                    text = s.to_string();
                } else {
                    for k in ["stdout", "stderr"] {
                        if let Some(s) = pick(k) {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(s);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    (exit, cap_output(text.trim_end()))
}

#[cfg(test)]
mod tool_output_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_to_our_own_tool_says_what_it_did_and_not_what_was_typed() {
        // The loop guard tells calls apart by name and arguments.
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = seen.clone();
        let before = crate::set_tool_observer(Some(Box::new(move |t: &str, args| sink.borrow_mut().push((t.to_string(), args.is_some())))));
        let mut acc = Accumulator { root_session_id: "s".into(), ..Default::default() };
        for u in [
            json!({"sessionUpdate":"tool_call","toolCallId":"1","title":"chorus: browser","kind":"execute",
                   "rawInput":{"server":"chorus","tool":"browser","arguments":{"action":"open","url":"http://localhost:3000/a?token=abc"}}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"1","title":"chorus: browser","status":"completed"}),
            json!({"sessionUpdate":"tool_call","toolCallId":"2","title":"mcp__chorus__browser","kind":"other",
                   "rawInput":{"action":"type","ref":3,"text":"private words"}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"2","status":"completed"}),
            // Claude: the arguments follow, without a title.
            json!({"_meta":{"claudeCode":{"toolName":"x"}},"sessionUpdate":"tool_call","toolCallId":"3","title":"chorus: browser","kind":"other","rawInput":{}}),
            json!({"_meta":{"claudeCode":{"toolName":"x"}},"sessionUpdate":"tool_call_update","toolCallId":"3","rawInput":{"action":"look"}}),
            json!({"_meta":{"claudeCode":{"toolName":"x"}},"sessionUpdate":"tool_call_update","toolCallId":"3","status":"completed"}),
        ] {
            acc.absorb(&json!({"sessionId": "s", "update": u}));
        }
        crate::set_tool_observer(before);
        let titles: Vec<String> = acc.main.events.iter().filter_map(|e| match e {
            AgentEvent::ToolCall { title, .. } | AgentEvent::ToolResult { title, .. } => Some(title.clone()),
            _ => None,
        }).collect();
        let open = "chorus: browser (open http://localhost:3000/a)";
        let typed = "mcp__chorus__browser (type)";
        let look = "chorus: browser (look)";
        assert_eq!(titles, [open, open, typed, typed, look, look]);
        assert_eq!(*seen.borrow(), [(open.to_string(), true), (typed.into(), true), (look.into(), true)]);
    }

    /// A build that prints nothing is work, not a hang.
    #[test]
    fn a_call_is_open_until_it_reports_its_end() {
        let mut acc = Accumulator::default();
        let mut say = |u: Value| {
            acc.absorb(&json!({ "update": u }));
            acc.in_tool()
        };
        assert!(say(json!({"sessionUpdate":"tool_call","toolCallId":"1","title":"make","kind":"execute","status":"in_progress"})));
        assert!(say(json!({"sessionUpdate":"tool_call","toolCallId":"2","title":"ls","kind":"execute","status":"in_progress"})));
        assert!(say(json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed"})));
        assert!(!say(json!({"sessionUpdate":"tool_call_update","toolCallId":"2","status":"failed"})));
        assert!(!say(json!({"sessionUpdate":"tool_call","toolCallId":"3","title":"cat a","status":"completed"})));
        assert!(!say(json!({"sessionUpdate":"tool_call_update","toolCallId":"3","status":"pending"})));
        let results = acc.main.events.iter().filter(|e| matches!(e, AgentEvent::ToolResult { .. })).count();
        assert_eq!(results, 2, "a step on the way is not a result");
    }

    /// The frames claude-agent-acp sends for one Bash and one Edit call.
    #[test]
    fn claude_calls_get_their_real_name_and_one_diff() {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = seen.clone();
        let before = crate::set_tool_observer(Some(Box::new(move |t: &str, _| sink.borrow_mut().push(t.to_string()))));
        let meta = json!({"claudeCode": {"toolName": "Bash"}});
        let diff = |new: &str| json!([{"type":"diff","path":"/p/a.rs","oldText":"a","newText":new}]);
        let mut acc = Accumulator { root_session_id: "s".into(), ..Default::default() };
        for u in [
            json!({"sessionUpdate":"tool_call","toolCallId":"1","title":"Terminal","kind":"execute","rawInput":{},"_meta":meta}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"1","title":"cargo test","kind":"execute","rawInput":{"command":"cargo test"},"_meta":meta}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"1","status":"completed","rawOutput":"ok","_meta":meta}),
            json!({"sessionUpdate":"tool_call","toolCallId":"2","title":"Edit","kind":"edit","rawInput":{},"_meta":meta}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"2","title":"Edit a.rs","rawInput":{"file_path":"/p/a.rs"},"content":diff("b"),"_meta":meta}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"2","content":diff("c"),"_meta":meta}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"2","status":"completed","_meta":meta}),
        ] {
            acc.absorb(&json!({"sessionId": "s", "update": u}));
        }
        crate::set_tool_observer(before);
        assert_eq!(*seen.borrow(), ["cargo test", "Edit a.rs"]);
        let ev = |title: &str, kind: &str| AgentEvent::ToolCall { title: title.into(), kind: kind.into() };
        let done = |title: &str, output: &str| AgentEvent::ToolResult {
            title: title.into(), status: "completed".into(), exit: None, output: output.into(),
        };
        assert_eq!(
            acc.finish().events,
            [
                ev("cargo test", "execute"),
                done("cargo test", "ok"),
                ev("Edit a.rs", "edit"),
                AgentEvent::Diff { path: "/p/a.rs".into(), old: "a".into(), new: "c".into() },
                done("Edit a.rs", ""),
            ]
        );
    }

    #[test]
    fn reads_text_content_and_exit_code() {
        let u = json!({
            "content": [{"type":"content","content":{"type":"text","text":"ok\n"}}],
            "rawOutput": {"exit_code": 101, "stdout": "ignored when content has text"}
        });
        assert_eq!(tool_output(&u), (Some(101), "ok".to_string()));
        let u = json!({"rawOutput": {"exitCode": 0, "stdout": "a", "stderr": "b"}});
        assert_eq!(tool_output(&u), (Some(0), "a\nb".to_string()));
        assert_eq!(tool_output(&json!({"rawOutput": "plain"})), (None, "plain".to_string()));
        assert_eq!(tool_output(&json!({})), (None, String::new()));
    }

    #[test]
    fn huge_output_keeps_both_ends() {
        let big = format!("START{}END", "x".repeat(100_000));
        let out = cap_output(&big);
        assert!(out.len() < 33_000 && out.starts_with("START") && out.ends_with("END"));
    }
}

/// Spare bridges, started ahead of the turn that will use them.
///
/// Spawning a bridge costs npx resolving the package, node booting, the
/// `initialize` round trip and `session/new` (which for Claude starts the CLI
/// underneath) — measured at several seconds before the first token. None of
/// that depends on the prompt, so it can happen while the user types or while
/// the previous turn answers.
///
/// A spare is keyed by everything that shaped it — command (so the sandbox
/// profile), environment, MCP servers, mode, cwd — and is only handed to a
/// turn whose config matches exactly. The model is switched when it is taken.
/// Anything else gets a cold start. Each spare is a fresh
/// `session/new` that was never prompted: the ledger remains the only history
/// (rule 2.2), the provider holds nothing from earlier turns.
pub mod warm {
    use super::{CodexAgent, CodexConfig};
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// An idle node process is not free; one spare per config, few configs.
    const MAX_SPARES: usize = 2;
    /// A spare unused this long is killed. Long enough to cover reading an
    /// answer and typing the next message.
    const IDLE: Duration = Duration::from_secs(10 * 60);

    struct Spare {
        key: u64,
        born: Instant,
        agent: Option<CodexAgent>,
    }

    static POOL: Mutex<Vec<Spare>> = Mutex::new(Vec::new());

    fn enabled() -> bool {
        !matches!(
            std::env::var("CHORUS_BRIDGE_PREWARM").as_deref(),
            Ok("off" | "0" | "false")
        )
    }

    /// `None` when the config must never be shared: a transcript sink is tied
    /// to the turn that asked for it.
    pub fn key(cwd: &Path, cfg: &CodexConfig) -> Option<u64> {
        if cfg.log.is_some() {
            return None;
        }
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let mut h = DefaultHasher::new();
        cwd.hash(&mut h);
        cfg.command.hash(&mut h);
        cfg.env.hash(&mut h);
        cfg.mcp_servers.to_string().hash(&mut h);
        cfg.mode.hash(&mut h);
        // Which model is switched on a running session; back to "whatever the
        // account defaults to" is not something that can be asked for.
        cfg.model.is_some().hash(&mut h);
        Some(h.finish())
    }

    /// Drop spares that are too old. Their `Drop` kills the process group.
    fn evict(pool: &mut Vec<Spare>) {
        pool.retain(|s| s.agent.is_none() || s.born.elapsed() < IDLE);
    }

    /// Start a spare for `cfg` in the background, unless one is already
    /// there or being started. Never blocks and never fails the caller.
    pub fn prewarm(cwd: &Path, cfg: &CodexConfig) {
        if !enabled() {
            return;
        }
        let Some(key) = key(cwd, cfg) else { return };
        {
            let Ok(mut pool) = POOL.lock() else { return };
            evict(&mut pool);
            if pool.iter().any(|s| s.key == key) {
                return;
            }
            if pool.len() >= MAX_SPARES {
                // Oldest ready spare goes; one still starting is left alone.
                if let Some(i) = pool.iter().position(|s| s.agent.is_some()) {
                    pool.remove(i);
                } else {
                    return;
                }
            }
            // Placeholder: a second call for the same key while this one
            // starts must not spawn a twin.
            pool.push(Spare { key, born: Instant::now(), agent: None });
        }
        let cwd = cwd.to_path_buf();
        let cfg = cfg.clone();
        std::thread::spawn(move || {
            crate::WARMING.with(|w| w.set(true));
            let started = CodexAgent::start_cold(&cwd, cfg).ok();
            let Ok(mut pool) = POOL.lock() else { return };
            match (pool.iter_mut().find(|s| s.key == key && s.agent.is_none()), started) {
                (Some(slot), Some(agent)) => {
                    slot.agent = Some(agent);
                    slot.born = Instant::now();
                }
                // Taken out (evicted, or a turn went cold) while starting:
                // the process is dropped here, which kills it.
                (None, _) => {}
                (Some(_), None) => pool.retain(|s| !(s.key == key && s.agent.is_none())),
            }
            reap_later();
        });
    }

    /// Hand out the spare for `cfg`, if there is one and it is still alive.
    /// One that is still starting is waited for: it has a head start on
    /// anything started now.
    pub(super) fn take(cwd: &Path, cfg: &CodexConfig) -> Option<CodexAgent> {
        let key = key(cwd, cfg)?;
        loop {
            {
                let mut pool = POOL.lock().ok()?;
                evict(&mut pool);
                let i = pool.iter().position(|s| s.key == key)?;
                if pool[i].agent.is_some() {
                    let mut agent = pool.remove(i).agent?;
                    return agent.agent.is_alive().then_some(agent);
                }
            }
            if crate::was_cancelled() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Kill every spare (app quit, tests).
    pub fn clear() {
        if let Ok(mut pool) = POOL.lock() {
            pool.clear();
        }
    }

    /// One background sweep per idle period, so a spare nobody takes does not
    /// outlive `IDLE` by much even when no turn runs.
    fn reap_later() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static RUNNING: AtomicBool = AtomicBool::new(false);
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(60));
            let Ok(mut pool) = POOL.lock() else { break };
            evict(&mut pool);
            if pool.is_empty() {
                RUNNING.store(false, Ordering::SeqCst);
                break;
            }
        });
    }
}
