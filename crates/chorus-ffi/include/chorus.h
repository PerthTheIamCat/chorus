/* Chorus core — C ABI for the native shells.
 *
 * Every returned `char *` is owned by the caller and must be passed to
 * `chorus_string_free`. Every such string is JSON: either the documented
 * success shape or {"ok":false,"error":"..."}.
 *
 * `ChorusEngine *` is opaque; free with `chorus_engine_free`.
 * All calls block — invoke them off the UI thread.
 */
#ifndef CHORUS_H
#define CHORUS_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ChorusEngine ChorusEngine;

/* Free a string returned by any chorus_* function. */
void chorus_string_free(char *p);

/* Open a store (creating if needed) and start a new session.
 * Returns NULL on failure. */
ChorusEngine *chorus_engine_open(const char *db_path,
                                 const char *cwd,
                                 const char *title);

/* Reattach to an existing session by id. Returns NULL on failure. */
ChorusEngine *chorus_engine_reopen(const char *db_path, int64_t session_id);

/* New sessions start as drafts: no row until the first message.
 * chorus_draft_open returns the draft for cwd, reusing an unsent one:
 * {"ok":true,"draft":{"id":N,"db":"...","cwd":"..."},"reused":bool}
 * chorus_draft_commit creates the session on first send and returns its
 * engine (NULL on failure; the draft stays for a retry). */
char *chorus_draft_open(const char *db_path, const char *cwd);
ChorusEngine *chorus_draft_commit(uint64_t draft_id, const char *title);

/* Sessions with nothing in them (no event, attachment, fork or child);
 * keep = the open session or -1, never listed. {"ok":true,"ids":[N,...]}
 * The delete re-checks in one transaction and returns the ids deleted. */
char *chorus_empty_sessions(const char *db_path, int64_t keep);
char *chorus_delete_empty_sessions(const char *db_path, int64_t keep);

/* Free an engine handle. */
void chorus_engine_free(ChorusEngine *e);

/* The session's numeric id, or -1 if `e` is NULL. */
int64_t chorus_engine_session_id(const ChorusEngine *e);

/* Curated integration catalog. JSON list includes reviewed entries and
 * install/project state. Actions: install, update, remove, enable, disable. */
char *chorus_catalog_list_json(const char *project);

/* Installed vs. latest upstream version per managed tool (network; off the main thread). */
char *chorus_catalog_latest_json(void);

/* Per provider: CLI and ACP bridge versions, installed vs. latest (network; off the main thread). */
char *chorus_provider_versions_json(void);

/* Update one provider's ACP bridge ("claude" | "codex") to npm's latest. */
char *chorus_bridge_update_json(const char *agent);
char *chorus_catalog_action_json(const char *project, const char *id,
                                 const char *action);

/* What an action would create or remove ({"ok":true,"plan":{items:[...]}}).
 * Touches nothing. Same arguments as chorus_catalog_action_json. */
char *chorus_catalog_plan_json(const char *project, const char *id,
                               const char *action);

/* Per-integration dashboard: {"ok":true,"dashboard":{...}}. Read-only. */
char *chorus_catalog_dashboard_json(const char *project, const char *id);

/* Run a "run" action: {"ok":true,"result":{"ok":bool,"output":"..."}}.
 * Confirm the action's effects with the user first. */
char *chorus_catalog_run_json(const char *project, const char *id, const char *key);

/* Phase of the running catalog action: {"ok":true,"progress":null|{id,current,done}}. */
char *chorus_catalog_progress_json(void);

/* Import original bytes and optional prepared text or normalized image.
 * Pass NULL for absent strings/data. Prepared text and normalized image are
 * mutually exclusive. JSON: {"ok":true,"attachment":{"id":N,"name":"...",
 * "media_type":"...","size":N,"status":"staged","readable":bool}}. */
char *chorus_import_attachment(ChorusEngine *e, const char *name,
                               const char *media_type,
                               const uint8_t *bytes, size_t bytes_len,
                               const char *derived_text,
                               const uint8_t *normalized_image,
                               size_t normalized_image_len,
                               const char *normalized_image_mime);

/* List attachment metadata for this session.
 * JSON: {"ok":true,"attachments":[{id,name,media_type,size,status,readable}]} */
char *chorus_list_attachments(const ChorusEngine *e);

/* Tombstone a session attachment. JSON: {"ok":true}. */
char *chorus_delete_attachment(const ChorusEngine *e, int64_t attachment_id);

/* Run one turn. `allow` != 0 approves permission requests.
 * JSON: {"ok":true,"user_seq":N,"agent_event_count":N,"message":"...",
 *        "context_used":N|null,"context_window":N|null,"stop_reason":"..."} */
char *chorus_run_turn(ChorusEngine *e,
                      const char *agent,
                      const char *prompt,
                      int allow);

/* Attachment-aware turn; attachment_ids_json is a JSON integer array (use
 * "[]" for no files). Same result shape as chorus_run_turn. */
char *chorus_run_turn_with_attachments(ChorusEngine *e, const char *agent,
                                       const char *prompt,
                                       const char *attachment_ids_json,
                                       int allow);

