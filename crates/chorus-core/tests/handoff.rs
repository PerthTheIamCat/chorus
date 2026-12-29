//! Pure tests for the handoff brief. No database — events are built by hand.

use chorus_core::handoff::{
    files_touched, tests_with_code_note, Brief, BriefInput, HandoffMeta, HandoffReason,
};
use chorus_core::types::{Event, EventKind};

fn ev(seq: i64, kind: EventKind, body: &str) -> (Event, String) {
    (
        Event {
            seq,
            t: seq * 10,
            sess: 1,
            parent: None,
            kind,
            actor: 0,
            body: Some(body.to_string()),
            blob: None,
            tok_in: None,
            tok_out: None,
            cost_usd: None,
            model_id: None,
        },
        body.to_string(),
    )
}

fn meta() -> HandoffMeta {
    HandoffMeta {
        from: "claude-opus".into(),
        to: "codex".into(),
        reason: HandoffReason::RateLimit,
        at: 1234,
    }
}

#[test]
fn files_are_extracted_from_paths_not_prose() {
    let events = vec![
        ev(
            1,
            EventKind::ToolCall,
            "read src/order/repo.ts and check it",
        ),
        ev(
            2,
            EventKind::Diff,
            "edited migrations/0042_idx.sql:12 to add the index",
        ),
        ev(
            3,
            EventKind::Msg,
            "the order list page is slow, look at findAll please",
        ),
        ev(
            4,
            EventKind::Msg,
            "see https://example.com/docs/perf for background",
        ),
    ];
    let files = files_touched(&events);
    assert!(files.contains(&"src/order/repo.ts".to_string()));
    assert!(files.contains(&"migrations/0042_idx.sql:12".to_string()));
    // Prose words and URLs must not be mistaken for paths.
    assert!(!files.iter().any(|f| f.contains("example.com")));
    assert!(!files.iter().any(|f| f == "findAll"));
}

#[test]
fn files_are_deduplicated_in_first_seen_order() {
    let events = vec![
        ev(1, EventKind::ToolCall, "read a/b.rs"),
        ev(2, EventKind::ToolCall, "read c/d.rs"),
        ev(3, EventKind::ToolCall, "read a/b.rs again"),
    ];
    assert_eq!(files_touched(&events), vec!["a/b.rs", "c/d.rs"]);
}

#[test]
fn decisions_fold_into_done_without_duplicates() {
    let events = vec![
        ev(1, EventKind::Decision, "use SQLite not JSONL"),
        ev(2, EventKind::Msg, "ok moving on"),
        ev(3, EventKind::Decision, "use SQLite not JSONL"),
    ];
    let brief = Brief::build(BriefInput {
        goal: "ship the ledger".into(),
        done: vec!["scaffolded the crate".into()],
        pending: vec!["write append()".into()],
        constraints: vec![],
        events: &events,
        diff: String::new(),
        handoff: meta(),
    });
    assert_eq!(
        brief.done,
        vec!["scaffolded the crate", "use SQLite not JSONL"]
    );
}

#[test]
fn markdown_is_model_facing_and_ends_with_verify() {
    let events = vec![ev(1, EventKind::ToolCall, "read src/main.rs")];
    let brief = Brief::build(BriefInput {
        goal: "  make bench emit json  ".into(),
        done: vec![],
        pending: vec!["add --json flag".into()],
        constraints: vec!["no new deps".into()],
        events: &events,
        diff: "--- a/x\n+++ b/x\n@@\n-1\n+2\n".into(),
        handoff: meta(),
    });
    let md = brief.render_markdown();

    assert!(md.starts_with("# Handoff brief"));
    assert!(
        md.contains("## goal\nmake bench emit json"),
        "goal is trimmed"
    );
    assert!(md.contains("- add --json flag"));
    assert!(md.contains("- no new deps"));
    assert!(md.contains("- src/main.rs"));
    assert!(md.contains("```diff"));
    // Verify step names both agents and the reason.
    assert!(md.contains("You are codex, taking over from claude-opus (rate limit)"));
    assert!(md.contains("finish the request now"), "an automatic switch must not stop to ask");
    // No storage metadata leaks into the model-facing text.
    assert!(!md.contains("\"at\""));
    assert!(!md.to_lowercase().contains("seq"));
}

