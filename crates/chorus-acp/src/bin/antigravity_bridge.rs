//! `antigravity-acp` — Lightweight Agent Client Protocol (ACP) bridge for Antigravity (`agy`).
//!
//! Spoken over stdin/stdout as newline-delimited JSON-RPC 2.0. Translates ACP session
//! lifecycle and prompt turns into Antigravity CLI invocations with `--output-format stream-json`.
//!
//! An `agy` that speaks ACP itself (`agy acp`, seen in 1.6.5) is passed through instead: it keeps
//! the conversation between prompts, asks for permission and takes MCP servers, which print mode
//! cannot. Only the names Chorus uses for modes and models are translated on the way.

use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Write};
use chorus_acp::agy::{canonical_model_id, context_window, find_agy, speaks_acp, split_model};
use std::process::{Command, Stdio};

fn main() -> anyhow::Result<()> {
    let agy = find_agy(std::env::var_os("PATH"));
    if speaks_acp(&agy) {
        return pass_through(&agy);
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    let mut current_cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    // Empty = agy's own default, until the probe or Chorus names one.
    let mut current_model = String::new();
    let mut session_counter = 0;
    // Fail closed: until Chorus says otherwise, agy keeps its headless
    // default, which auto-denies every tool that needs approval.
    let mut current_mode = String::from(READ_ONLY);

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let res = json!({
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "modes": {
                            "availableModes": [
                                { "id": READ_ONLY, "name": "Read only" },
                                { "id": AGENT, "name": "Agent" }
                            ]
                        },
                        "prompt": {
                            "image": true,
                            "embeddedContext": true
                        }
                    },
                    "agentInfo": {
                        "name": "antigravity",
                        "version": "1.3.2"
                    }
                });
                send_response(&mut out, id, Ok(res))?;
            }
            "session/new" => {
                session_counter += 1;
                let session_id = format!("agy-{session_counter}");
                if let Some(cwd_str) = params.get("cwd").and_then(Value::as_str) {
                    current_cwd = std::path::PathBuf::from(cwd_str);
                }

                let models = probe_models();
                if let Some(cur) = models
                    .iter()
                    .find(|m| m["isCurrent"].as_bool() == Some(true))
                    .and_then(|m| m["id"].as_str())
                {
                    current_model = cur.to_string();
                }
                let mut res = json!({
                    "sessionId": session_id,
                    "modes": { "currentModeId": current_mode }
                });
                if !models.is_empty() {
                    res["models"] = json!({
                        "availableModels": models,
                        "currentModelId": current_model
                    });
                }
                send_response(&mut out, id, Ok(res))?;
            }
            "session/set_model" => {
                if let Some(m) = params.get("modelId").and_then(Value::as_str) {
                    current_model = canonical_model_id(m);
                }
                send_response(&mut out, id, Ok(json!({ "models": { "currentModelId": current_model } })))?;
            }
            "session/set_config_option" => {
                let cfg = params.get("configId").and_then(Value::as_str);
                let val = params.get("value").and_then(Value::as_str);
                match (cfg, val) {
                    (Some("model"), Some(v)) => current_model = canonical_model_id(v),
                    (Some("mode"), Some(v)) => current_mode = normalize_mode(v).to_string(),
                    _ => {}
                }
                // Report the mode back: Chorus treats a reply without it as
                // "not confirmed" (codex.rs `pin_mode`).
                send_response(
                    &mut out,
                    id,
                    Ok(json!({ "configOptions": [{ "id": "mode", "currentValue": current_mode }] })),
                )?;
            }
            "session/set_mode" => {
                if let Some(v) = params.get("modeId").and_then(Value::as_str) {
                    current_mode = normalize_mode(v).to_string();
                }
                send_response(&mut out, id, Ok(json!({})))?;
            }
            "session/load" => {
                send_response(&mut out, id, Ok(json!({})))?;
            }
            "session/prompt" => {
                let session_id = params.get("sessionId").and_then(Value::as_str).unwrap_or("agy-1");
                let prompt_text = extract_prompt(&params);

                let agy_bin = find_agy(std::env::var_os("PATH"));
                let mut cmd = Command::new(&agy_bin);
                // The prompt (context, memory, attachments) goes over stdin,
                // never argv: argv is readable by every local user via `ps`
                // and long prompts hit ARG_MAX.
                cmd.args(agy_args(&current_model, &current_mode))
                    .current_dir(&current_cwd)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());

                match cmd.spawn() {
                    Ok(mut child) => {
                        // Write from a thread so a large prompt cannot deadlock
                        // against agy filling its stdout pipe; dropping the
                        // handle closes stdin, which ends the one-turn input.
                        let feeder = child.stdin.take().map(|mut stdin| {
                            let line = stdin_message(&prompt_text);
                            std::thread::spawn(move || {
                                let _ = stdin.write_all(line.as_bytes());
                            })
                        });
                        let mut turn = Turn::new(&current_model);
                        if let Some(stdout_stream) = child.stdout.take() {
                            let reader = BufReader::new(stdout_stream);
                            for stream_line in reader.lines().map_while(Result::ok) {
                                match serde_json::from_str::<Value>(stream_line.trim()) {
                                    Ok(event_json) => {
                                        for update in turn.on_event(&event_json) {
                                            send_notification(
                                                &mut out,
                                                "session/update",
                                                json!({ "sessionId": session_id, "update": update }),
                                            )?;
                                        }
                                    }
                                    // agy prints a bad `--model` and similar
                                    // refusals as plain text on stdout.
                                    Err(_) => turn.note_plain(&stream_line),
                                }
                            }
                        }
                        let sent_any = turn.sent_any;
                        let _ = child.wait();
                        if let Some(f) = feeder {
                            let _ = f.join();
                        }
                        if !sent_any {
                            let mut err_str = String::new();
                            if let Some(mut err_stream) = child.stderr.take() {
                                use std::io::Read;
                                let _ = err_stream.read_to_string(&mut err_str);
                            }
                            if let Some(failure) = turn.failure(&err_str) {
                                // An error reply, not a chat message: the
                                // relay classifies it (quota → failover).
                                send_response(&mut out, id, Err((-32603, failure)))?;
                                continue;
                            }
                            if !err_str.trim().is_empty() {
                                send_notification(
                                    &mut out,
                                    "session/update",
                                    json!({
                                        "sessionId": session_id,
                                        "update": {
                                            "sessionUpdate": "agent_message_chunk",
                                            "content": {
                                                "type": "text",
                                                "text": format!("Antigravity CLI error: {}", err_str.trim())
                                            }
                                        }
                                    }),
                                )?;
                            }
                        }
                        send_response(&mut out, id, Ok(json!({ "stopReason": "end_turn" })))?;
                    }
                    Err(e) => {
                        let err_msg = format!("Failed to spawn agy ({:?}): {e}", agy_bin);
                        send_response(&mut out, id, Err((-32603, err_msg)))?;
                    }
                }
            }
            _ => {
                if id.is_some() {
                    send_response(&mut out, id, Err((-32601, format!("Method not found: {method}"))))?;
                }
            }
        }
    }

    Ok(())
}

