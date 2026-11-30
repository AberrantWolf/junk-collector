//! Finds the real `flac` program for tests that call it.
//!
//! `COLLECTOR_TEST_FLAC` names the program to use; otherwise it is looked up on
//! `PATH`. When it can't be found, the test fails if `CI` is set. Elsewhere it
//! prints a `SKIPPED:` line straight to the terminal (the test harness hides
//! ordinary output from passing tests) and the caller skips the part that
//! needs it. The server tests have the same helper for `flac` and `ffmpeg`.

use std::io::Write;
use std::path::{Path, PathBuf};

pub fn flac() -> Option<PathBuf> {
    find("flac", "COLLECTOR_TEST_FLAC")
}

fn find(program: &str, variable: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(variable) {
        let path = PathBuf::from(path);
        assert!(
            executable(&path),
            "{variable} is {path:?}, which is not a {program} program"
        );
        return Some(path);
    }
    if let Some(path) = std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|directory| directory.join(program))
        .find(|path| executable(path))
    {
        return Some(path);
    }
    let test = std::thread::current().name().unwrap_or("a test").to_owned();
    let in_ci = std::env::var("CI").is_ok_and(|value| !value.is_empty() && value != "false");
    assert!(
        !in_ci,
        "{test} needs {program}, which is not on PATH; CI must install it (or set {variable})"
    );
    // Written to the real stderr so the harness's output capture can't hide it.
    let _ = writeln!(
        std::io::stderr(),
        "SKIPPED: {test} needs {program}, which is not on PATH (install it or set {variable})"
    );
    None
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