/* A permission callback. `ask_json` is {"agent":"...","tool":"...","kind":"...","detail":"..."};
 * return 0 to deny, 1 to allow once, 2 to allow the same request for the
 * rest of the open session. Called on the calling thread — block here while
 * you show a dialog. */
typedef int (*ChorusPermissionCallback)(void *ctx, const char *ask_json);

/* Run one turn, routing each permission request to `callback`.
 * Same JSON result shape as chorus_run_turn. */
char *chorus_run_turn_interactive(ChorusEngine *e, const char *agent,
                                  const char *prompt,
                                  ChorusPermissionCallback callback, void *ctx);

/* Interactive attachment-aware turn; IDs use the same JSON array format. */
char *chorus_run_turn_interactive_with_attachments(
    ChorusEngine *e, const char *agent, const char *prompt,
    const char *attachment_ids_json,
    ChorusPermissionCallback callback, void *ctx);
/* The normal turn: `agents` is a relay chain (csv), asks go to `callback`,
 * a provider at its limit hands over to the next. JSON as chorus_run_relay. */
char *chorus_run_turn_auto(
    ChorusEngine *e, const char *agents, const char *prompt,
    const char *attachment_ids_json,
    ChorusPermissionCallback callback, void *ctx);

/* The whole session as a JSON array:
 * [{"seq":N,"kind":"msg","actor":"...","body":"...",
 *   "model_id":"..."}, ...]; model_id is null when unavailable. */
char *chorus_transcript_json(const ChorusEngine *e);

/* Only events with seq > `after` (0 = whole session). Same JSON shape.
 * A UI polls this with the highest seq it has rendered. */
char *chorus_events_since(const ChorusEngine *e, int64_t after);

/* A non-null personal_path targets the app-wide store and also works
 * before opening a session. NULL targets the current project. */
char *chorus_set_global_memory(ChorusEngine *e, const char *path);
char *chorus_memory_center(const ChorusEngine *e, const char *personal_path, const char *action_json);
char *chorus_memory_scan(const char *t3_path);
char *chorus_run_memory_team(ChorusEngine *e, const char *agent, const char *prompt, const char *accounts_json);
char *chorus_run_memory_review(ChorusEngine *e, const char *agent, const char *prompt);

/* Memory inspector data: approved facts + the pending proposal queue.
 * JSON: {"ok":true,"facts":["...",...],
 *        "pending":[{"id":N,"scope":N,"text":"..."},...]} */
char *chorus_memory_state(const ChorusEngine *e);

/* Approve (approve != 0) or reject a proposal by id. JSON: {"ok":true} */
char *chorus_memory_review(const ChorusEngine *e, int64_t proposal_id, int approve);

/* The workspace diff since the session's base checkpoint (agent edits).
 * JSON: {"ok":true,"diff":"..."} */
char *chorus_working_diff(const ChorusEngine *e);

/* Take a manual checkpoint. JSON: {"ok":true,"sha":"..."} */
/* Stop every running turn; callable from any thread. {"ok":true,"was_running":bool} */
char *chorus_cancel(void);
/* Stop one session (running or queued turn, and its children); the others keep
 * working. Any thread, no engine handle needed. {"ok":true,"was_running":bool} */
char *chorus_cancel_session(const char *db_path, int64_t session_id);
/* Turns that may run together, the rest wait as `queued`; n <= 0 = default for
 * this machine's memory. {"ok":true,"limit":N,"default":N} */
char *chorus_set_turn_limit(int64_t n);

/* Kill the running agent and its whole process tree. Call from applicationWillTerminate. */
void chorus_shutdown(void);

/* System monitor: typed JSON request (op: snapshot|stop|wait_exit|disk|
 * preview|apply) → {"ok":true,"result":...}. `e` may be NULL; when given,
 * its checkpoint base is protected from checkpoint pruning. Blocking. */
char *chorus_monitor_json(const ChorusEngine *e, const char *request);

/* Skills visible in a workspace (chorus/project/user). {"ok":true,"skills":[{name,description,path,source}]} */
char *chorus_list_skills(const char *cwd);

/* Accounts & usage. Every account of every agent, with Codex's 5h/weekly
   percentages and Claude's last limit hit. Accounts are config dirs. */
char *chorus_usage_report(void);
char *chorus_add_account(const char *agent, const char *name);
char *chorus_remove_account(const char *agent, const char *name);
/* spec = {"label","icon","color","slug"?} -> {"ok":true,"name","dir","login"} */
char *chorus_create_account(const char *agent, const char *spec);
/* The Login button. action = "start" | "status" | "code" | "cancel"; name "" = the
   CLI's own login; code NULL unless action is "code" (goes to the CLI only).
   {"ok":true,"login":null|{"phase":"starting"|"waiting"|"done"|"failed","url","wants_code","error"}} */
char *chorus_login(const char *agent, const char *name, const char *action, const char *code);
/* name "" = the CLI's own login; look = {"label","icon","color"} (missing = cleared) */
char *chorus_set_account_look(const char *agent, const char *name, const char *look);

/* Rename / delete a session by store path (no open engine needed). {"ok":true} */
char *chorus_rename_session(const char *db_path, int64_t id, const char *title);
/* force 0 = refuse while the session's own copy holds work that was never merged */
char *chorus_delete_session(const char *db_path, int64_t id, int32_t force);
/* What would be lost with it: {"ok":true,"files":["..."]} */
char *chorus_unmerged_files(const char *db_path, int64_t id);