/// Run `agy acp` and carry its lines both ways.
fn pass_through(agy: &std::path::Path) -> anyhow::Result<()> {
    let mut child = Command::new(agy).arg("acp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut to_agy = child.stdin.take().expect("piped");
    let cwd = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let opened = cwd.clone();
    // Ends with Chorus' end of the pipe, which closes agy's and lets it leave.
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if line.contains("\"session/new\"") || line.contains("\"session/load\"") {
                let v: Value = serde_json::from_str(&line).unwrap_or_default();
                if let (Some(dir), Ok(mut held)) = (v["params"]["cwd"].as_str(), opened.lock()) {
                    *held = dir.to_string();
                }
            }
            if writeln!(to_agy, "{}", to_native(&line)).and_then(|()| to_agy.flush()).is_err() {
                break;
            }
        }
    });
    let mut out = io::stdout().lock();
    for line in BufReader::new(child.stdout.take().expect("piped")).lines().map_while(Result::ok) {
        let cwd = cwd.lock().map(|c| c.clone()).unwrap_or_default();
        if let Some(line) = from_native(&line, &cwd) {
            writeln!(out, "{line}")?;
            out.flush()?;
        }
    }
    child.wait()?;
    Ok(())
}

/// agy's own mode for one of Chorus'. Working mode edits freely and asks
/// before a command; anything unknown asks before every change. Not `auto`:
/// it runs commands in a sandbox of its own, and macOS refuses one inside
/// Chorus' ("sandbox_apply: Operation not permitted", 30 Dec 2026).
fn native_mode(mode: &str) -> &'static str {
    if normalize_mode(mode) == AGENT { NATIVE_AGENT } else { "default" }
}

