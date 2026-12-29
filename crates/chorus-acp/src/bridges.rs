//! The npm bridges, installed once at a pinned version and started directly.
//!
//! `npx -y <package>` asks the registry about the package on every start:
//! measured at 1.5–2 s before the bridge says anything (29 Dec 2026), and the
//! version underneath can change between two turns. An installed copy starts in
//! 0.1–0.4 s and is the version Chorus was tested with. Without one, `npx` is
//! still the fallback.
//!
//! Each version has its own folder and is moved into place when complete, so
//! an update never rewrites files a running bridge has open. The folder is
//! outside what the agent sandbox may write.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Package {
    pub bin: &'static str,
    pub npm: &'static str,
    pub version: &'static str,
}

pub const CODEX: Package = Package {
    bin: "codex-acp",
    npm: "@agentclientprotocol/codex-acp",
    version: "2.18.0",
};

pub const CLAUDE: Package = Package {
    bin: "claude-agent-acp",
    npm: "@agentclientprotocol/claude-agent-acp",
    version: "0.120.1",
};

pub const ALL: [&Package; 2] = [&CODEX, &CLAUDE];

/// `~/.chorus/bridges`, or under `CHORUS_STATE_DIR`.
fn root() -> Option<PathBuf> {
    std::env::var_os("CHORUS_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".chorus")))
        .map(|d| d.join("bridges"))
}

impl Package {
    fn dir(&self, root: &Path) -> PathBuf {
        root.join(format!("{}-{}", self.bin, self.version))
    }

    fn script(&self, root: &Path) -> PathBuf {
        self.dir(root).join("node_modules/.bin").join(self.bin)
    }

    /// The command that starts the installed copy; `None` when it is not
    /// installed or there is nothing to run it with.
    pub fn command(&self) -> Option<Vec<String>> {
        let script = self.script(&root()?);
        if !script.is_file() {
            return None;
        }
        let runtime = crate::codex::find_binary("bun").or_else(|| crate::codex::find_binary("node"))?;
        Some(vec![
            runtime.to_string_lossy().into_owned(),
            script.to_string_lossy().into_owned(),
        ])
    }

    /// Download and install this version with Bun, or npm where there is no
    /// Bun. Returns at once when it is already there.
    pub fn install(&self) -> Result<PathBuf> {
        let root = root().ok_or_else(|| anyhow!("no home folder"))?;
        let dest = self.dir(&root);
        if self.script(&root).is_file() {
            return Ok(dest);
        }
        let tmp = root.join(format!(".{}-{}", self.bin, std::process::id()));
        std::fs::create_dir_all(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        std::fs::write(tmp.join("package.json"), "{\"private\":true}\n")?;
        let spec = format!("{}@{}", self.npm, self.version);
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
        anyhow::ensure!(self.script(&root).is_file(), "{spec} has no `{}`", self.bin);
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
