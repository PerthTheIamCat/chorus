//! Which version of each provider's CLI and ACP bridge is on this Mac, which
//! one upstream offers now, and the command that updates it.
//!
//! Nothing here is pinned: "latest" is whatever npm or Homebrew says today.
//! Reading the installed version runs `<cli> --version` (no login, no
//! network); reading the latest one asks the registry, so the app calls
//! [`report`] off the main thread and not on a turn's path.

use std::process::{Command, Stdio};

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProviderVersions {
    pub id: &'static str,
    /// `claude --version` etc.; `None` when the CLI is not installed.
    pub cli_version: Option<String>,
    pub cli_latest: Option<String>,
    pub cli_update_available: bool,
    /// Run in Terminal by the app's "อัปเดต" button: a global install, so it
    /// may ask for the user's password, which Chorus must never see.
    pub cli_update_command: String,
    /// The ACP bridge Chorus installed in `~/.chorus/bridges`, if npm's.
    pub bridge_version: Option<String>,
    pub bridge_latest: Option<String>,
    pub bridge_update_available: bool,
}

/// The first word of `--version` output that starts with a digit:
/// `2.1.40 (Claude Code)`, `codex-cli 0.180.0`, `agy 1.6.5`.
pub fn parse_version(out: &str) -> Option<String> {
    out.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
        .map(|w| w.trim_start_matches('v'))
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'))
        .filter(|w| w.len() <= 64 && w.chars().all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c)))
        .map(str::to_string)
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .env("PATH", chorus_acp::env::agent_path(None))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn npm_latest(package: &str) -> Option<String> {
    run("npm", &["--userconfig=/dev/null", "--registry=https://registry.npmjs.org", "view", package, "version", "--json"])
        .and_then(|o| parse_version(o.trim().trim_matches('"')))
}

fn brew_latest(name: &str) -> Option<String> {
    let o = run("brew", &["info", "--json=v2", name])?;
    let v: serde_json::Value = serde_json::from_str(&o).ok()?;
    v.pointer("/formulae/0/versions/stable")
        .or_else(|| v.pointer("/casks/0/version"))
        .and_then(serde_json::Value::as_str)
        .and_then(parse_version)
}

/// `(cli, how latest is read, update command)` per provider.
fn recipe(id: &str) -> (&'static str, fn() -> Option<String>, &'static str) {
    match id {
        "claude" => ("claude", || npm_latest("@anthropic-ai/claude-code"), "npm install -g @anthropic-ai/claude-code@latest"),
        "codex" => ("codex", || npm_latest("@openai/codex"), "npm install -g @openai/codex@latest"),
        _ => ("agy", || brew_latest("antigravity"), "brew upgrade antigravity"),
    }
}

fn newer(latest: &Option<String>, have: &Option<String>) -> bool {
    matches!((latest, have), (Some(l), Some(h)) if chorus_acp::bridges::newer(l, h))
}

pub fn for_provider(id: &'static str) -> ProviderVersions {
    chorus_acp::env::repair_process_path();
    let (cli, latest, update) = recipe(id);
    let cli_version = run(cli, &["--version"]).and_then(|o| parse_version(&o));
    let cli_latest = latest();
    let bridge = chorus_acp::bridges::package_for(id).filter(|_| id != "antigravity");
    let bridge_version = bridge.and_then(|p| p.installed()).map(|(v, _)| v);
    let bridge_latest = bridge.and_then(|p| p.latest().ok());
    ProviderVersions {
        id,
        cli_update_available: newer(&cli_latest, &cli_version),
        bridge_update_available: newer(&bridge_latest, &bridge_version),
        cli_version,
        cli_latest,
        cli_update_command: update.to_string(),
        bridge_version,
        bridge_latest,
    }
}

pub fn report() -> Vec<ProviderVersions> {
    ["claude", "codex", "antigravity"].map(for_provider).into_iter().collect()
}

/// Update the bridge Chorus owns for `id` to npm's latest. Sessions already
/// running keep the folder they started from.
pub fn update_bridge(id: &str) -> anyhow::Result<String> {
    let p = chorus_acp::bridges::package_for(id)
        .filter(|_| id != "antigravity")
        .ok_or_else(|| anyhow::anyhow!("{id} ไม่มี bridge จาก npm ให้อัปเดต"))?;
    let dir = p.update()?;
    Ok(dir.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_from_the_real_outputs() {
        assert_eq!(parse_version("2.1.40 (Claude Code)\n").as_deref(), Some("2.1.40"));
        assert_eq!(parse_version("codex-cli 0.180.0").as_deref(), Some("0.180.0"));
        assert_eq!(parse_version("agy v1.6.5").as_deref(), Some("1.6.5"));
        assert_eq!(parse_version("no version here"), None);
        assert_eq!(parse_version("1.0; rm -rf ~"), None);
    }
}
