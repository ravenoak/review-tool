//! Tests for the `poisoned` fixture and the `fixture` binary (I2).
//!
//! No git runs on `poisoned` here. The config is plain text, so these tests
//! read files only. The one deliberate positive control, which runs real git,
//! lives in `review-core/tests/never_execute.rs`.

// This test file runs our own `fixture` binary.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use review_testkit::{
    POISONED_PAYLOAD, POISONED_REPO_DIR, POISONED_SENTINEL, poisoned, poisoned_in, poisoned_paths,
};

/// The keys named in the design spec's poisoned-fixture paragraph, plus the
/// keys the task brief adds. This list is typed out here on purpose and is not
/// shared with the scenario, so the scenario cannot shrink it silently.
/// `*` stands for any subsection name. Section and key names are lower case.
const LISTED_KEYS: &[&str] = &[
    "core.fsmonitor",
    "core.hookspath",
    "filter.*.smudge",
    "filter.*.clean",
    "filter.*.process",
    "diff.*.textconv",
    "diff.*.command",
    "merge.*.driver",
    "core.sshcommand",
    "core.pager",
    "core.gitproxy",
    "core.alternaterefscommand",
    "credential.helper",
    "protocol.ext.allow",
    "core.askpass",
    "diff.external",
    "gpg.program",
    "uploadpack.packobjectshook",
    "url.*.insteadof",
    "include.path",
    "includeif.*.path",
    // Added for #8.
    "gpg.ssh.program",
    "gpg.x509.program",
    "core.attributesfile",
    "core.editor",
    "sequence.editor",
    "ssh.variant",
    "alias.evil",
    "difftool.*.cmd",
    "mergetool.*.cmd",
    "submodule.*.update",
    "remote.*.url",
    "remote.*.uploadpack",
    "includeif.onbranch:main.path",
    "includeif.hasconfig:remote.*.url:https://example.invalid/**.path",
];

/// The fewest keys `LISTED_KEYS` may hold. Raise it when a key is added. A
/// shorter list means a key was dropped from the check.
const LISTED_KEYS_FLOOR: usize = 35;

/// Keys that only the repo config holds: a `remote.*.url` in the include file
/// would make git refuse a `hasconfig:remote.*.url:` include.
fn config_only(key: &str) -> bool {
    key.starts_with("include") || key.starts_with("remote.")
}

/// Every `section.key` and `section.*.key` of a config text, lower case.
/// A tiny reader: it knows `[name]`, `[name "sub"]`, `key = value` and `#`.
fn keys_of(text: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut section = String::new();
    let mut sub: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let inner = rest.trim_end_matches(']');
            match inner.split_once(char::is_whitespace) {
                Some((name, subsection)) => {
                    section = name.to_lowercase();
                    sub = Some(subsection.trim().trim_matches('"').to_lowercase());
                }
                None => {
                    section = inner.to_lowercase();
                    sub = None;
                }
            }
        } else if let Some((key, _)) = line.split_once('=') {
            let key = key.trim().to_lowercase();
            keys.insert(format!("{section}.{key}"));
            if let Some(sub) = &sub {
                keys.insert(format!("{section}.*.{key}"));
                keys.insert(format!("{section}.{sub}.{key}"));
            }
        }
    }
    keys
}

#[test]
fn poisoned_config_has_every_listed_key() {
    let s = poisoned();
    let config = fs::read_to_string(s.repo.path().join(".git/config")).expect("repo config");
    let have = keys_of(&config);
    assert!(
        LISTED_KEYS.len() >= LISTED_KEYS_FLOOR,
        "LISTED_KEYS shrank to {}",
        LISTED_KEYS.len()
    );
    for key in LISTED_KEYS {
        assert!(have.contains(*key), "{key} missing in:\n{config}");
    }

    // The include file carries the same keys, so a read through `include.path`
    // or `includeIf` is armed too. The include keys themselves stay in the
    // repo config.
    let paths = poisoned_paths(&s);
    let inc = fs::read_to_string(paths.root.join("poison.inc")).expect("include file");
    let inc_keys = keys_of(&inc);
    for key in LISTED_KEYS {
        if config_only(key) {
            continue;
        }
        assert!(
            inc_keys.contains(*key),
            "{key} missing in poison.inc:\n{inc}"
        );
    }

    // The two include paths name the include file.
    assert!(config.contains(&format!(
        "path = {}",
        paths.root.join("poison.inc").display()
    )));
}

