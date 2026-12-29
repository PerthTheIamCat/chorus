//! Shared helpers for chorus-cli integration tests.

use std::path::PathBuf;

/// The `acp-probe` binary (it serves the mock agent via `--serve-mock`).
///
/// `acp-probe` belongs to chorus-acp, so `CARGO_BIN_EXE_*` is not available
/// here. Cargo's newer build-dir layout puts test executables under
/// `target/<profile>/build/<pkg>/<hash>/out/` instead of `target/<profile>/deps/`,
/// so "pop `deps`" no longer lands in `target/<profile>`. Walk up from the test
/// executable until a directory holds the binary — built binaries still land in
/// `target/<profile>/` under either layout.
pub fn probe_bin() -> PathBuf {
    keep_mock_failures_out_of_home();
    let exe = std::env::current_exe().expect("test exe");
    let mut tried = Vec::new();
    for dir in exe.ancestors().skip(1) {
        for name in ["acp-probe", "acp-probe.exe"] {
            let p = dir.join(name);
            if p.is_file() {
                return p;
            }
            tried.push(p);
        }
    }
    panic!(
        "acp-probe not found above {} — build it first (`cargo build --workspace --all-targets`, CLAUDE.md 7.8). Tried: {:?}",
        exe.display(),
        tried
    );
}

/// Every test that runs the mock comes through `probe_bin`, so its limits and
/// failures land in a scratch directory instead of the developer's `~/.chorus`.
fn keep_mock_failures_out_of_home() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("chorus-test-state-{}", std::process::id()));
        std::env::set_var("CHORUS_STATE_DIR", dir);
    });
}
