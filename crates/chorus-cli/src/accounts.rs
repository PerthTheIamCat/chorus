//! More than one login per provider.
//!
//! An account is nothing but a config directory: Codex reads its login from
//! `CODEX_HOME`, Claude Code from `CLAUDE_CONFIG_DIR`. So `codex@work` is the
//! Codex bridge spawned with `CODEX_HOME=~/.chorus/accounts/codex/work`, and
//! plain `codex` is the CLI's own default home. Chorus never sees or stores a
//! token — each account is logged in through its own CLI, once.
//!
//! The relay treats `claude@work` as just another agent in the chain, so when
//! one account hits its limit the next account of the same provider can take
//! over before Chorus switches provider.

use std::path::PathBuf;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `claude@work` → (`claude`, Some(`work`)); `codex` → (`codex`, None).
pub fn split(name: &str) -> (&str, Option<&str>) {
    match name.split_once('@') {
        Some((base, acct)) if !acct.is_empty() => (base, Some(acct)),
        _ => (name, None),
    }
}

/// Root of the extra accounts for one agent.
pub fn root(agent: &str) -> Option<PathBuf> {
    home().map(|h| h.join(".chorus/accounts").join(agent))
}

/// The config dir an agent name runs with. `None` account = the CLI's default.
pub fn dir(agent: &str, account: Option<&str>) -> Option<PathBuf> {
    match account {
        Some(a) => root(agent).map(|r| r.join(a)),
        None if agent.contains("claude") => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".claude"))),
        None if agent.contains("antigravity") || agent.contains("agy") => {
            std::env::var_os("ANTIGRAVITY_CONFIG_DIR")
                .or_else(|| std::env::var_os("AGY_HOME"))
                .map(PathBuf::from)
                .or_else(|| home().map(|h| h.join(".gemini/antigravity")))
        }
        None => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".codex"))),
    }
}

fn env_key(agent: &str) -> &'static str {
    if agent.contains("claude") {
        "CLAUDE_CONFIG_DIR"
    } else if agent.contains("antigravity") || agent.contains("agy") {
        "ANTIGRAVITY_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    }
}

/// Extra environment for spawning `name` (empty for a default account).
pub fn env_for(name: &str) -> Vec<(String, String)> {
    let (agent, account) = split(name);
    match (account, dir(agent, account)) {
        (Some(_), Some(d)) => vec![(env_key(agent).to_string(), d.to_string_lossy().into_owned())],
        _ => Vec::new(),
    }
}

/// A name usable as a directory and inside an agent name.
pub fn valid_name(account: &str) -> bool {
    !account.is_empty()
        && account.len() <= 40
        && account
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Every extra account of `agent`, sorted.
pub fn list(agent: &str) -> Vec<String> {
    let Some(r) = root(agent) else {
        return Vec::new();
    };
    let mut out: Vec<String> = std::fs::read_dir(r)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    out.sort();
    out
}

/// Where to look for sessions other tools left on disk: each CLI's default
/// config dir plus every extra Chorus account of Claude and Codex.
pub fn session_roots() -> Vec<chorus_core::external_sessions::Root> {
    use chorus_core::external_sessions::{default_roots, Provider, Root};
    let mut out = default_roots();
    for provider in [Provider::Claude, Provider::Codex] {
        for account in list(provider.agent()) {
            if let Some(dir) = dir(provider.agent(), Some(&account)) {
                out.push(Root { provider, dir, account: Some(account) });
            }
        }
    }
    out
}

/// How an account looks in the UI: a name the user chose (any language),
/// an icon key and an accent colour. Purely cosmetic — the account's
/// identity stays the directory name, so renaming never touches a login or
/// a relay chain that already says `claude@work`. Stored next to the login
/// so removing the account removes it too.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// `provider`, or `sf:<symbol>` — the shell decides what each means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The provider account this login belongs to, as its own CLI reports it
    /// (so two Claude or two Codex logins can be told apart). Never typed by
    /// the user and never a token: see [`refresh_email`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

const META_FILE: &str = "chorus-account.json";

fn meta_path(agent: &str, account: Option<&str>) -> Option<PathBuf> {
    match account {
        Some(a) => dir(agent, Some(a)).map(|d| d.join(META_FILE)),
        // The CLI's own login lives outside our tree; keep its look beside
        // the extra accounts, where `list` ignores plain files.
        None => root(agent).map(|r| r.join(".default.json")),
    }
}

impl Meta {
    /// Trim, drop empties and anything that is not what the UI can draw.
    pub fn cleaned(mut self) -> Meta {
        self.label = self
            .label
            .map(|l| l.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect::<String>())
            .filter(|l| !l.is_empty());
        self.icon = self
            .icon
            .map(|i| i.trim().to_string())
            .filter(|i| {
                !i.is_empty()
                    && i.len() <= 40
                    && i.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
            });
        self.email = self.email.and_then(|e| clean_email(&e));
        self.color = self.color.map(|c| c.trim().to_string()).filter(|c| {
            c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())
        });
        self
    }
}

/// The saved look of an account; default when none was set.
pub fn meta(agent: &str, account: Option<&str>) -> Meta {
    meta_path(agent, account)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Meta>(&s).ok())
        .map(Meta::cleaned)
        .unwrap_or_default()
}

/// Save an account's look (an all-empty `Meta` clears it).
pub fn set_meta(agent: &str, account: Option<&str>, m: Meta) -> anyhow::Result<()> {
    if let Some(a) = account {
        anyhow::ensure!(valid_name(a), "invalid account name");
    }
    let p = meta_path(agent, account).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    let mut m = m.cleaned();
    // The look sheet sends name, icon and colour only; the email is ours.
    if m.email.is_none() {
        m.email = meta(agent, account).email;
    }
    if m == Meta::default() {
        let _ = std::fs::remove_file(&p);
        return Ok(());
    }
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(p, serde_json::to_string(&m)?)?;
    Ok(())
}