/* A session started while its folder was busy works in its own copy of the project. */
/* {"ok":true,"cwd":"...","project":"..."|null}; project = null when there is no copy */
char *chorus_session_place(const ChorusEngine *e);
/* Reads only, no handle. {"ok":true,"files":[...],"left_out":[...],"conflicts":[...]} */
char *chorus_copy_status(const char *cwd);
/* {"ok":true,"result":"merged"|"nothing"|"conflict","files":[...]} */
char *chorus_copy_merge(ChorusEngine *e);
/* Brings the project's side into the copy. {"ok":true,"files":[...],"prompt":"..."} */
char *chorus_copy_take_conflicts(ChorusEngine *e);

/* Re-ask an agent for its models and refresh the cache (slow: opens a session). {"ok":true,"count":N} */
char *chorus_refresh_models(const char *agent_id, const char *cwd);

/* Share memory across a project: facts/approve queue/MCP go to `path`. {"ok":true} */
char *chorus_set_memory_db(ChorusEngine *e, const char *path);

/* Live signals from every running turn, one JSON push per call, on the
 * turn's thread: {"store":"...","session_id":N,"seq":N,"kind":"...","text":"..."}.
 * store = canonical path of the ledger (session ids repeat across ledgers).
 * kind = thought|message|tool|tool_title ("old\tnew")|tool_done ("status\ttitle")|usage ("used\tsize")
 *      |plan (JSON [{text,done,in_progress}] — the agent's whole todo list)
 *      |events (ledger reaches seq: pull the delta)|status (queued|running|idle|failed).
 * `seq` = newest ledger seq known for that session. String valid only during
 * the call. NULL cb clears. Signals only; a dropped push is recovered by the
 * next chorus_reader_events_since. */
typedef void (*chorus_push_cb)(void *ctx, const char *json);
void chorus_set_push_callback(chorus_push_cb cb, void *ctx);

/* Read-only second handle onto one session (SQLite WAL reads while a turn
 * writes). Never touches the engine handle's serial queue (CLAUDE.md 7.7).
 * Open on the engine queue right after opening `e`; then use it on its own
 * thread. NULL on failure. */
typedef struct ChorusReader ChorusReader;
ChorusReader *chorus_reader_open(const ChorusEngine *e);
void chorus_reader_free(ChorusReader *r);
/* Same JSON array as chorus_events_since. */
char *chorus_reader_events_since(const ChorusReader *r, int64_t after);
/* Same JSON as chorus_session_usage. */
char *chorus_reader_usage(const ChorusReader *r);
/* Same JSON as chorus_working_diff, staged in a private index. */
char *chorus_reader_working_diff(const ChorusReader *r);

/* Mark reviewed: snapshot shadow repo as new baseline. JSON: {"ok":true,"base":"..."} */
char *chorus_mark_reviewed(ChorusEngine *e);

/* Check if user committed between turns; advances baseline. JSON: {"ok":true,"moved":bool} */
char *chorus_check_user_commit(ChorusEngine *e);

/* Scoped working diff: scope = session|latest_turn|current_agent, include_projected (0/1). */
char *chorus_working_diff_scoped(const ChorusEngine *e, const char *scope, int include_projected);
char *chorus_reader_working_diff_scoped(const ChorusReader *r, const char *scope, int include_projected);

/* File diff stats report: fast numstat path. JSON: {"ok":true,"report":{...}} */
char *chorus_reader_diff_stats(const ChorusReader *r, const char *scope, int include_projected);

/* Single file diff. JSON: {"ok":true,"diff":"..."} */
char *chorus_reader_file_diff(const ChorusReader *r, const char *scope, const char *path);

char *chorus_snapshot(const ChorusEngine *e, const char *message);

/* Roll the workspace back to `sha` (NULL/"" = the session base).
 * Destructive — confirm with the user first. JSON: {"ok":true} */
char *chorus_restore(const ChorusEngine *e, const char *sha);

/* Reject a hunk selection: reverse-apply `patch` (containing only the
 * rejected hunks) to the workspace. JSON: {"ok":true} */
char *chorus_reject_hunks(const ChorusEngine *e, const char *patch);

/* Run one turn against a relay chain. `agents` is comma-separated names
 * (e.g. "codex,claude-opus,gemini"). On a rate-limit / quota / context
 * failure the chain hands off to the next link automatically.
 * JSON: {"ok":true,"answered_by":"...","message":"...",
 *        "context_used":N|null,"context_window":N|null,"stop_reason":"...",
 *        "handoffs":[["from","to","why"], ...]} */
char *chorus_run_relay(ChorusEngine *e, const char *agents,
                       const char *prompt, int allow);

/* One orchestra-mode turn. Rust picks the lead chain (primary, then backup;
 * "" = Claude Opus at medium / strongest ready model elsewhere), runs the
 * orchestrator read-only whatever `allow` is, and caps its children by
 * `allow` and the three caps. Reply: chorus_run_relay's shape plus
 * "lead":[["agent","model"], ...]. */
