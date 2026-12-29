#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

/// git with a fixed identity and dates so commits are reproducible.
pub fn git(cwd: &Path, args: &[&str], date: u64) -> String {
    let stamp = format!("{} +0700", if date == 0 { 1_600_000_000 } else { date });
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "Test Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.com")
        .env("GIT_COMMITTER_NAME", "Test Committer")
        .env("GIT_COMMITTER_EMAIL", "committer@example.com")
        .env("GIT_AUTHOR_DATE", &stamp)
        .env("GIT_COMMITTER_DATE", &stamp)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn write(cwd: &Path, file: &str, content: &str) {
    std::fs::write(cwd.join(file), content).unwrap();
}

pub fn commit(cwd: &Path, file: &str, content: &str, message: &str, date: u64) {
    write(cwd, file, content);
    git(cwd, &["add", file], date);
    git(cwd, &["commit", "-q", "--allow-empty-message", "--cleanup=verbatim", "-m", message], date);
}

pub fn init(cwd: &Path) {
    git(cwd, &["init", "-q", "-b", "main"], 0);
    git(cwd, &["config", "user.name", "Local User"], 0);
    git(cwd, &["config", "user.email", "local@example.com"], 0);
    git(cwd, &["config", "commit.gpgsign", "false"], 0);
    git(cwd, &["config", "tag.gpgsign", "false"], 0);
}

