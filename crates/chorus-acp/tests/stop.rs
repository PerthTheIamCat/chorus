//! Alone in its file: it changes how the whole test process treats signals.
#![cfg(unix)]

use chorus_acp::scope;
use std::time::{Duration, Instant};

extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
    fn sigfillset(set: *mut [u64; 16]) -> i32;
    fn pthread_sigmask(how: i32, set: *const [u64; 16], old: *mut [u64; 16]) -> i32;
}

/// The Mac app runs turns on dispatch threads, which block signals. Agents used
/// to inherit that, so a stopped one ran on to the end of its turn.
#[test]
fn stop_reaches_an_agent_started_from_a_thread_that_blocks_signals() {
    const SIG_IGN: usize = 1;
    // And it treats SIGPIPE the way a process does that Rust did not start.
    unsafe {
        signal(15, SIG_IGN);
        signal(13, 0);
        let mut all = [0; 16];
        sigfillset(&mut all);
        let set_mask = if cfg!(target_os = "linux") { 2 } else { 3 };
        assert_eq!(pthread_sigmask(set_mask, &all, std::ptr::null_mut()), 0);
    }

    let tag = scope::new_tag();
    let _scope = scope::cancel_scope(tag);
    // Reads nothing and says nothing; ends by itself only after 20 s. Its
    // command runs in a process group of its own, the way Codex starts one.
    let pid_file = std::env::temp_dir().join(format!("chorus-stop-{}", std::process::id()));
    let script = "set -m; sleep 20 & echo $! > \"$0\"; wait";
    let cmd = ["bash".to_string(), "-c".into(), script.into(), pid_file.display().to_string()];
    let log = std::sync::Arc::new(std::sync::Mutex::new(Box::new(std::io::sink()) as Box<dyn std::io::Write + Send>));
    let mut agent = chorus_acp::Agent::spawn(&cmd, log).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(chorus_acp::cancel_tag(tag), 1);
    let asked = Instant::now();
    while agent.exited().is_none() {
        assert!(asked.elapsed() < Duration::from_secs(5), "still running after Stop");
        std::thread::sleep(Duration::from_millis(50));
    }
    let command = std::fs::read_to_string(&pid_file).unwrap();
    let _ = std::fs::remove_file(&pid_file);
    let running = || std::process::Command::new("ps").args(["-p", command.trim()]).output().unwrap().status.success();
    while running() {
        assert!(asked.elapsed() < Duration::from_secs(5), "its command is still running after Stop");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A late answer to an agent that is gone is an error, not the end of us.
    assert!(agent.notify("late", serde_json::json!({})).is_err());
}
