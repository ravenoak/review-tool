//! Tests for the fixture builder: determinism, isolation from the host's git
//! configuration, and the name-status oracle.

// This test file runs git to inspect fixtures.
#![allow(clippy::disallowed_methods)]

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use review_testkit::{RepoBuilder, git_name_status, openable_scenarios};

const MARKER: &str = "LEAK_PROBE_";

fn two_commit_repo() -> (RepoBuilder, String, String) {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let first = repo.commit("first");
    repo.write("dir/b.txt", b"two\n");
    repo.write("a.txt", b"one\nmore\n");
    let second = repo.commit("second");
    (repo, first, second)
}

fn is_oid(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Plain `git` on a fixture, only to read it back. Reads no config that matters.
fn read(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn commits_are_deterministic() {
    let (_a, a1, a2) = two_commit_repo();
    let (_b, b1, b2) = two_commit_repo();
    assert!(is_oid(&a1) && is_oid(&a2), "not oids: {a1:?} {a2:?}");
    assert_ne!(a1, a2);
    assert_eq!(a1, b1);
    assert_eq!(a2, b2);
}

#[test]
fn commit_dates_advance_sixty_seconds() {
    let (repo, _, _) = two_commit_repo();
    let log = read(repo.path(), &["log", "--reverse", "--format=%ct %at"]);
    // 2026-01-01T00:00:00Z is 1767225600.
    assert_eq!(log, "1767225600 1767225600\n1767225660 1767225660\n");
}

/// Runs in a child process, see `global_config_does_not_leak`. It builds a
/// commit while the child's environment points git at a poisoned config.
#[test]
#[ignore = "run only by global_config_does_not_leak, as a child process"]
fn leak_probe() {
    // Control: an unscrubbed git reads the poisoned global config.
    let control = Command::new("git")
        .args(["config", "--global", "--get", "user.name"])
        .output()
        .unwrap();
    println!(
        "{MARKER}CONTROL={}",
        String::from_utf8_lossy(&control.stdout).trim()
    );
    let mut repo = RepoBuilder::new();
    repo.write("f.txt", b"x\n");
    repo.commit("probe");
    let author = repo.git(&["log", "-1", "--format=%an <%ae> %cn <%ce>"]);
    println!("{MARKER}AUTHOR={}", author.trim());
}

#[test]
fn global_config_does_not_leak() {
    let dir = tempfile::tempdir().unwrap();
    let poisoned = dir.path().join("gitconfig");
    std::fs::write(
        &poisoned,
        "[user]\n\tname = Leak\n\temail = leak@example.invalid\n",
    )
    .unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "leak_probe", "--ignored", "--nocapture"])
        .env("GIT_CONFIG_GLOBAL", &poisoned)
        .env("GIT_AUTHOR_NAME", "Leak")
        .env("GIT_COMMITTER_NAME", "Leak")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "probe failed: {out:?}");
    let marker = |key: &str| {
        stdout
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{MARKER}{key}=")))
            .unwrap_or_else(|| panic!("no {key} marker in: {stdout}"))
            .to_owned()
    };
    assert_eq!(
        marker("CONTROL"),
        "Leak",
        "the poisoned config did not reach the probe"
    );
    assert_eq!(
        marker("AUTHOR"),
        "Fixture Author <fixture@example.invalid> Fixture Author <fixture@example.invalid>"
    );
}

#[test]
fn name_status_oracle_has_no_renames() {
    let mut repo = RepoBuilder::new();
    repo.write("old", b"same content\nin both\nplaces\n");
    repo.commit("base");
    repo.remove("old");
    repo.write("new", b"same content\nin both\nplaces\n");
    repo.commit("head");
    assert_eq!(
        git_name_status(repo.path(), "HEAD~1", "HEAD"),
        ["A\tnew", "D\told"]
    );
}

#[test]
fn symlink_and_chmod_x_are_recorded() {
    let mut repo = RepoBuilder::new();
    repo.write("run.sh", b"#!/bin/sh\n");
    repo.chmod_x("run.sh");
    repo.symlink("link", "run.sh");
    repo.commit("modes");
    let tree = read(repo.path(), &["ls-tree", "HEAD"]);
    assert!(tree.contains("100755 blob"), "{tree}");
    assert!(tree.contains("120000 blob"), "{tree}");
}

#[test]
fn branch_and_checkout_move_head() {
    let mut repo = RepoBuilder::new();
    repo.write("a", b"1\n");
    let base = repo.commit("base");
    repo.branch("topic");
    repo.checkout("topic");
    repo.write("a", b"2\n");
    let topic = repo.commit("topic");
    repo.checkout("main");
    assert_eq!(read(repo.path(), &["rev-parse", "HEAD"]).trim(), base);
    assert_eq!(read(repo.path(), &["rev-parse", "topic"]).trim(), topic);
}

#[test]
fn registry_is_well_formed() {
    let mut names = HashSet::new();
    for (name, mut scenario) in openable_scenarios() {
        assert!(names.insert(name), "duplicate scenario name {name}");
        for rev in [scenario.base.clone(), scenario.head.clone()] {
            // Resolves to a commit in the scenario's repo.
            let spec = format!("{rev}^{{commit}}");
            let oid = scenario.repo.git(&["rev-parse", &spec]);
            assert!(is_oid(oid.trim()), "{name}: {rev} does not resolve");
        }
    }
}
