//! The npm bridges, installed into Chorus's own folder and started directly.
//!
//! `npx -y <package>` asks the registry about the package on every start:
//! measured at 1.5–2 s before the bridge says anything (29 Dec 2026). An
//! installed copy starts in 0.1–0.4 s. Without one, `npx` is still the
//! fallback.
//!
//! Nothing is pinned: an install takes the version npm calls latest, and
//! [`Package::latest`] / [`Package::update`] let the app say "มีเวอร์ชันใหม่"
//! and fetch it, so a bridge release never waits for a Chorus release. The
//! version only changes when the user installs or updates, never between two
//! turns.
//!
//! Each version has its own folder and is moved into place when complete, so
//! an update never rewrites files a running bridge has open; the newest
//! complete folder is the one started. The folder is outside what the agent
//! sandbox may write.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Package {
    pub bin: &'static str,
    pub npm: &'static str,
}

pub const CODEX: Package = Package { bin: "codex-acp", npm: "@agentclientprotocol/codex-acp" };

pub const CLAUDE: Package = Package { bin: "claude-agent-acp", npm: "@agentclientprotocol/claude-agent-acp" };

pub const ALL: [&Package; 2] = [&CODEX, &CLAUDE];

/// `~/.chorus/bridges`, or under `CHORUS_STATE_DIR`.
fn root() -> Option<PathBuf> {
    std::env::var_os("CHORUS_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".chorus")))
        .map(|d| d.join("bridges"))
}

/// Numeric parts of `1.2.3`; a prerelease or anything else is `None`.
fn release_key(v: &str) -> Option<Vec<u64>> {
    if v.contains('-') {
        return None;
    }
    v.split('.').map(|p| p.parse().ok()).collect()
}

/// Is `a` a later release than `b`?
pub fn newer(a: &str, b: &str) -> bool {
    match (release_key(a), release_key(b)) {
        (Some(x), Some(y)) => x > y,
        _ => a != b,
    }
}

/// A version npm printed, before it goes into `pkg@ver` and a folder name.
fn clean_version(v: &str) -> Option<String> {
    let v = v.trim().trim_matches('"');
    (v.chars().next().is_some_and(|c| c.is_ascii_digit())
        && v.len() <= 64
        && v.chars().all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c)))
    .then(|| v.to_string())
}

impl Package {
    fn dir(&self, root: &Path, version: &str) -> PathBuf {
        root.join(format!("{}-{}", self.bin, version))
    }

    fn script_in(&self, dir: &Path) -> PathBuf {
        dir.join("node_modules/.bin").join(self.bin)
    }