/// An address as a CLI printed it, or nothing: one line, one `@`, a dot in the
/// domain, nothing a label could not show.
pub fn clean_email(e: &str) -> Option<String> {
    let e = e.trim();
    let (user, domain) = e.split_once('@')?;
    let ok = e.len() <= 254
        && !user.is_empty()
        && domain.contains('.')
        && !domain.contains('@')
        && e.chars().all(|c| c.is_ascii_graphic() || (!c.is_ascii() && !c.is_control()));
    ok.then(|| e.to_string())
}

/// [`set_meta`] that also writes `email` as given, `None` included.
pub fn set_meta_with_email(agent: &str, account: Option<&str>, m: Meta) -> anyhow::Result<()> {
    let p = meta_path(agent, account).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    let m = m.cleaned();
    if m == Meta::default() {
        let _ = std::fs::remove_file(&p);
        return Ok(());
    }
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(p, serde_json::to_string(&m)?)?;
    Ok(())
}

/// Remember which provider account a login belongs to.
pub fn remember_email(agent: &str, account: Option<&str>, email: &str) -> anyhow::Result<()> {
    let Some(email) = clean_email(email) else { return Ok(()) };
    let mut m = meta(agent, account);
    if m.email.as_deref() == Some(email.as_str()) {
        return Ok(());
    }
    m.email = Some(email);
    let p = meta_path(agent, account).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(p, serde_json::to_string(&m)?)?;
    Ok(())
}

/// Ask the provider's own CLI which account this login is, and remember it.
/// Off the caller's thread, at most one ask per account at a time; nothing
/// is printed, and only the address is kept. Antigravity's CLI offers no
/// such answer yet, so its accounts show their folder name only.
pub fn refresh_email(agent: &str, account: Option<&str>) {
    static ASKING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{agent}@{}", account.unwrap_or(""));
    if let Ok(mut a) = ASKING.lock() {
        if a.contains(&key) {
            return;
        }
        a.push(key.clone());
    }
    let (agent, account) = (agent.to_string(), account.map(str::to_string));
    std::thread::spawn(move || {
        let acct = account.as_deref();
        let dir = acct.and_then(|_| dir(&agent, acct));
        let found = if agent.contains("claude") {
            crate::agents::claude_auth_info(dir.as_deref()).and_then(|i| i.email)
        } else if agent == "codex" {
            crate::agents::codex_email(dir.as_deref())
        } else {
            None
        };
        if let Some(e) = found {
            let _ = remember_email(&agent, acct, &e);
        }
        if let Ok(mut a) = ASKING.lock() {
            a.retain(|k| *k != key);
        }
    });
}

/// A directory name for a new account: `wanted` (or the label's ASCII
/// letters/digits) made valid and not already taken.
pub fn free_name(agent: &str, wanted: Option<&str>, label: Option<&str>) -> String {
    let slug = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
        out.trim_end_matches('-').chars().take(30).collect::<String>()
    };
    let mut base = wanted.map(slug).filter(|s| !s.is_empty()).or_else(|| label.map(slug).filter(|s| !s.is_empty())).unwrap_or_default();
    if base.is_empty() {
        base = "account".to_string();
    }
    let taken = list(agent);
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !taken.contains(c))
        .expect("unbounded range")
}

/// Create an account's (empty) config dir. Logging in fills it.
pub fn add(agent: &str, account: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(valid_name(account), "ชื่อบัญชีใช้ได้แค่ a-z 0-9 - _ (ไม่เกิน 40 ตัว)");
    let d = dir(agent, Some(account)).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// Delete an extra account's config dir — its login and local history.
pub fn remove(agent: &str, account: &str) -> anyhow::Result<()> {
    anyhow::ensure!(valid_name(account), "invalid account name");
    // It would write its login into the folder that is going away.
    crate::login::cancel(agent, Some(account));
    let d = dir(agent, Some(account)).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    if d.exists() {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The command that logs this account in, for the user to run in Terminal.
pub fn login_command(agent: &str, account: Option<&str>) -> String {
    let base = if agent.contains("claude") {
        "claude"
    } else if agent.contains("antigravity") || agent.contains("agy") {
        "agy login"
    } else {
        "codex login"
    };
    match (account, dir(agent, account)) {
        (Some(_), Some(d)) => format!("{}=\"{}\" {base}", env_key(agent), d.display()),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_env() {
        assert_eq!(split("claude@work"), ("claude", Some("work")));
        assert_eq!(split("codex"), ("codex", None));
        assert_eq!(split("antigravity"), ("antigravity", None));
        assert_eq!(split("codex@"), ("codex@", None));
        assert!(env_for("codex").is_empty());
        assert!(env_for("antigravity").is_empty());
        let e = env_for("codex@work");
        assert_eq!(e[0].0, "CODEX_HOME");
        assert!(e[0].1.ends_with(".chorus/accounts/codex/work"));
        assert_eq!(env_for("claude@x")[0].0, "CLAUDE_CONFIG_DIR");
        assert_eq!(env_for("antigravity@x")[0].0, "ANTIGRAVITY_CONFIG_DIR");
        assert_eq!(login_command("antigravity", None), "agy login");
        assert_eq!(login_command("codex", None), "codex login");
        assert_eq!(login_command("claude", None), "claude");
        assert!(!valid_name("../x"));
        assert!(valid_name("work-2"));
    }
}