const NATIVE_AGENT: &str = "accept-edits";

/// A frame from Chorus, in agy's names for modes and models.
fn to_native(line: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(line) else { return line.to_string() };
    let field = match v["method"].as_str() {
        Some("session/set_model") => "modelId",
        Some("session/set_mode") => "modeId",
        // The option takes a bare model id, which both sides spell alike.
        Some("session/set_config_option") if v["params"]["configId"] == "mode" => "value",
        _ => return line.to_string(),
    };
    let Some(said) = v["params"][field].as_str() else { return line.to_string() };
    let native = if field == "modelId" {
        match split_model(said) {
            (base, Some(effort)) => format!("{base}-{effort}"),
            (base, None) => base.to_string(),
        }
    } else {
        native_mode(said).to_string()
    };
    v["params"][field] = json!(native);
    v.to_string()
}

/// A frame from agy, with modes and model ids as Chorus knows them. The mode
/// has to read back as asked, or Chorus takes the turn for unconfirmed.
/// `None` for a frame that is agy's own business.
fn from_native(line: &str, cwd: &str) -> Option<String> {
    if !["\"availableModels\"", "\"configOptions\"", "\"toolCallId\""].iter().any(|k| line.contains(k)) {
        return Some(line.to_string());
    }
    let Ok(mut v) = serde_json::from_str::<Value>(line) else { return Some(line.to_string()) };
    let call = if v["method"] == "session/request_permission" { "toolCall" } else { "update" };
    if v["params"][call]["toolCallId"].is_string() {
        name_call(&mut v["params"][call], cwd)?;
        return Some(v.to_string());
    }
    let models = &mut v["result"]["models"];
    let rename = |id: &mut Value| {
        if let Some(s) = id.as_str().map(canonical_model_id) {
            *id = json!(s);
        }
    };
    if models.is_object() {
        rename(&mut models["currentModelId"]);
        for m in models["availableModels"].as_array_mut().into_iter().flatten() {
            rename(&mut m["modelId"]);
        }
    }
    for o in v["result"]["configOptions"].as_array_mut().into_iter().flatten() {
        if o["id"] == "mode" {
            o["currentValue"] = json!(if o["currentValue"] == NATIVE_AGENT { AGENT } else { READ_ONLY });
        }
    }
    Some(v.to_string())
}

/// Title a tool call as Chorus reads titles: whose tool an MCP call is (agy
/// says "MCP Tool x" and calls it a command), and which file, from the
/// project. `None` for agy looking up how to call an MCP tool.
fn name_call(call: &mut Value, cwd: &str) -> Option<()> {
    let raw = &call["rawInput"];
    if call["name"] == "call_mcp_tool" {
        let (server, tool) = (raw["ServerName"].as_str(), raw["ToolName"].as_str());
        let title = server.zip(tool).map(|(s, t)| format!("mcp__{s}__{t}"));
        let args = raw["Arguments"].clone();
        call["kind"] = json!("other");
        if let Some(title) = title {
            call["title"] = json!(title);
            call["rawInput"] = args;
        }
        return Some(());
    }
    let Some(path) = call["locations"][0]["path"].as_str().map(str::to_string) else { return Some(()) };
    if call["kind"] == "read" && path.contains("/.gemini/antigravity-cli/mcp/") {
        return None;
    }
    if call["title"].as_str().is_some_and(|t| t.starts_with("File ")) {
        let real = std::path::Path::new(cwd).canonicalize().unwrap_or_default();
        let p = std::path::Path::new(&path);
        let shown = [std::path::Path::new(cwd), &real]
            .iter()
            .filter(|d| !d.as_os_str().is_empty())
            .find_map(|d| p.strip_prefix(d).ok())
            .unwrap_or(p);
        let verb = if call["kind"] == "edit" { "Edit" } else { "Read" };
        call["title"] = json!(format!("{verb} {}", shown.display()));
    }
    Some(())
}