char *chorus_run_orchestra(ChorusEngine *e, const char *prompt,
                           const char *attachment_ids_json,
                           const char *primary, const char *backup,
                           int max_concurrency, int max_children,
                           int max_minutes, int allow);

/* Attachment-aware relay chain. attachment_ids_json is a JSON integer array. */
char *chorus_run_relay_with_attachments(ChorusEngine *e, const char *agents,
                                        const char *prompt,
                                        const char *attachment_ids_json,
                                        int allow);

/* Plan mode: one read-only relay turn whose prompt asks for a plan, not
 * changes. Always read-only (no allow). Same JSON as chorus_run_relay_*. */
char *chorus_run_plan_with_attachments(ChorusEngine *e, const char *agents,
                                       const char *prompt,
                                       const char *attachment_ids_json);

/* Answers an agent's `chorus_ask_user`. `question_json` is
 * {"agent":"...","question":"...","reason":"...","options":["..."],
 *  "recommended":1|null,"allow_other":bool}.
 * Write the answer as NUL-terminated UTF-8 into `answer` (at most `cap` bytes)
 * and return non-zero, or return 0 if the person closed the question.
 * Called on an MCP server thread — block while asking. */
typedef int (*ChorusQuestionCallback)(void *ctx, const char *question_json,
                                      char *answer, size_t cap);

/* Who answers questions in the open session; NULL removes it. Tied to the
 * session: call again after every open/reopen. */
void chorus_set_question_callback(ChorusEngine *e,
                                  ChorusQuestionCallback callback, void *ctx);

/* Takes in a credential for an agent's `chorus_request_secret`.
 * `request_json` is {"agent":"...","name":"STRIPE_API_KEY","reason":"..."}.
 * Write the value as NUL-terminated UTF-8 into `value` (at most `cap` bytes)
 * and return how long to keep it: 1 this run only, 2 this project, 3 every
 * project — or return 0 if the person cancelled. The value goes to the
 * Keychain only; the agent never sees it. Called on an MCP server thread. */
typedef int (*ChorusSecretCallback)(void *ctx, const char *request_json,
                                    char *value, size_t cap);
void chorus_set_secret_callback(ChorusEngine *e,
                                ChorusSecretCallback callback, void *ctx);

/* Answers an agent's `chorus_offer_variants`. `offer_json` is
 * {"agent","title","variants":[{"label","kind":"image"|"url","target","note"}],
 *  "recommended":0|null}. Write the choice as JSON into `answer`:
 * {"chosen":1|null,"comments":[{"variant":0,"x":0.4,"y":0.2,"text":"..."}],
 *  "note":"..."} and return non-zero, or return 0 if the card was closed. */
typedef int (*ChorusVariantsCallback)(void *ctx, const char *offer_json,
                                      char *answer, size_t cap);
void chorus_set_variants_callback(ChorusEngine *e,
                                  ChorusVariantsCallback callback, void *ctx);

/* Does one thing in the shell's browser for an agent's `browser` tool. Request
 * and reply are JSON, described at `Driver` in chorus-core/src/browser.rs.
 * Return a malloc'ed string (freed by the engine), or NULL when there is no
 * browser any more. Called on an MCP server thread. */
typedef char *(*ChorusBrowserCallback)(void *ctx, const char *request_json);
void chorus_set_browser_callback(ChorusEngine *e,
                                 ChorusBrowserCallback callback, void *ctx);
/* The script every page of that browser runs before its own. Static. */
const char *chorus_browser_page_script(void);

/* Computer use (the `computer` and `app` MCP tools) on/off for the open
 * session. Off by default. Read-only turns may only look; interactive turns
 * ask through the permission callback (kind "computer"): once per turn for an
 * app or for seeing the whole screen, and for every action with the mouse. */
void chorus_set_computer_use(ChorusEngine *e, int on);

/* Each step an agent takes inside an app, to draw where it is working:
 * {"event":"act","agent","app","what","x","y"} (screen points from the top
 * left; no x, y for menus and keys), then {"event":"end"}. Called on a
 * background thread; NULL cb stops it. */
void chorus_set_app_control_callback(void (*cb)(void *ctx, const char *json), void *ctx);

/* Paired agents outside Chorus may use apps through a loopback MCP server.
 * Start once at launch; cb gets the computer-use ask JSON plus "outside":true
 * on a background thread and blocks (non-zero = allow).
 * chorus_outside_json op: "list" | "pair" (arg = name) | "remove" (arg = id) |
 * "stop". Both return {ok, port, agents:[{id,name}], problem,
 * setup:[{label,text}]}; setup only from "pair", and it holds the token: show
 * it once, never store it. Free with chorus_string_free. */
char *chorus_outside_start(int (*cb)(void *ctx, const char *json), void *ctx);
char *chorus_outside_json(const char *op, const char *arg);

/* Claude uses the user's own Chrome via the Claude in Chrome extension
 * (sets CLAUDE_CODE_ENABLE_CFC=1 on the Claude bridge). Off by default. */
void chorus_set_claude_chrome(ChorusEngine *e, int on);

/* Allow Claude Code's own auto memory (~/.claude/projects/<p>/memory) instead
 * of setting CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 on the Claude bridge. Off by
 * default so Chorus memory stays the single source. */