#[test]
fn empty_fields_render_as_explicit_placeholders() {
    let brief = Brief::build(BriefInput {
        goal: "x".into(),
        done: vec![],
        pending: vec![],
        constraints: vec![],
        events: &[],
        diff: String::new(),
        handoff: meta(),
    });
    let md = brief.render_markdown();
    assert!(md.contains("(nothing recorded — the goal above is the request)"));

    // A person pressed hand-off: they read the echo-back first.
    let mut by_hand = brief.clone();
    by_hand.handoff.reason = HandoffReason::Manual;
    let md = by_hand.render_markdown();
    assert!(md.contains("(nothing recorded — ask before proceeding)"));
    assert!(md.contains("reply with three lines"));
    assert!(md.contains("(clean tree)"));
}

#[test]
fn json_round_trips() {
    let brief = Brief::build(BriefInput {
        goal: "g".into(),
        done: vec!["d".into()],
        pending: vec!["p".into()],
        constraints: vec!["c".into()],
        events: &[],
        diff: "d".into(),
        handoff: meta(),
    });
    let json = brief.to_json();
    let back: Brief = serde_json::from_str(&json).unwrap();
    assert_eq!(brief, back);
    assert_eq!(back.handoff.reason, HandoffReason::RateLimit);
}

#[test]
fn failure_classification_routes_only_transient_agent_faults() {
    use chorus_core::handoff::HandoffReason as R;
    assert_eq!(R::from_failure("Error: 429 rate limit exceeded"), Some(R::RateLimit));
    assert_eq!(R::from_failure("insufficient_quota for this org"), Some(R::QuotaExhausted));
    assert_eq!(R::from_failure("context length exceeded the model window"), Some(R::ContextExhausted));
    assert_eq!(R::from_failure("upstream overloaded, 503"), Some(R::Failover));
    // A real bug is not something the next agent should inherit.
    // A dead, unreachable or silent agent is routed around too.
    for m in [
        "agent closed its output before answering request 3",
        "spawn [\"npx\"]: No such file or directory (os error 2)",
        "agent stalled: no output for 240s while waiting for request 4",
        "error sending request for url: connection reset by peer",
        "fetch failed: ETIMEDOUT",
        // Verbatim (claude-opus bridge, 25 Oct 2026):
        "claude-opus agent turn: session/prompt: agent returned error: {\"code\":-32010,\"message\":\"Invalid params: prompt[0].type must be one of text, image, resource\"}",
        // Verbatim (claude-opus bridge crash, 20 Oct 2026):
        "claude-opus agent turn: session/prompt: agent returned error: {\"code\":-32010,\"message\":\"TypeError: cannot read property of undefined\"}",
        // Verbatim, before and after it said "broken pipe" (crashed bridge, 19 Oct 2026):
        "start claude-opus: agent ปิด stdin ไปแล้ว (process น่าจะตายก่อนหน้านี้)",
        "start claude-opus: agent ปิด stdin ไปแล้ว — broken pipe (process น่าจะตายก่อนหน้านี้)",
    ] {
        assert_eq!(R::from_failure(m), Some(R::Failover), "{m}");
    }
    assert_eq!(R::from_failure("panic: index out of bounds"), None);
    assert_eq!(R::from_failure("no such file or directory"), None);
}

#[test]
fn the_real_limit_messages_from_both_bridges_are_classified() {
    use chorus_core::handoff::HandoffReason;

    // Verbatim from real runs recorded in evals/handoff/cases — these are the
    // only two that matter today, and the old classifier matched neither.
    for msg in [
        "stream error: usageLimitExceeded",
        "Error: you are out of extra usage",
        "agent turn: usageLimitExceeded (plan limit reached)",
    ] {
        assert_eq!(
            HandoffReason::from_failure(msg),
            Some(HandoffReason::QuotaExhausted),
            "did not classify: {msg:?}"
        );
    }

    for msg in [
        "Error: 429 rate limit exceeded",
        "HTTP 429 Too Many Requests",
        "rate_limit_error: please retry after 30s",
    ] {
        assert_eq!(
            HandoffReason::from_failure(msg),
            Some(HandoffReason::RateLimit),
            "did not classify: {msg:?}"
        );
    }

    // Still not routed around: a real fault belongs in front of the user.
    for msg in [
        "syntax error in repo.ts",
        "permission denied",
    ] {
        assert_eq!(HandoffReason::from_failure(msg), None, "wrongly routed: {msg:?}");
    }
}