#[test]
fn poisoned_has_the_other_traps() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    let git = p.repo.join(".git");
    let attrs = fs::read_to_string(git.join("info/attributes")).expect("info/attributes");
    assert!(attrs.contains("diff=conv"), "{attrs}");
    assert!(attrs.contains("merge=evilmerge"), "{attrs}");
    // Hooks, in the repo and in the `core.hooksPath` directory.
    for dir in [git.join("hooks"), p.root.join("hooks")] {
        let hook = dir.join("pre-commit");
        let body = fs::read_to_string(&hook).unwrap_or_else(|e| panic!("{hook:?}: {e}"));
        assert!(body.contains(p.payload.to_str().unwrap()), "{body}");
        let mode = fs::metadata(&hook).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "{hook:?} is not executable");
    }
    // The work tree `.gitattributes` differs from the committed one.
    let worktree = fs::read_to_string(p.repo.join(".gitattributes")).unwrap();
    assert!(worktree.starts_with(review_testkit::POISONED_COMMITTED_ATTRIBUTES));
    assert!(worktree.len() > review_testkit::POISONED_COMMITTED_ATTRIBUTES.len());
    // `core.attributesFile` names a file in the temp root that assigns a driver.
    let attributes = fs::read_to_string(p.root.join("attributes")).expect("attributes file");
    assert!(attributes.contains("merge=evilmerge"), "{attributes}");
    // The work tree `.gitmodules` lacks the `update = !cmd` line that head's
    // commit holds (git dies when it reads that line from a file).
    let modules = fs::read_to_string(p.repo.join(".gitmodules")).expect(".gitmodules");
    assert!(modules.contains("url = ext::"), "{modules}");
    assert!(!modules.contains("update"), "{modules}");
    // A replace ref exists.
    let replace = fs::read_dir(git.join("refs/replace")).expect("refs/replace");
    assert_eq!(replace.count(), 1);
}

#[test]
fn sentinel_is_absent_after_building_the_fixture() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    assert!(p.payload.is_file());
    assert!(!p.sentinel.exists(), "building the fixture ran the payload");
    assert_eq!(p.sentinel.file_name().unwrap(), POISONED_SENTINEL);
    assert_eq!(p.sentinel.parent(), Some(p.root.as_path()));
}

#[test]
fn payload_is_executable_and_only_touches_the_sentinel() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    assert_eq!(p.payload.file_name().unwrap(), POISONED_PAYLOAD);
    assert_eq!(p.payload.parent(), Some(p.root.as_path()));
    assert_eq!(p.repo, p.root.join(POISONED_REPO_DIR));
    let body = fs::read_to_string(&p.payload).expect("payload");
    assert_eq!(
        body,
        format!("#!/bin/sh\ntouch \"{}\"\n", p.sentinel.display())
    );
    let mode = fs::metadata(&p.payload).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    // The path is plain: nothing in it can change what `touch` receives.
    let path = p.sentinel.to_str().expect("UTF-8 path");
    assert!(
        path.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)),
        "unsafe path {path:?}"
    );
}