const READ_ONLY: &str = "read-only";
const AGENT: &str = "agent";

/// Chorus asks for Codex's mode names (`read-only`, `agent`, and
/// `agent-full-access` when its own Seatbelt is the wall). Anything that is
/// not a known writing mode stays read-only.
fn normalize_mode(mode: &str) -> &'static str {
    match mode {
        "agent" | "agent-full-access" => AGENT,
        _ => READ_ONLY,
    }
}

/// `agy` arguments for one print-mode turn. Deliberately has no prompt in it.
/// Model and effort go separately (`--model gemini-4-argon --effort high`):
/// measured 18 Oct 2026, agy reports the bare id back in `init.model` and
/// the thinking-token count follows `--effort`.
///
/// Headless agy cannot ask for permission, so without a flag it auto-denies
/// every write ("a tool required the \"write_file\" permission that headless
/// mode cannot prompt for, so it was auto-denied" — smoke run, 20 Oct 2026).
/// In agent mode the flag that message suggests is passed; the wall is then
/// Chorus' Seatbelt profile, as it is for Codex. Read-only passes nothing and
/// keeps agy's own denial on top of the read-only profile.
fn agy_args(current_model: &str, mode: &str) -> Vec<String> {
    let mut args: Vec<String> = vec!["--input-format".into(), "stream-json".into()];
    if normalize_mode(mode) == AGENT {
        args.push("--dangerously-skip-permissions".into());
    }
    let (base, effort) = split_model(current_model);
    if !base.is_empty() {
        args.extend(["--model".into(), base.into()]);
    }
    if let Some(e) = effort {
        args.extend(["--effort".into(), e.into()]);
    }
    args.extend(["--output-format".into(), "stream-json".into()]);
    args
}

/// The one NDJSON line `agy --input-format stream-json` reads for a turn
/// (shape measured against agy on 17 Oct 2026).
fn stdin_message(prompt: &str) -> String {
    let mut line = json!({ "event": "user", "message": { "content": prompt } }).to_string();
    line.push('\n');
    line
}

fn normalize_model_id_and_label(raw_id: &str, raw_label: &str) -> (String, String) {
    let id = canonical_model_id(raw_id);
    let label = if !raw_label.is_empty() {
        raw_label.to_string()
    } else {
        match split_model(raw_id) {
            (base, Some(e)) => format!("{base} ({e})"),
            (base, None) => base.to_string(),
        }
    };
    (id, label)
}

fn probe_models() -> Vec<Value> {
    let agy_bin = find_agy(std::env::var_os("PATH"));
    if let Ok(output) = Command::new(&agy_bin).arg("models").output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut list = Vec::new();
            for line in text.lines() {
                let trimmed = line.trim();
                // Rows are `id<TAB>label`; anything else is a spinner or
                // "Fetching available models...".
                if trimmed.is_empty() || !line.contains('\t') {
                    continue;
                }
                let mut parts = trimmed.split_whitespace();
                if let Some(raw_id) = parts.next() {
                    let raw_label = parts.collect::<Vec<_>>().join(" ");
                    let (id, name) = normalize_model_id_and_label(raw_id, &raw_label);
                    if list.iter().any(|m: &Value| m["id"] == id.as_str()) {
                        continue;
                    }
                    list.push(json!({ "id": id, "name": name, "isCurrent": false }));
                }
            }
            if !list.is_empty() {
                // agy names no default: the first Gemini, else the first row.
                let pick = list
                    .iter()
                    .position(|m| m["id"].as_str().is_some_and(|i| i.starts_with("gemini")))
                    .unwrap_or(0);
                list[pick]["isCurrent"] = json!(true);
                return list;
            }
        }
    }

    // No list, no guess: agy retires model names (the 3.x Flash ids were gone
    // by 29 Dec 2026), and without `--model` it picks its own default.
    Vec::new()
}

