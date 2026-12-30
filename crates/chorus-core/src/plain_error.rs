//! A failed turn in words a person can act on. The raw error stays available
//! as `detail`; it is a chain of internal steps around a provider's JSON.

use crate::handoff::HandoffReason;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlainError {
    pub text: String,
    /// The raw error, when `text` does not already say all of it.
    pub detail: Option<String>,
    /// Sending the same message again could work.
    pub retry: bool,
}

pub fn explain(raw: &str) -> PlainError {
    let raw = raw.trim();
    // Already written for the person ("ลบไม่ได้: <raw cause>").
    let thai = raw.chars().filter(|c| is_thai(*c)).count();
    if raw.chars().next().is_some_and(is_thai) || (thai * 5 > raw.chars().count() * 2 && !raw.contains('{')) {
        let (head, cause) = raw.split_once(": ").unwrap_or((raw, ""));
        if cause.is_empty() || cause.chars().any(is_thai) {
            return PlainError { text: raw.to_string(), detail: None, retry: false };
        }
        return PlainError { text: head.to_string(), detail: Some(cause.to_string()), retry: false };
    }
    let m = raw.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| m.contains(k));
    let reason = HandoffReason::from_failure(raw);
    let text = if m.contains("refresh oauth token") {
        // Says "if sandboxed" itself, so it goes before the sandbox rule.
        // Logging in here runs outside the sandbox and saves the renewal.
        "ต่ออายุ login ไม่ได้ กด login ใหม่แล้วลองอีกครั้ง"
    } else if has(&["cannot enforce", "sandbox"]) {
        "เปิดการป้องกันไฟล์ไม่ได้ Chorus จึงไม่เริ่มงานนี้"
    } else if reason == Some(HandoffReason::QuotaExhausted) {
        "ติดลิมิตการใช้งาน รอลิมิตรีเซ็ตหรือเลือกโมเดลอื่น"
    } else if reason == Some(HandoffReason::RateLimit) {
        "ส่งถี่เกินไป รอสักครู่แล้วลองอีกครั้ง"
    } else if has(&["authenticat", "not logged in", "/login", "revoked", "api key", "401"]) {
        "การ login หมดอายุ กด login ใหม่แล้วลองอีกครั้ง"
    } else if m.contains("invalid model selection") {
        "โมเดลที่เลือกใช้ไม่ได้แล้ว เลือกโมเดลอื่น"
    } else if reason == Some(HandoffReason::ContextExhausted) {
        "บทสนทนายาวเกินที่โมเดลนี้รับได้ เลือกโมเดลอื่นหรือเริ่ม session ใหม่"
    } else if has(&["overloaded", "503", "502", "unavailable", "gateway", "upstream"]) {
        "ผู้ให้บริการขัดข้องชั่วคราว ลองอีกครั้ง"
    } else if has(&["network", "dns", "enotfound", "econn", "etimedout", "fetch failed", "connection re"]) {
        "ต่ออินเทอร์เน็ตไม่ได้ ตรวจการเชื่อมต่อแล้วลองอีกครั้ง"
    } else if has(&["stalled", "timed out", "timeout"]) {
        "agent เงียบไปนานเกินไป Chorus จึงหยุดรอ ลองอีกครั้ง"
    } else if has(&["spawn [", "command not found"]) {
        "เปิดโปรแกรมของ agent ไม่ได้ ตรวจในตั้งค่า › Agent"
    } else if reason.is_some() {
        "agent ปิดตัวกลางคัน ลองอีกครั้ง"
    } else {
        "agent ทำงานนี้ไม่สำเร็จ ลองอีกครั้งหรือเลือกโมเดลอื่น"
    };
    PlainError {
        text: text.to_string(),
        detail: (!raw.is_empty()).then(|| raw.to_string()),
        retry: true,
    }
}

fn is_thai(c: char) -> bool {
    ('\u{0E00}'..='\u{0E7F}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_turn_reads_as_a_sentence_and_keeps_the_raw_error() {
        let raw = r#"relay chain exhausted: agent turn: session/prompt: agent returned error: {"code":-32603,"message":"Internal error: You've hit your limit · resets 9:50pm (Asia/Bangkok)"}"#;
        let e = explain(raw);
        assert!(e.text.starts_with("ติดลิมิต"), "{}", e.text);
        assert_eq!(e.detail.as_deref(), Some(raw));
        assert!(e.retry);
        for raw in [
            "agent turn: Failed to authenticate. API Error: 401",
            "agent stalled",
            r#"agent returned error: {"code":-32603,"message":"boom"}"#,
            "turn failed",
            "",
        ] {
            let e = explain(raw);
            assert!(e.text.chars().any(is_thai) && !e.text.contains('{'), "{raw}: {}", e.text);
        }
        assert!(explain("Failed to authenticate").text.contains("login"));
        let renew = "Internal error: Failed to refresh OAuth token: can't save to the Keychain. If locked, run `security unlock-keychain`. If sandboxed, use `claude setup-token`. Otherwise, retry, then `claude auth login`";
        assert!(explain(renew).text.contains("login"), "{}", explain(renew).text);
        assert_eq!(HandoffReason::from_failure(renew), Some(HandoffReason::Failover));
    }

    #[test]
    fn a_message_already_in_thai_is_left_alone() {
        let e = explain("Claude ยังไม่ได้ login กด Login แล้วส่งใหม่อีกครั้ง");
        assert_eq!((e.text.as_str(), e.detail, e.retry), ("Claude ยังไม่ได้ login กด Login แล้วส่งใหม่อีกครั้ง", None, false));
        let e = explain("เปิด session ไม่ได้ (โฟลเดอร์ยังอยู่ไหม?)");
        assert_eq!((e.text.as_str(), e.detail, e.retry), ("เปิด session ไม่ได้ (โฟลเดอร์ยังอยู่ไหม?)", None, false));
        let e = explain("ลบไม่ได้: database is locked");
        assert_eq!((e.text.as_str(), e.detail.as_deref()), ("ลบไม่ได้", Some("database is locked")));
    }
}