    /// The newest complete install: its version and folder.
    pub fn installed(&self) -> Option<(String, PathBuf)> {
        let root = root()?;
        let prefix = format!("{}-", self.bin);
        std::fs::read_dir(&root)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let version = clean_version(name.strip_prefix(&prefix)?)?;
                let dir = e.path();
                self.script_in(&dir).is_file().then_some((version, dir))
            })
            .max_by(|a, b| {
                if newer(&a.0, &b.0) {
                    std::cmp::Ordering::Greater
                } else if newer(&b.0, &a.0) {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
    }

    /// The command that starts the installed copy; `None` when it is not
    /// installed or there is nothing to run it with.
    pub fn command(&self) -> Option<Vec<String>> {
        let (_, dir) = self.installed()?;
        let script = self.script_in(&dir);
        let runtime = crate::codex::find_binary("bun").or_else(|| crate::codex::find_binary("node"))?;
        Some(vec![runtime.to_string_lossy().into_owned(), script.to_string_lossy().into_owned()])
    }

    /// What npm calls latest right now (network).
    pub fn latest(&self) -> Result<String> {
        let npm = crate::codex::find_binary("npm").ok_or_else(|| anyhow!("ไม่พบ npm"))?;
        let out = Command::new(npm)
            .args(["--userconfig=/dev/null", "--registry=https://registry.npmjs.org", "view", self.npm, "version", "--json"])
            .env("PATH", crate::env::agent_path(None))
            .stdin(Stdio::null())
            .output()
            .context("npm view")?;
        anyhow::ensure!(out.status.success(), "npm could not say which {} is latest", self.npm);
        clean_version(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| anyhow!("npm returned no usable version"))
    }

    /// Install the latest version unless some version is already there.
    pub fn install(&self) -> Result<PathBuf> {
        if let Some((_, dir)) = self.installed() {
            return Ok(dir);
        }
        let v = self.latest()?;
        self.install_version(&v)
    }

    /// Install the latest version if it is newer than what is installed.
    /// The old folder stays: a running session may still have it open.
    pub fn update(&self) -> Result<PathBuf> {
        let v = self.latest()?;
        match self.installed() {
            Some((have, dir)) if !newer(&v, &have) => Ok(dir),
            _ => self.install_version(&v),
        }
    }

    fn install_version(&self, version: &str) -> Result<PathBuf> {
        let root = root().ok_or_else(|| anyhow!("no home folder"))?;
        let dest = self.dir(&root, version);
        if self.script_in(&dest).is_file() {
            return Ok(dest);
        }
        let tmp = root.join(format!(".{}-{}", self.bin, std::process::id()));
        std::fs::create_dir_all(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        std::fs::write(tmp.join("package.json"), "{\"private\":true}\n")?;
        let spec = format!("{}@{}", self.npm, version);
        let (tool, args) = match crate::codex::find_binary("bun") {
            Some(bun) => (bun, ["add", "--exact"]),
            None => (
                crate::codex::find_binary("npm").ok_or_else(|| anyhow!("ไม่พบ bun หรือ npm"))?,
                ["install", "--save-exact"],
            ),
        };
        let out = Command::new(&tool)
            .args(args)
            .arg(&spec)
            .current_dir(&tmp)
            .env("PATH", crate::env::agent_path(None))
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("run {}", tool.display()));
        let done = out.and_then(|o| {
            if !o.status.success() {
                let err = String::from_utf8_lossy(&o.stderr);
                let tail: Vec<&str> = err.lines().rev().take(4).collect();
                return Err(anyhow!("install {spec}: {}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")));
            }
            // Someone else may have finished first; theirs is the same version.
            if !dest.exists() {
                std::fs::rename(&tmp, &dest).with_context(|| format!("move into {}", dest.display()))?;
            }
            Ok(())
        });
        if tmp.exists() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        done?;
        anyhow::ensure!(self.script_in(&dest).is_file(), "{spec} has no `{}`", self.bin);
        Ok(dest)
    }
}

/// The package behind an agent name; `None` for bridges that are not npm's.
pub fn package_for(agent_name: &str) -> Option<&'static Package> {
    let n = agent_name.to_lowercase();
    if n.contains("claude") {
        Some(&CLAUDE)
    } else if n.contains("antigravity") || n.contains("agy") {
        None
    } else {
        Some(&CODEX)
    }
}

/// Install the bridge `agent_name` would otherwise fetch through `npx`, in
/// the background. At most one attempt per package while the app runs: a
/// machine without network keeps the `npx` path instead of retrying forever.
/// `CHORUS_BRIDGE_INSTALL=off` turns it off.
pub fn install_in_background(agent_name: &str) {
    use std::sync::Mutex;
    static TRIED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    if std::env::var("CHORUS_BRIDGE_INSTALL").is_ok_and(|v| v == "off") {
        return;
    }
    let Some(p) = package_for(agent_name) else { return };
    if crate::codex::bridge_for(agent_name).first().map(String::as_str) != Some("npx") {
        return;
    }
    {
        let Ok(mut tried) = TRIED.lock() else { return };
        if tried.contains(&p.bin) {
            return;
        }
        tried.push(p.bin);
    }
    std::thread::spawn(move || {
        if let Err(e) = p.install() {
            eprintln!("chorus: {} not installed, still using npx: {e:#}", p.bin);
        }
    });
}
