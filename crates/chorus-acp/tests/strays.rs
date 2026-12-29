//! Its own test binary: it counts this process's children, and other tests
//! start shells of their own.

use chorus_acp::strays::before;
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn sh(script: &str, dir: &Path) -> Child {
    Command::new("sh").args(["-c", script]).current_dir(dir).stdout(Stdio::null()).spawn().unwrap()
}

#[test]
fn finds_a_background_command_and_an_orphan_but_not_a_plain_child() {
    let dir = std::env::temp_dir().join(format!("chorus-strays-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let roots = [dir.clone()];
    let me = std::process::id();

    // Started without a shell, like an MCP server.
    let b = before();
    let mut plain = Command::new("sleep").arg("20").current_dir(&dir).spawn().unwrap();
    assert!(!b.left_something(me, &roots));
    plain.kill().unwrap();
    plain.wait().unwrap();

    let b = before();
    let mut held = sh("sleep 20; true", &dir);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(b.left_something(me, &roots), "a command still running under a shell");
    held.kill().unwrap();
    held.wait().unwrap();

    let b = before();
    sh("sleep 3 & true", &dir).wait().unwrap();
    assert!(b.left_something(me, &roots), "an orphan working in the project");
    let elsewhere = [dir.join("other")];
    assert!(!b.left_something(me, &elsewhere), "an orphan somewhere else is not ours");
    let _ = std::fs::remove_dir_all(&dir);
}