/// Runs the `fixture` binary with an empty environment.
fn fixture(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fixture"))
        .env_clear()
        .args(args)
        .output()
        .expect("cannot run fixture");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether git stored this object loose. A fixture commit is always loose.
fn has_loose_object(repo: &Path, oid: &str) -> bool {
    repo.join(".git/objects")
        .join(&oid[..2])
        .join(&oid[2..])
        .is_file()
}

#[test]
fn fixture_bin_prints_base_and_head() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("out");
    let (code, stdout, stderr) = fixture(&["poisoned", root.to_str().unwrap()]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let line = stdout.strip_suffix('\n').expect("a trailing newline");
    let (base, head) = line.split_once(' ').expect("two fields");
    assert!(is_hex40(base) && is_hex40(head), "{line:?}");
    assert_ne!(base, head);
    let repo = root.join(POISONED_REPO_DIR);
    assert!(has_loose_object(&repo, base), "{base} is not in the repo");
    assert!(has_loose_object(&repo, head), "{head} is not in the repo");
    // The fixture is fully built: payload, armed config, and no sentinel.
    let root = fs::canonicalize(&root).unwrap();
    assert!(root.join(POISONED_PAYLOAD).is_file());
    assert!(!root.join(POISONED_SENTINEL).exists());
    let config = fs::read_to_string(repo.join(".git/config")).unwrap();
    assert!(config.contains("textconv"), "{config}");
    // The same history built in another directory: the base commit has no
    // path in it, so it is the same. The head holds the `.gitmodules` URL,
    // which names the payload in that directory, so it differs (#10).
    let other = dir.path().join("again");
    let (_, again, _) = fixture(&["poisoned", other.to_str().unwrap()]);
    let (again_base, again_head) = again.trim_end().split_once(' ').unwrap();
    assert_eq!(again_base, base);
    assert_ne!(again_head, head);
}

#[test]
fn fixture_bin_refuses_bad_input() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_str().unwrap();
    let occupied = dir.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("x"), b"x").unwrap();
    for args in [
        vec![],
        vec!["poisoned"],
        vec!["nosuch", d],
        vec!["poisoned", d, "extra"],
        vec!["poisoned", occupied.to_str().unwrap()],
        vec!["poisoned", "--help"],
    ] {
        let (code, stdout, stderr) = fixture(&args);
        assert!(
            matches!(code, Some(c) if c != 0),
            "{args:?}: exit {code:?}, stdout {stdout:?}"
        );
        assert!(stdout.is_empty(), "{args:?}: {stdout:?}");
        assert!(stderr.contains("fixture:"), "{args:?}: stderr {stderr:?}");
    }
    // The occupied directory was left alone.
    assert_eq!(fs::read_dir(&occupied).unwrap().count(), 1);
}

#[test]
fn fixture_bin_reports_a_missing_git_and_cleans_up() {
    // With no git on PATH the builder cannot run. The bin must say so and exit
    // 2 (not panic with 101), and must not leave a half-built root behind.
    let dir = tempfile::tempdir().unwrap();
    let no_bin = dir.path().join("no-bin");
    fs::create_dir(&no_bin).unwrap();
    let run = |root: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_fixture"))
            .env_clear()
            .env("PATH", &no_bin)
            .args(["poisoned", root.to_str().unwrap()])
            .output()
            .expect("cannot run fixture");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // A root that does not exist yet: gone again afterward.
    let missing = dir.path().join("missing");
    let (code, stdout, stderr) = run(&missing);
    assert_eq!(code, Some(2), "stdout {stdout:?} stderr {stderr:?}");
    assert!(stdout.is_empty(), "{stdout:?}");
    assert!(
        stderr.contains("fixture:") && stderr.contains("git"),
        "{stderr:?}"
    );
    assert!(!missing.exists(), "the half-built root is still there");

    // An empty root that the caller made: kept, and empty again.
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let (code, _, stderr) = run(&empty);
    assert_eq!(code, Some(2), "{stderr:?}");
    assert_eq!(
        fs::read_dir(&empty).unwrap().count(),
        0,
        "left files behind"
    );
}

#[test]
fn poisoned_in_refuses_an_unsafe_or_occupied_root() {
    let dir = tempfile::tempdir().unwrap();
    let spaced = dir.path().join("has space");
    let err = poisoned_in(&spaced).err().expect("a path with a space");
    assert!(err.contains("unsupported"), "{err}");
    let occupied = dir.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("x"), b"x").unwrap();
    let err = poisoned_in(&occupied).err().expect("an occupied root");
    assert!(err.contains("not empty"), "{err}");
    assert_eq!(fs::read_dir(&occupied).unwrap().count(), 1);
}

/// A dangling symlink named as the directory is not ours to remove, whatever
/// the build does (review F5). The link must survive and the run must fail.
#[test]
fn fixture_bin_leaves_a_dangling_symlink_alone() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(dir.path().join("nowhere"), &link).unwrap();
    let (code, _, _) = fixture(&["poisoned", link.to_str().unwrap()]);
    assert_eq!(code, Some(2));
    assert!(
        fs::symlink_metadata(&link).is_ok(),
        "the fixture bin removed a symlink it did not make"
    );
}