void chorus_set_claude_auto_memory(ChorusEngine *e, int on);

/* Every folder of the session's project as a JSON array of paths; agents see
 * and (outside read-only turns) may edit the others too.
 * {"ok":true,"folders":[kept…]} or {"error":...}. */
char *chorus_set_project_folders(ChorusEngine *e, const char *json);

/* Deny the agent reading .env* and key files; Chorus passes the project .env
 * as environment instead. On by default. */
void chorus_set_hide_secret_files(ChorusEngine *e, int on);

/* [{"name","kind","fingerprint"}] — remembered secrets, never values. */
char *chorus_secrets_json(void);

/* Forget one secret ("$NAME" or "NAME"): {"ok":true} or {"error":...}. */
char *chorus_secret_forget(const char *name);

/* {"supported":b,"screen_recording":b,"accessibility":b}. request != 0 first
 * shows macOS's Screen Recording prompt (shown once per app). */
char *chorus_computer_permissions_json(int request);

/* Rewind to just before the user's message seq. code: restore the files as
 * they were when it was sent (current tree snapshotted first, see "backup").
 * conversation: continue in a fork ending right before it — nothing deleted.
 * -> {"ok":true,"session_id":N,"text":"...","code_restored":b,"backup":sha|null} */
char *chorus_rewind_before_json(ChorusEngine *e, int64_t seq, int code,
                                int conversation);

/* The message to send (with the user's permission) when a plan is approved. */
char *chorus_plan_approved_prompt(void);

/* Ask the local-only router to propose among supplied candidate tuples.
 * task_json and candidates_json must match chorus_core::router TaskSummary and
 * CandidateSet JSON. preset is "economy" | "balanced" | "max"; NULL or an
 * unknown name means balanced. Candidates without "tier" get one from the
 * curated table (CHORUS_MODEL_TIERS overrides). JSON success:
 * {"ok":true,"route":{"status":..., "result":...}}; routing unavailability
 * is returned in route, not error. */
char *chorus_route_json(const char *task_json, const char *candidates_json,
                        const char *model, const char *preset);

/* The session's route preset, or "preset":null when not set this run (apply
 * the Settings default with chorus_set_route_preset). Lists every preset for
 * the composer menu.
 * JSON: {"ok":true,"preset":"balanced"|null,"label":"สมดุล"|null,
 *        "presets":[{"id":"economy","label":"ประหยัด","hint":"..."}, ...]} */
char *chorus_route_preset(const ChorusEngine *e);

/* Set the session's route preset ("economy" | "balanced" | "max"). Unknown
 * names are an error. Kept across engine reopen for this process only.
 * JSON: same shape as chorus_route_preset. */
char *chorus_set_route_preset(ChorusEngine *e, const char *preset);

/* Local Ollama router setup. Inventory success:
 * {"ok":true,"models":[{"name":"...","digest":...,"size_bytes":...}]}.
 * Pull success: {"ok":true}; failures use the standard error shape.
 * Pull may block for up to two hours; call off the UI thread. */
char *chorus_router_models_json(const char *model);
char *chorus_router_pull_json(const char *model);

/* 1-Click In-Process Model Storage & Lifecycle Management.
 * JSON: {"ok":true,"models":[{"status":"not_installed"|"ready"|"corrupted",...}]} */
char *chorus_model_manager_list_json(void);

/* Atomically verify and install a downloaded temporary file into
 * ~/Library/Application Support/Chorus/models/
 * JSON: {"ok":true,"path":"..."} */
char *chorus_model_manager_finalize_json(const char *temp_path, const char *model_id);

/* Delete a local model file to reclaim disk space.
 * JSON: {"ok":true,"deleted":bool} */
char *chorus_model_manager_delete_json(const char *model_id);

/* Compare mode: fork the session per agent, run `prompt` on each.
 * JSON: {"ok":true,"branches":[{"agent":"...","session_id":N,
 *        "message":"...","stop_reason":"...","error":null}, ...]} */
char *chorus_compare(ChorusEngine *e, const char *agents,
                     const char *prompt, int allow);

/* Compare with scoring/judging. `agents` CSV (`codex,codex+orchestra`);
 * `options_json` e.g. {"score":true,"judge":true,"discriminating_test":false,
 * "judge_agent":""} or NULL. Same JSON as chorus_compare plus per-branch
 * "score" and a top-level "verdict" when judged. */
char *chorus_compare_ex(ChorusEngine *e, const char *agents,
                        const char *prompt, int allow,
                        const char *options_json);

/* Stored compare results, newest first, with per-(agent,mode) stats.
 * JSON: {"ok":true,"results":[...],"stats":[...]} */
char *chorus_compare_results_json(ChorusEngine *e, int limit);

/* Cross-provider review after a turn that changed files. NULL/empty
 * reviewer turns it off. criteria_json: JSON string array or NULL. */
char *chorus_set_cross_review(ChorusEngine *e, const char *reviewer,
                              const char *criteria_json);