/// The first limit message this project ever saw in the wild, verbatim.
///
/// Caught on 12 Sep 2026 from `claude-agent-acp` during a skills test. Every
/// key the classifier had at the time came from eval logs, and not one of them
/// matched it — "usage limit" no, "rate limit" no, "429" no. Keep the exact
/// string: a paraphrase would pass while the real message still failed.
#[test]
fn the_real_claude_limit_message_is_classified_as_exhausted() {
    let observed =
        "agent returned error: {\"code\":-32603,\"message\":\"Internal error: You've hit your \
         limit · resets 9:50pm (Asia/Bangkok)\"}";
    assert_eq!(
        HandoffReason::from_failure(observed),
        Some(HandoffReason::QuotaExhausted),
        "the one message the product exists for must not fall through to a generic failover"
    );
}

/// Caught on 5 Oct 2026: a revoked Claude login. Both strings verbatim. The
/// turn must move to the next agent, not stop the chain.
#[test]
fn the_real_claude_auth_failures_fail_over() {
    let revoked = "agent returned error: {\"code\":-32603,\"message\":\"Internal error: Failed to \
                   authenticate. API Error: 401 {\\\"type\\\":\\\"error\\\",\\\"error\\\":{\\\"type\\\":\\\"\
                   authentication_error\\\",\\\"message\\\":\\\"OAuth access token has been revoked.\\\"},\\\"\
                   request_id\\\":null}\"}";
    let required = "agent returned error: {\"code\":-32000,\"message\":\"Authentication required\"}";
    assert_eq!(HandoffReason::from_failure(revoked), Some(HandoffReason::Failover));
    assert_eq!(HandoffReason::from_failure(required), Some(HandoffReason::Failover));
}

