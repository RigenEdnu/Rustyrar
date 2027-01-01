//! The command-line tool: what it says about skipped entries, and Ctrl-C.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustyrar"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

/// The error output of a command that has to succeed.
fn stderr(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn skipped_entries_are_printed() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("src/a"), "a").unwrap();
    let made = Command::new("mkfifo")
        .arg(dir.join("src/pipe"))
        .status()
        .unwrap();
    assert!(made.success());

    let printed = stderr(dir, &["create", "t.7z", "src"]);
    assert!(
        printed.contains("\nnote: src/pipe: not a regular file\n"),
        "{printed}"
    );
}

/// A creation that takes a while, once it has made its temporary file.
fn slow_creation(dir: &Path) -> std::process::Child {
    start_creation(dir, 400, Command::new(env!("CARGO_BIN_EXE_rustyrar")))
}

fn start_creation(dir: &Path, megabytes: u64, mut program: Command) -> std::process::Child {
    use std::process::Stdio;
    // Without content on the disk.
    fs::File::create(dir.join("zeros"))
        .unwrap()
        .set_len(megabytes << 20)
        .unwrap();
    let mut child = program
        .args(["create", "t.tar.gz", "zeros", "--level", "maximum"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while names_in(dir).len() < 2 {
        assert!(child.try_wait().unwrap().is_none() && start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child
}

fn names_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn signal(child: &std::process::Child, name: &str) {
    let sent = Command::new("kill")
        .arg(name)
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
fn a_signal_cancels_and_cleans_up() {
    for name in ["-INT", "-TERM"] {
        let tmp = TempDir::new().unwrap();
        let mut child = slow_creation(tmp.path());
        signal(&child, name);
        let status = child.wait().unwrap();
        assert_eq!(names_in(tmp.path()), ["zeros"], "{name}: {status}");
        assert_eq!(status.code(), Some(130), "{name}: {status}");
    }
}

#[test]
fn a_second_signal_ends_at_once() {
    use std::os::unix::process::ExitStatusExt;
    let tmp = TempDir::new().unwrap();
    let mut child = slow_creation(tmp.path());
    // Both arrive before the program can do anything about the first one.
    ["-STOP", "-INT", "-TERM", "-CONT"]
        .iter()
        .for_each(|name| signal(&child, name));
    let status = child.wait().unwrap();
    assert!(status.signal().is_some(), "{status}");
}

/// As the shell does for a program in the background.
#[test]
fn a_signal_that_is_ignored_stays_so() {
    let tmp = TempDir::new().unwrap();
    let mut shell = Command::new("/bin/sh");
    let script = "trap '' INT; exec \"$0\" \"$@\"";
    shell.args(["-c", script, env!("CARGO_BIN_EXE_rustyrar")]);
    let mut child = start_creation(tmp.path(), 40, shell);
    signal(&child, "-INT");
    let status = child.wait().unwrap();
    assert!(status.success() && tmp.path().join("t.tar.gz").is_file(), "{status}");
}
