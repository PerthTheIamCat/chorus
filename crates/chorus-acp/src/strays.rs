//! Did a turn leave something running?
//!
//! A bridge kept alive between turns keeps whatever its agent put in the
//! background alive with it, and that can go on writing files while another
//! session has the folder, or wake the agent up on its own. Killing the bridge
//! after every turn used to settle this. Now the turn's end looks for it.
//!
//! MCP servers also start late and stay, so "a new child" is not enough. New
//! since the prompt was sent, and either started through a shell under the
//! bridge, or already orphaned (its shell has exited) with its working
//! directory inside the workspace. A process that detached *and* moved
//! elsewhere is not found; it outlived a killed bridge as well.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "fish", "dash", "ksh"];

struct Proc {
    ppid: u32,
    name: String,
}

fn list() -> Option<HashMap<u32, Proc>> {
    let out = Command::new("ps").args(["-axo", "pid=,ppid=,comm="]).output().ok()?;
    let procs: HashMap<u32, Proc> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let pid = it.next()?.parse().ok()?;
            let ppid = it.next()?.parse().ok()?;
            let comm = it.collect::<Vec<_>>().join(" ");
            let name = comm.rsplit('/').next().unwrap_or("").trim_start_matches('-').to_string();
            Some((pid, Proc { ppid, name }))
        })
        .collect();
    (!procs.is_empty()).then_some(procs)
}

/// Every process that descends from `pid`.
pub fn below(pid: u32) -> Vec<u32> {
    let now = list().unwrap_or_default();
    let mut out = vec![pid];
    let mut at = 0;
    while let Some(&parent) = out.get(at) {
        out.extend(now.iter().filter(|(p, q)| q.ppid == parent && **p != parent).map(|(p, _)| *p));
        at += 1;
    }
    out.split_off(1)
}

/// What was running before a prompt.
pub struct Before(Option<HashSet<u32>>);

pub fn before() -> Before {
    Before(list().map(|m| m.into_keys().collect()))
}

impl Before {
    /// Whether the turn answered by `bridge` left a process behind. `true`
    /// when that cannot be told.
    pub fn left_something(&self, bridge: u32, roots: &[PathBuf]) -> bool {
        let (Some(before), Some(now)) = (&self.0, list()) else {
            return true;
        };
        let mut orphans = Vec::new();
        for (pid, p) in now.iter().filter(|(pid, _)| !before.contains(pid)) {
            if p.ppid == 1 {
                orphans.push(*pid);
            } else if under_shell(&now, before, *pid, bridge) {
                return true;
            }
        }
        orphans.into_iter().any(|pid| cwd_of(pid).is_some_and(|d| roots.iter().any(|r| d.starts_with(r))))
    }
}

/// `pid` descends from `bridge` through a shell that is new as well.
fn under_shell(now: &HashMap<u32, Proc>, before: &HashSet<u32>, pid: u32, bridge: u32) -> bool {
    let (mut at, mut shell) = (pid, false);
    for _ in 0..64 {
        if at == bridge {
            return shell;
        }
        let Some(p) = now.get(&at) else { return false };
        shell |= !before.contains(&at) && SHELLS.contains(&p.name.as_str());
        at = p.ppid;
    }
    false
}

#[cfg(target_os = "linux")]
fn cwd_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(Path::new("/proc").join(pid.to_string()).join("cwd")).ok()
}

#[cfg(not(target_os = "linux"))]
fn cwd_of(pid: u32) -> Option<PathBuf> {
    let out = Command::new("lsof").args(["-a", "-d", "cwd", "-Fn", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix('n'))
        .map(|p| Path::new(p).to_path_buf())
}