fn extract_prompt(params: &Value) -> String {
    if let Some(s) = params.get("prompt").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(arr) = params.get("prompt").and_then(Value::as_array) {
        let mut text = String::new();
        for block in arr {
            if let Some(t) = block.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(t);
            }
        }
        if !text.is_empty() {
            return text;
        }
    }
    String::from("Hello")
}

/// One `agy` print-mode turn, folded into ACP `session/update`s.
struct Turn {
    /// Context window of the model this turn runs on, when known.
    window: Option<u64>,
    sent_any: bool,
    /// `result.status` other than SUCCESS, with whatever agy said about it.
    failed: Option<String>,
    plain: Vec<String>,
}

impl Turn {
    fn new(model: &str) -> Self {
        Self {
            window: context_window(model),
            sent_any: false,
            failed: None,
            plain: Vec::new(),
        }
    }

    fn note_plain(&mut self, line: &str) {
        let t = line.trim();
        if !t.is_empty() && self.plain.len() < 40 {
            self.plain.push(t.to_string());
        }
    }

    /// The error to answer the prompt with, if the turn failed and nothing
    /// reached the user.
    fn failure(&self, stderr: &str) -> Option<String> {
        if self.sent_any {
            return None;
        }
        let status = self.failed.as_ref()?;
        let mut detail: Vec<&str> = self.plain.iter().map(String::as_str).collect();
        if !stderr.trim().is_empty() {
            detail.push(stderr.trim());
        }
        Some(if detail.is_empty() {
            format!("Antigravity CLI error: turn ended with status {status}")
        } else {
            format!("Antigravity CLI error: {}", detail.join("\n"))
        })
    }

    fn on_event(&mut self, ev: &Value) -> Vec<Value> {
        let mut out = Vec::new();
        match ev.get("event").and_then(Value::as_str).unwrap_or("") {
            "step_update" => {
                let Some(step) = ev.get("step_update") else { return out };
                if let Some(delta) = step.get("text_delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        self.sent_any = true;
                        out.push(chunk("agent_message_chunk", delta));
                    }
                }
                if let Some(thought) = step.get("thought").and_then(Value::as_str) {
                    if !thought.is_empty() {
                        out.push(chunk("agent_thought_chunk", thought));
                    }
                }
                if let Some(u) = tool_update(step) {
                    out.push(u);
                }
                // A finished step carries the usage so far, so the meter
                // moves mid-turn instead of only at the end.
                if let Some(u) = step.get("usage").and_then(|u| self.usage(u)) {
                    out.push(u);
                }
            }
            "result" => {
                let Some(res) = ev.get("result") else { return out };
                if !self.sent_any {
                    if let Some(resp) = res.get("response").and_then(Value::as_str) {
                        if !resp.is_empty() {
                            self.sent_any = true;
                            out.push(chunk("agent_message_chunk", resp));
                        }
                    }
                }
                if let Some(status) = res.get("status").and_then(Value::as_str) {
                    if status != "SUCCESS" {
                        self.failed = Some(status.to_string());
                    }
                }
                if let Some(u) = res.get("usage").and_then(|u| self.usage(u)) {
                    out.push(u);
                }
            }
            _ => {}
        }
        out
    }

    /// ACP `usage_update` from agy's token counts. ACP reports context
    /// pressure (`used` of `size`), not an in/out split: what the next turn
    /// starts from is this turn's input plus what the model wrote. agy has
    /// no window field, so `size` is sent only when known.
    fn usage(&self, u: &Value) -> Option<Value> {
        let input = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        let output = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
        if input == 0 && output == 0 {
            return None;
        }
        let mut v = json!({ "sessionUpdate": "usage_update", "used": input + output });
        if let Some(w) = self.window {
            v["size"] = json!(w);
        }
        Some(v)
    }
}