/* Hand the session to `to`. `goal` required; `done_json`/`pending_json`
 * are JSON string arrays or NULL.
 * JSON: {"ok":true,"handoff_seq":N,"from":"...","to":"...",
 *        "brief_markdown":"...","brief_json":"...","echo_back":"...",
 *        "stop_reason":"..."} */
char *chorus_handoff(ChorusEngine *e,
                     const char *to,
                     const char *reason,
                     const char *goal,
                     const char *done_json,
                     const char *pending_json,
                     int allow);

#ifdef __cplusplus
}
#endif


/* Warm tier (summary rungs). `chorus_compact` may be slow — it can run a
 * local model per event — so call it off the UI thread and never inside a
 * turn. Context assembly reads these rows and never generates them. */
char *chorus_uncompacted(const ChorusEngine *e);
/* JSON: {"ok":true,"compacted":N,"remaining":N,"model":"...",
 *        "took_ms":N,"hit_budget":true|false}
 * A pass stops at whichever comes first, `limit` events or an internal wall
 * clock budget (CHORUS_COMPACT_BUDGET_MS, default 3s), and always reports
 * what is left — so calling it again after the next turn is the whole
 * catch-up strategy. `hit_budget` means slow summariser, not failure. */
char *chorus_compact(const ChorusEngine *e, int limit);

/* goal / done / pending / constraints for this session. */
char *chorus_task_state(const ChorusEngine *e);
/* Turns that read something from outside the project (E2): {"ok","turns":[{"user_seq","last_seq","label","sources"}]} */
char *chorus_turn_taints_json(const ChorusEngine *e);

/* Last stored usage for this session (seeds the context meter on reopen).
 * JSON: {"ok":true,"usage":null|{"context_used":N|null,"context_window":N|null,
 *        "tokens_in":N,"tokens_out":N,"cost_usd":X|null,"updated_ms":N}} */
char *chorus_session_usage(const ChorusEngine *e);

/* Exactly the context a turn would hand an agent right now, assembled from
 * the ledger. Not a description of it — the thing itself. */
char *chorus_assembled_context(const ChorusEngine *e, long long budget);

/* Context inspector data (tokens per tier, demoted/dropped turns, memory facts
 * with score, and — for a non-empty `target` agent — a preview of what that
 * agent would get now). Read-only. JSON {"ok":true,"inspection":{...}}.
 * "live":{agent,text,tokens,sent_tokens} when this session's agent is still
 * running: `text` is all it would be sent before the next message. */
char *chorus_context_inspect(const ChorusEngine *e, long long budget, const char *target);

/* Every session in db_path, newest activity first. Does not need a
 * ChorusEngine — a store-level query, no shadow-git/MCP handles opened.
 * JSON: {"ok":true,"sessions":[{"id":N,"title":"...","cwd":"...",
 *        "started_ms":N,"last_ms":N,"events":N,"agents":["..."],
 *        "goal":"...","forked_from":N|null}, ...]} */
char *chorus_list_sessions(const char *db_path);

/* Every agent Chorus knows how to bridge to, with whether it can run right
 * now. Cheap and non-blocking: no login, no network, no credential file is
 * ever read — existence only.
 * JSON: {"ok":true,"agents":[{"id":"...","label":"...",
 *        "models":[{"id":"...","label":"...","is_default":true}, ...],
 *        "auth":"ok"|"needs_login"|"missing_cli","hint":"...",
 *        "detail":"..."}, ...]} */
char *chorus_list_agents(void);

/* Pin the model an agent runs, by the id it reports itself (models[].id from
 * chorus_list_agents). Empty model clears the pin. Applied when the next turn
 * opens its session — without this a model picker only changes a label. */
char *chorus_set_model(ChorusEngine *e, const char *agent, const char *model);

/* Start an agent's bridge in the background so the next turn starts fast.
 * Best-effort, returns {"ok":true}. */
char *chorus_prewarm(ChorusEngine *e, const char *agent);

/* Where the ledger for project `folder` lives (~/Library/Application Support/Chorus/projects/<name>-<hash>/store.db),
 * moving an old <folder>/.chorus/store.db there on first call. {"ok":true,"path":"..."} */
char *chorus_project_store_path(const char *folder);

/* One agent's current runnability, by id ("claude" | "codex"). Same shape
 * as one entry of chorus_list_agents. */
char *chorus_auth_status(const char *agent_id);

/* One-click handoff: goal/done/pending/constraints all come from the
 * session's own task_state() — nothing but `to` and a permission `level`
 * (0 deny · 1 read-only · 2 allow, same mapping as chorus_run_turn's
 * `allow`) is asked of the caller.
 * JSON: {"ok":true,"to":"...","goal":"...","echo_back":"..."} */
/* Prepare a handoff in the background when the user picks another provider's
   model: brief from the ledger by rules (no model call, no ledger write), held
   until the next turn to `to`, which carries it. {ok,to,from,goal,done,
   pending,constraints,markdown}. */
char *chorus_prepare_handoff(ChorusEngine *e, const char *to);
/* Drop the prepared handoff (switched back). */
char *chorus_cancel_handoff(ChorusEngine *e);
char *chorus_handoff_auto(ChorusEngine *e, const char *to, int level);

/* File tree and workspace navigation */
char *chorus_file_tree_json(const char *cwd, const char *focus_file, int max_depth);