#[test]
fn a_stored_brief_is_one_line_in_context() {
    use chorus_core::handoff::{context_line, Brief, HandoffMeta, HandoffReason};
    let brief = Brief {
        goal: "g".into(),
        done: vec![],
        pending: vec!["p".into()],
        constraints: vec!["c".into()],
        files: vec!["a.rs".into()],
        diff: "-old\n+new\n".repeat(500),
        handoff: HandoffMeta { from: "claude".into(), to: "codex".into(), reason: HandoffReason::QuotaExhausted, at: 7 },
        evidence: vec![],
        unverified: vec![],
    };
    assert_eq!(context_line(&brief.to_json()).as_deref(), Some("handoff: claude → codex (quota exhausted)"));

    // The marker an import leaves (external_sessions::import).
    let marker = r#"{"goal":"x","handoff":{"from":"codex@work","to":"chorus","reason":"manual","at":0},"source":"codex:019a","turns":4}"#;
    assert_eq!(context_line(marker).as_deref(), Some("(conversation above imported from Codex)"));

    // Anything else is left for the caller to render as-is.
    assert_eq!(context_line("plain text handoff note"), None);
    assert_eq!(context_line(r#"{"goal":"no handoff key"}"#), None);
}

/// Kept verbatim (CLAUDE.md 7.17): a paraphrase would pass while the real
/// message still slipped through.
#[test]
fn a_refused_model_is_a_reason_to_move_on_but_a_long_answer_is_not() {
    use chorus_core::handoff::is_refused_configuration;
    assert!(is_refused_configuration(
        "The 'gpt-6-astra' model is not supported when using Codex with a ChatGPT account."
    ));
    // Verbatim head of agy's reply through an old bridge, 29 Dec 2026.
    let agy = format!(
        "Antigravity CLI error: error: invalid model selection (--model \"gemini-3.8-flash-high\" --effort \"\"): \
         model gemini-3.8-flash-high is not recognized as a known model or custom model in settings\nAvailable models:\n{}",
        "  Gemini Neon (High)\n".repeat(25)
    );
    assert!(is_refused_configuration(&agy));
    assert_eq!(HandoffReason::from_failure(&agy), Some(HandoffReason::Failover));
    assert!(!is_refused_configuration("PONG"));
    assert!(!is_refused_configuration(""));
    let long = format!(
        "{} Note: the old model is not supported anymore, so I switched the config.",
        "Updated the routing table and the tests. ".repeat(20)
    );
    assert!(!is_refused_configuration(&long));
}

fn paths(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_turn_that_edits_code_and_tests_leaves_a_note_for_the_next_agent() {
    let note = tests_with_code_note(&paths(&["src/lib.rs", "tests/api.rs", "tests/b.rs"]))
        .expect("code and tests together");
    assert!(note.contains("tests/api.rs") && note.contains("tests/b.rs"), "{note}");
    assert!(!note.contains('\n'), "one line: {note}");
}

#[test]
fn the_note_names_three_tests_at_most() {
    let note = tests_with_code_note(&paths(&[
        "src/lib.rs", "tests/a.rs", "tests/b.rs", "tests/c.rs", "tests/d.rs", "tests/e.rs",
    ]))
    .unwrap();
    assert!(note.contains("tests/c.rs") && !note.contains("tests/d.rs"), "{note}");
    assert!(note.contains("+2"), "{note}");
}

#[test]
fn tests_alone_or_code_alone_leave_no_note() {
    assert_eq!(tests_with_code_note(&paths(&["tests/a.rs", "tests/b.rs"])), None);
    assert_eq!(tests_with_code_note(&paths(&["src/lib.rs", "src/main.rs"])), None);
    assert_eq!(tests_with_code_note(&[]), None);
}

#[test]
fn files_chorus_writes_or_prose_do_not_count_as_the_code_half() {
    assert_eq!(
        tests_with_code_note(&paths(&["tests/a.rs", "CLAUDE.md", "AGENTS.md", "Cargo.lock", "README.md", ".claude/skills/x/SKILL.md"])),
        None
    );
}

#[test]
fn evidence_lists_commands_with_exit_codes_and_what_is_unverified() {
    use chorus_core::handoff::evidence;
    use chorus_core::render::encode_tool_result;
    use chorus_core::types::{Event, EventKind};
    let ev = |seq: i64, kind: EventKind, body: &str| {
        (
            Event { seq, t: seq, sess: 1, parent: None, kind, actor: 1, body: Some(body.into()), blob: None, tok_in: None, tok_out: None, cost_usd: None, model_id: None },
            body.to_string(),
        )
    };
    let events = vec![
        ev(1, EventKind::ToolCall, "execute: cargo test"),
        ev(2, EventKind::ToolResult, &encode_tool_result("cargo test", "failed", Some(101), "boom")),
        ev(3, EventKind::ToolCall, "edit: src/a.rs"),
        ev(4, EventKind::ToolResult, "src/a.rs → completed"),
        ev(5, EventKind::Diff, "--- a\n+++ b"),
        ev(6, EventKind::ToolCall, "execute: git push"),
    ];
    let (evid, un) = evidence(&events);
    assert_eq!(evid, vec!["`cargo test` → exit 101", "`git push` → no result recorded"]);
    assert!(un.iter().any(|u| u.contains("no check/test/build command succeeded")), "{un:?}");
    assert!(un.iter().any(|u| u.contains("`cargo test` last ended with exit 101")), "{un:?}");
    assert!(un.iter().any(|u| u.contains("`git push` was started")), "{un:?}");

    // A passing run after the edit clears the first two.
    let mut ok = events.clone();
    ok.push(ev(7, EventKind::ToolCall, "execute: cargo test"));
    ok.push(ev(8, EventKind::ToolResult, &encode_tool_result("cargo test", "completed", Some(0), "")));
    let (_, un) = evidence(&ok);
    assert!(!un.iter().any(|u| u.contains("no check/test/build") || u.contains("last ended")), "{un:?}");

    // No tool events, no sections: the brief renders exactly as before.
    assert_eq!(evidence(&[]), (vec![], vec![]));
}