/// The ACP frame for one state of a tool step, titled with what it does:
/// Chorus shows the title, and judges by it what was read from outside.
fn tool_update(step: &Value) -> Option<Value> {
    if step.get("step_type").and_then(Value::as_str) != Some("tool") {
        return None;
    }
    let info = step.get("tool_info");
    let name = step.get("tool_name").and_then(Value::as_str).unwrap_or("tool");
    let of = |keys: &[&str]| {
        let p = info?.get("parameters")?;
        keys.iter().find_map(|k| p.get(*k)?.as_str().filter(|s| !s.is_empty()))
    };
    let path = || of(&["Path", "AbsolutePath", "TargetFile", "DirectoryPath", "SearchPath"]);
    let (kind, title) = if let Some(cmd) = of(&["CommandLine"]) {
        ("execute", cmd.to_string())
    } else if let Some(url) = of(&["Url", "url"]) {
        ("fetch", format!("{name} {url}"))
    } else if ["write", "edit", "replace", "create"].iter().any(|w| name.contains(w)) {
        ("edit", path().map_or(name.to_string(), |p| format!("Edit {p}")))
    } else if let Some(q) = of(&["Query", "Pattern", "query"]) {
        let web = name.contains("web");
        (if web { "fetch" } else { "search" }, format!("{name} {q}"))
    } else if let Some(p) = path() {
        ("read", format!("Read {p}"))
    } else {
        ("other", name.to_string())
    };
    let id = format!("step-{}", step.get("step_index").and_then(Value::as_u64)?);
    let output = info.and_then(|i| i.get("output")).and_then(Value::as_str).unwrap_or("");
    Some(match step.get("state").and_then(Value::as_str)? {
        "ACTIVE" => json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": title,
                            "kind": kind, "status": "in_progress" }),
        state => json!({ "sessionUpdate": "tool_call_update", "toolCallId": id, "title": title,
                         "status": if state == "DONE" { "completed" } else { "failed" },
                         "content": [{ "type": "content",
                                       "content": { "type": "text", "text": output } }] }),
    })
}

fn chunk(kind: &str, text: &str) -> Value {
    json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } })
}


fn send_response(
    out: &mut io::StdoutLock,
    id: Option<Value>,
    result: Result<Value, (i32, String)>,
) -> anyhow::Result<()> {
    let Some(id) = id else { return Ok(()); };
    let msg = match result {
        Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    };
    writeln!(out, "{msg}")?;
    out.flush()?;
    Ok(())
}