/* Myers diff with spacer line pre-alignment */
char *chorus_aligned_diff_json(const char *old_text, const char *new_text, const char *path);

/* Inline review comments and steering loop */
char *chorus_add_review_comment(ChorusEngine *e, const char *path, int line, const char *comment, const char *snippet);
char *chorus_pending_review_comments(ChorusEngine *e);
char *chorus_clear_review_comments(ChorusEngine *e);
char *chorus_review_steering_prompt(ChorusEngine *e);

/* Git worktree orchestration */
char *chorus_create_worktree(const char *cwd, const char *role);
char *chorus_list_worktrees(const char *cwd);
char *chorus_merge_worktree(const char *cwd, const char *branch);
char *chorus_remove_worktree(const char *cwd, const char *branch);

/* Monetary Cost Accounting */
double chorus_session_cost_usd(const char *db_path, int64_t session_id);

/* In-process fast routing and learning memory flywheel */
char *chorus_route_fast_json(const char *prompt, const char *preset);
char *chorus_router_list_learned_json(const char *db_path);
/* Record a user override under preset (NULL = balanced). Never record the
 * router's own pick. */
char *chorus_router_record_learned_json(const char *db_path, const char *prompt, const char *model, const char *agent, const char *reason, const char *preset);
char *chorus_router_clear_learned_json(const char *db_path);

/* Learn (skill drafts, measured routing, project notes). db_path = the
   project's ledger, cwd = its folder. State JSON: {ok, autonomy:"auto"|"ask"|
   "auto_with_tests"|"off", drafts:[{name,description,signature,steps,sessions,
   body}], outcomes:{cells,counted_turns,min_samples,enabled,steering},
   notes?, notes_enabled}. */
char *chorus_learn_state_json(const char *db_path, const char *cwd);
/* Idle pass on its OWN connections — run it on a separate queue, never the
   engine queue. JSON: {ok, outcome_turns, new_drafts:[…], notes, hit_budget}.
   cwd may be NULL: the project the ledger belongs to. */
char *chorus_learn_idle_json(const char *db_path, const char *cwd);
char *chorus_learn_set_autonomy(const char *mode);
char *chorus_ask_policy_json(void);
char *chorus_set_ask_policy(const char *json);
/* action: "accept" (copies into .chorus/skills/) or "reject". */
char *chorus_learn_draft_json(const char *cwd, const char *name, const char *action);

/* A raw error in words: {"ok":true,"text":"…","detail":"…"|null,"retry":bool}. */
char *chorus_explain_error(const char *raw);

/* Cross-session search and export */
char *chorus_search_sessions_json(const char *db_path, const char *query);
char *chorus_export_session_md(const char *db_path, int64_t session_id);

/* Sessions other tools (Claude Code, Codex, Gemini CLI) left on this machine.
   `query` empty/NULL lists the newest. JSON: {"ok":true,"sessions":[{provider,
   account,id,path,cwd,title,updated_ms,size_bytes,snippet?}]} */
char *chorus_external_sessions_json(const char *query, int limit);
/* Import one into the ledger at `db_path` (or bring an earlier import up to
   date). `cwd` may be NULL: the session's own directory, else the home dir.
   JSON: {"ok":true,"session_id":N,"events":N,"reused":bool,"not_appended":N} */
char *chorus_external_import_json(const char *db_path, const char *provider,
                                  const char *id_or_path, const char *cwd);

/* Agent roles and AI role synthesis */
char *chorus_list_roles(const char *cwd);
char *chorus_save_role(const char *cwd, const char *role_json);
char *chorus_delete_role(const char *cwd, const char *name);
char *chorus_synthesize_role(const char *task, bool write_mode, const char *name_hint);

/* Super App & Autonomous Harness APIs */
char *chorus_checkpoint_list_json(const char *db, int64_t session_id);
char *chorus_checkpoint_rewind_json(const char *db, const char *ws, int64_t session_id, int64_t target_seq, const char *mode);
char *chorus_repo_map_generate_json(const char *ws, uint32_t max_tokens);
char *chorus_verify_workspace_json(const char *ws);
char *chorus_lsp_diagnostics_json(const char *ws, const char *files_json);
/* "Trust this project": checks and hooks run only when true. {"ok","trusted"} */
char *chorus_project_trusted_json(const char *ws);
char *chorus_set_project_trusted(const char *ws, bool trusted);
/* "ล็อกเทสต์": sandbox denies agent writes to test files. {"ok","locked"} */
char *chorus_lock_tests_json(const char *ws);
char *chorus_set_lock_tests(const char *ws, bool locked);
char *chorus_structural_diff_json(const char *old_code, const char *new_code);

/* Syntax spans for the read-only code viewer. `path` picks the language by
 * extension. JSON: {"ok":true,"lines":[[[start,len,kind],...],...]} — one
 * entry per '\n'-separated line of `text`, offsets in UTF-8 bytes within the
 * line. kind: 0 keyword · 1 type · 2 string · 3 comment · 4 number ·
 * 5 function · 6 attribute/macro/key · 7 constant. */
char *chorus_highlight(const char *path, const char *text);