fn send_notification(out: &mut io::StdoutLock, method: &str, params: Value) -> anyhow::Result<()> {
    let msg = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params
    });
    writeln!(out, "{msg}")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P3-2: the prompt was passed as `-p <prompt>`, visible to every local
    /// user through `ps`.
    #[test]
    fn prompt_never_appears_in_argv() {
        let secret = "ข้อมูลลับ sk-test-123 context";
        for model in ["gemini-3.8-flash[high]", "gemini-pro-high", "x"] {
            let args = agy_args(model, AGENT);
            assert!(!args.iter().any(|a| a.contains("sk-test-123")), "{args:?}");
            assert!(!args.iter().any(|a| a == "-p" || a == "--print"), "{args:?}");
            assert!(args.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        }
        let line = stdin_message(secret);
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["event"], "user");
        assert_eq!(v["message"]["content"], secret);
    }

    #[test]
    fn only_agent_mode_skips_agys_own_permission_prompts() {
        let skip = |mode: &str| {
            agy_args("gemini-3.8-flash[high]", mode)
                .iter()
                .any(|a| a == "--dangerously-skip-permissions")
        };
        assert!(skip("agent"));
        assert!(skip("agent-full-access"));
        assert!(!skip("read-only"));
        assert!(!skip("default"), "unknown modes stay read-only");
        assert!(!skip(""));
    }

    #[test]
    fn no_known_model_leaves_the_choice_to_agy() {
        assert!(!agy_args("", AGENT).iter().any(|a| a == "--model" || a == "--effort"));
    }

    #[test]
    fn model_and_effort_are_split_as_before() {
        let a = agy_args("gemini-3.8-flash[high]", READ_ONLY);
        assert!(a.windows(4).any(|w| w == ["--model", "gemini-3.8-flash", "--effort", "high"]));
    }

    /// The installed bridge cached `agy models`' own ids (`-high` suffix),
    /// which the picker could not split, and passed them through whole.
    #[test]
    fn agy_list_ids_become_model_and_effort() {
        let a = agy_args("gemini-4-argon-medium", READ_ONLY);
        assert!(a.windows(4).any(|w| w == ["--model", "gemini-4-argon", "--effort", "medium"]), "{a:?}");
        let a = agy_args("claude-opus-5-5[xhigh]", READ_ONLY);
        assert!(a.windows(4).any(|w| w == ["--model", "claude-opus-5-5", "--effort", "xhigh"]), "{a:?}");
        let a = agy_args("gemini-4-argon", READ_ONLY);
        assert!(a.windows(2).any(|w| w == ["--model", "gemini-4-argon"]));
        assert!(!a.iter().any(|x| x == "--effort"));
        assert_eq!(canonical_model_id("gpt-oss-120b-medium"), "gpt-oss-120b[medium]");
        assert_eq!(canonical_model_id("gemini-4-argon[high]"), "gemini-4-argon[high]");
        assert_eq!(canonical_model_id("claude-opus-5-5"), "claude-opus-5-5");
        let (id, label) = normalize_model_id_and_label("gemini-3.8-flash-low", "Gemini 3.8 Flash (Low)");
        assert_eq!((id.as_str(), label.as_str()), ("gemini-3.8-flash[low]", "Gemini 3.8 Flash (Low)"));
    }

    /// Real agy 1.4.2 stream (18 Oct 2026, trimmed): usage arrives on the
    /// finished step and again on `result`, as `input_tokens`/`output_tokens`.
    /// The bridge used to forward those names, which Chorus does not read,
    /// so the context meter stayed at 0%.
    #[test]
    fn agy_usage_becomes_used_and_size() {
        std::env::remove_var("CHORUS_AGY_CONTEXT_WINDOW");
        let mut t = Turn::new("gemini-3.8-flash[low]");
        let lines = [
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"ok"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"\n","usage":{"input_tokens":15206,"output_tokens":1,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":15207}}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"ok\n","usage":{"input_tokens":15206,"output_tokens":1,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":15207}}}"#,
        ];
        let updates: Vec<Value> = lines
            .iter()
            .flat_map(|l| t.on_event(&serde_json::from_str(l).unwrap()))
            .collect();
        let usage: Vec<&Value> = updates.iter().filter(|u| u["sessionUpdate"] == "usage_update").collect();
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[1]["used"], 15207);
        assert_eq!(usage[1]["size"], 1_048_576);
        assert!(usage[1].get("inputTokens").is_none());
        assert!(t.failure("").is_none());

        // No known window: `used` alone, never a made-up size.
        let mut t = Turn::new("claude-sonnet-5-5[low]");
        let u = t.on_event(&serde_json::from_str(lines[2]).unwrap());
        let u = u.iter().find(|u| u["sessionUpdate"] == "usage_update").unwrap();
        assert_eq!(u["used"], 15207);
        assert!(u.get("size").is_none());
    }

    #[test]
    fn a_native_agy_hears_its_own_names_and_chorus_hears_its() {
        let said = |method: &str, params: Value| {
            let v: Value = serde_json::from_str(&to_native(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string(),
            ))
            .unwrap();
            v["params"].clone()
        };
        assert_eq!(said("session/set_model", json!({"modelId":"gemini-4-neon[xhigh]"}))["modelId"], "gemini-4-neon-xhigh");
        assert_eq!(said("session/set_mode", json!({"modeId":"agent"}))["modeId"], "accept-edits");
        assert_eq!(said("session/set_mode", json!({"modeId":"read-only"}))["modeId"], "default");
        assert_eq!(said("session/set_config_option", json!({"configId":"mode","value":"what"}))["value"], "default");
        assert_eq!(said("session/set_config_option", json!({"configId":"model","value":"gemini-4-neon"}))["value"], "gemini-4-neon");
        let prompt = r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"modeId":"agent"}}"#;
        assert_eq!(to_native(prompt), prompt);

        let new = from_native(r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","models":{"availableModels":[{"modelId":"gemini-4-neon-high","name":"Gemini Neon (High)"}],"currentModelId":"gemini-4-neon-high"}}}"#, "").unwrap();
        let v: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(v["result"]["models"]["currentModelId"], "gemini-4-neon[high]");
        assert_eq!(v["result"]["models"]["availableModels"][0]["modelId"], "gemini-4-neon[high]");

        let set = from_native(r#"{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"mode","currentValue":"accept-edits"}]}}"#, "").unwrap();
        let v: Value = serde_json::from_str(&set).unwrap();
        assert_eq!(v["result"]["configOptions"][0]["currentValue"], "agent");
    }

    /// Frames agy 1.6.5 sent on 30 Dec 2026, trimmed.
    #[test]
    fn native_calls_are_named_by_owner_and_file() {
        let title = |frame: Value| {
            from_native(&frame.to_string(), "/w").map(|l| {
                let v: Value = serde_json::from_str(&l).unwrap();
                let c = if v["params"]["toolCall"].is_object() { &v["params"]["toolCall"] } else { &v["params"]["update"] };
                format!("{} {}", c["kind"].as_str().unwrap(), c["title"].as_str().unwrap())
            })
        };
        let mcp = json!({"sessionUpdate":"tool_call","toolCallId":"1","name":"call_mcp_tool","kind":"execute","title":"MCP Tool create_issue",
                         "rawInput":{"ServerName":"github","ToolName":"create_issue","Arguments":{"title":"x"}}});
        let named = Some("other mcp__github__create_issue".to_string());
        assert_eq!(title(json!({"method":"session/update","params":{"update":mcp}})), named);
        assert_eq!(title(json!({"id":1,"method":"session/request_permission","params":{"toolCall":mcp}})), named);
        let file = |kind: &str, path: &str| title(json!({"method":"session/update","params":{"update":{"sessionUpdate":"tool_call",
            "toolCallId":"2","kind":kind,"title":format!("File ..{path}"),"locations":[{"path":path}]}}}));
        assert_eq!(file("read", "/w/src/a.rs").as_deref(), Some("read Read src/a.rs"));
        assert_eq!(file("edit", "/w/src/a.rs").as_deref(), Some("edit Edit src/a.rs"));
        assert_eq!(file("read", "/etc/hosts").as_deref(), Some("read Read /etc/hosts"));
        assert_eq!(file("read", "/Users/x/.gemini/antigravity-cli/mcp/chorus/app.json"), None);
        let ls = json!({"method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"3","kind":"execute","title":"ls"}}});
        assert_eq!(title(ls).as_deref(), Some("execute ls"));
    }

    /// Real agy 1.6.5 stream (30 Dec 2026, trimmed). The steps were dropped,
    /// so a turn that only worked looked silent and left nothing behind.
    #[test]
    fn tool_steps_are_told_as_they_run() {
        let mut t = Turn::new("gemini-4-neon[low]");
        let updates: Vec<Value> = [
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/w/a.txt"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls"},"output":"Command exited with code 0.\n\nCommand output:\na.txt\r\n"}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"tool","tool_name":"write_file","tool_info":{"name":"write_file","parameters":{"Path":"/w/b.txt"}}}}"#,
        ]
        .iter()
        .flat_map(|l| t.on_event(&serde_json::from_str(l).unwrap()))
        .collect();
        let told: Vec<(&str, &str, &str)> = updates
            .iter()
            .map(|u| (u["toolCallId"].as_str().unwrap(), u["title"].as_str().unwrap(), u["status"].as_str().unwrap()))
            .collect();
        assert_eq!(told, [
            ("step-2", "Read /w/a.txt", "in_progress"),
            ("step-3", "ls", "in_progress"),
            ("step-3", "ls", "completed"),
            ("step-4", "Edit /w/b.txt", "completed"),
        ]);
        assert!(updates[2]["content"][0]["content"]["text"].as_str().unwrap().contains("a.txt"));
    }

    #[test]
    fn a_refused_model_is_an_error_not_silence() {
        let mut t = Turn::new("nope[high]");
        t.note_plain(r#"error: invalid model selection (--model "nope" --effort "high"): model nope is not recognized"#);
        t.on_event(&serde_json::from_str(r#"{"event":"result","result":{"status":"ERROR","usage":{"input_tokens":0,"output_tokens":0}}}"#).unwrap());
        let e = t.failure("").unwrap();
        assert!(e.contains("invalid model selection"), "{e}");
    }
}