/* Next-message hint for the composer (Tab to take it).
 * chorus_last_exchange: {"ok":true,"user":"...","agent":"..."} — ledger read.
 * chorus_suggest_reply: {"ok":true,"text":"..."|null} — one local Ollama
 * call with `model`; blocking, independent of any engine. */
char *chorus_last_exchange(const ChorusEngine *e);
char *chorus_suggest_reply(const char *model, const char *user, const char *agent);

/* Installable tree-sitter grammars (Settings › ภาษา).
 * {"ok":true,"grammars":[{"id","label","extensions":[..],"installed",
 * "source"}]}. An installed grammar replaces the built-in lexer for its
 * language in chorus_highlight. */
char *chorus_grammars_json(void);
/* action: "install" | "remove". Blocking (download + C compile) — call off
 * the main thread. {"ok":true} or {"ok":false,"error":"..."} */
char *chorus_grammar_action(const char *id, const char *action);

/* Composer (pure, no engine). Pasted HTML -> Markdown, capped; past a cap the
 * plain flavour is returned. {"ok","markdown","fallback":null|reason}.
 * Spans: {"ok","spans":[{"start","end","kind"}]} in UTF-16 units; kind is
 * heading1/2/3, strong, emphasis, strike, inline_code, code_block, link,
 * quote, list_item, marker. */
char *chorus_html_to_markdown(const char *html, const char *plain);
char *chorus_markdown_spans(const char *text);
/* media_types: JSON array. {"ok","note":null|"..."} — shown when attachments narrow the router. */
char *chorus_attachment_route_note(const char *media_types);

/* Phones (docs/mobile/api.md). Call chorus_mobile_start once at launch, before
 * any session opens; nothing listens until op "on". cb does what a phone
 * asked, on a background thread, and blocks until done: json is
 * {"op":"send"|"stop"|"answer","folder","db","session",...}; write
 * {"ok":true,"queued":bool,"gone":bool} or {"error":"..."} to buf, return 1.
 * {"op":"knock",...} means: read status again, a phone waits for a yes.
 * It listens on loopback only; the shell answers phones with TLS at
 * "address":"tls_port" (address null: no network) and passes the bytes on.
 * Ops: status | on | off | identity ({"ok","cert","key"}: DER files to answer
 * with) | pair (arg = SHA-256 of cert, hex) | revoke (arg = device id) |
 * allow | deny (arg = knock.id) | projects (arg =
 * [{"name","folder","db"}]) | failed (arg = {"db","session","text"}).
 * Both return {"ok","on","port","tls_port","address","problem","devices":[{"device_id",
 * "device_name","paired_at","last_seen_at"}],"knock":null|{"id","name","code"}}; "pair" adds "qr". */
char *chorus_mobile_start(int32_t (*cb)(void *ctx, const char *json, char *buf, size_t cap), void *ctx);
char *chorus_mobile_json(const char *op, const char *arg);

/* Subagents & Multi-Agent Sessions */
char *chorus_list_subagents(const char *db_path, int64_t parent_sess);
char *chorus_cancel_subagent(const char *db_path, int64_t subagent_id);
char *chorus_resume_subagent(const char *db_path, int64_t subagent_id);
char *chorus_message_subagent(const char *db_path, int64_t subagent_id, const char *message);
char *chorus_cancel_orchestration(const char *db_path, int64_t parent_sess);
char *chorus_get_checklist_json(const char *db_path, int64_t session_id);

/* Metrics strip numbers. Reads the store by path (no engine queue); `account` =
 * relay name ("codex", "claude@work") for the limit, "" skips it — the limit
 * lookup may spawn the agent CLI on a cold cache, call off the main thread.
 * Any field may be null = hide it. tok_per_s is an estimate.
 * JSON: {"ok":true,"metrics":{"tok_per_s","tok_per_s_estimated","cache_hit_pct",
 *        "cost_usd","context_pct","limit_pct","limit_window"}} */
char *chorus_session_metrics(const char *db_path, int64_t session_id, const char *account);
char *chorus_update_checklist_json(const char *db_path, int64_t session_id, const char *items_json);

/* Integrated terminal (PTY). Callbacks run on a reader thread. */
typedef void (*chorus_term_data_cb)(void *ctx, uint64_t id, const uint8_t *data, size_t len);
typedef void (*chorus_term_exit_cb)(void *ctx, uint64_t id, int code);
char *chorus_term_open(const char *cwd, uint16_t cols, uint16_t rows, bool sandbox, void *ctx, chorus_term_data_cb on_data, chorus_term_exit_cb on_exit);
bool chorus_term_write(uint64_t id, const uint8_t *data, size_t len);
void chorus_term_resize(uint64_t id, uint16_t cols, uint16_t rows);
void chorus_term_close(uint64_t id);

/* Commit -> push -> PR. {"ok":true,"git"|"commit"|"branch"|"url":...} */
char *chorus_git_status_json(const char *ws);
char *chorus_git_status_scoped_json(const char *ws, const char *scope_json, const char *goal);
char *chorus_git_commit_json(const char *ws, const char *message, const char *paths_json);
char *chorus_git_push_json(const char *ws);
char *chorus_git_pr_json(const char *ws, const char *title, const char *body, const char *base);

#endif /* CHORUS_H */
