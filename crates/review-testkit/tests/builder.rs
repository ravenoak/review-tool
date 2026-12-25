//! Tests for the fixture builder: determinism, isolation from the host's git
//! configuration, and the name-status oracle.

// This test file runs git to inspect fixtures.
#![allow(clippy::disallowed_methods)]

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use review_testkit::{
    RepoBuilder, TRAP_SENTINEL, config_trap, git_changed_paths, git_name_status,
    git_safe_scenarios, lying_commit_graph, openable_scenarios, reftable, sha256, shallow,
    trap_scenario_names, with_alternates, with_grafts,
};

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
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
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
    let oid = repo.commit("probe");
    println!("{MARKER}OID={oid}");
    let author = repo.git(&["log", "-1", "--format=%an <%ae> %cn <%ce>"]);
    println!("{MARKER}AUTHOR={}", author.trim());
}

#[test]
fn global_config_does_not_leak() {
    let dir = tempfile::tempdir().unwrap();
    // A failing pre-commit hook, reachable only through the poisoned config.
    let hooks = dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let poisoned = dir.path().join("gitconfig");
    std::fs::write(
        &poisoned,
        format!(
            "[user]\n\tname = Leak\n\temail = leak@example.invalid\n\
             [core]\n\thooksPath = {}\n\tautocrlf = true\n\
             [commit]\n\tgpgsign = true\n",
            hooks.display()
        ),
    )
    .unwrap();
    // The same commit built in this process, with a clean environment.
    let mut expected = RepoBuilder::new();
    expected.write("f.txt", b"x\n");
    let expected_oid = expected.commit("probe");

    // Variables that only `env_clear` removes: GIT_DIR points nowhere, and
    // GIT_CONFIG_COUNT injects a setting that changes the commit object.
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "leak_probe", "--ignored", "--nocapture"])
        .env("GIT_CONFIG_GLOBAL", &poisoned)
        .env("GIT_AUTHOR_NAME", "Leak")
        .env("GIT_COMMITTER_NAME", "Leak")
        .env("GIT_DIR", "/nonexistent")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "i18n.commitEncoding")
        .env("GIT_CONFIG_VALUE_0", "ISO-8859-1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "probe failed: {out:?}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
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
    let oid = marker("OID");
    assert!(is_oid(&oid), "not an oid: {oid:?}");
    assert_eq!(oid, expected_oid, "the host environment changed the commit");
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
    // No git calls here (R17): trap fixtures must not be touched after their
    // config write.
    let mut names = HashSet::new();
    for (name, scenario) in openable_scenarios() {
        assert!(!name.is_empty(), "empty scenario name");
        assert!(names.insert(name), "duplicate scenario name {name}");
        assert!(is_oid(&scenario.base), "{name}: base {:?}", scenario.base);
        assert!(is_oid(&scenario.head), "{name}: head {:?}", scenario.head);
    }
}

/// Every openable scenario is a trap or git-safe, and no scenario is both.
/// The error says what to do about a name that is neither.
fn check_classified(openable: &[&str], safe: &[&str], traps: &[&str]) -> Result<(), String> {
    for name in safe {
        if !openable.contains(name) {
            return Err(format!(
                "{name} is in git_safe_scenarios but not in openable_scenarios"
            ));
        }
        if traps.contains(name) {
            return Err(format!(
                "{name} is a trap (trap_scenario_names) and must not be in git_safe_scenarios"
            ));
        }
    }
    for name in traps {
        if !openable.contains(name) {
            return Err(format!(
                "{name} is in trap_scenario_names but not in openable_scenarios"
            ));
        }
    }
    for name in openable {
        if !safe.contains(name) && !traps.contains(name) {
            return Err(format!(
                "{name} is in neither list: add it to git_safe_scenarios, or to \
                 trap_scenario_names if it runs a program or git cannot be trusted on it"
            ));
        }
    }
    Ok(())
}

#[test]
fn git_safe_list_is_a_checked_allowlist() {
    // No git calls here (R17): names only. Every entry is openable and none is
    // a trap. Every openable scenario is a trap or listed as git-safe, so a new
    // benign scenario is not silently skipped by the oracle tests, and a new
    // trap is not silently covered by git.
    let openable: Vec<&str> = openable_scenarios().iter().map(|(n, _)| *n).collect();
    let safe: Vec<&str> = git_safe_scenarios().iter().map(|(n, _)| *n).collect();
    let unique: HashSet<&str> = safe.iter().copied().collect();
    assert_eq!(safe.len(), unique.len(), "duplicate names: {safe:?}");
    if let Err(message) = check_classified(&openable, &safe, trap_scenario_names()) {
        panic!("{message}");
    }
}

#[test]
fn an_unclassified_scenario_is_refused_with_advice() {
    let err = check_classified(&["old", "new_one"], &["old"], &[]).unwrap_err();
    assert!(err.contains("new_one"), "{err}");
    assert!(err.contains("add it to git_safe_scenarios"), "{err}");
    assert!(
        err.contains("trap_scenario_names if it runs a program"),
        "{err}"
    );
    // A trap listed as safe, and a name that is not openable, are refused too.
    let err = check_classified(&["t"], &["t"], &["t"]).unwrap_err();
    assert!(err.contains("must not be in git_safe_scenarios"), "{err}");
    let err = check_classified(&["a"], &["a"], &["ghost"]).unwrap_err();
    assert!(err.contains("ghost"), "{err}");
    assert!(check_classified(&["a", "t"], &["a"], &["t"]).is_ok());
}

#[test]
fn trap_names_are_the_known_traps() {
    // The traps by name: a config that runs a program, the never-execute
    // fixture, and four trees no git client writes (R34 added the other three: their
    // trees differ, so that the diff reaches the lying entries).
    let mut traps = trap_scenario_names().to_vec();
    traps.sort_unstable();
    assert_eq!(
        traps,
        [
            "config_trap",
            "hostile_dir_modes",
            "hostile_tree",
            "hostile_tree_diff",
            "hostile_tree_swap",
            "poisoned"
        ]
    );
}

#[test]
fn poisoned_is_not_git_safe() {
    // No git calls here (R17): names only. `poisoned` must be openable, so the
    // engine is tested on it, and must never be listed as git-safe, so no test
    // loop runs git on it. The one deliberate git run is the positive control
    // in review-core/tests/never_execute.rs.
    let openable: Vec<&str> = openable_scenarios().iter().map(|(n, _)| *n).collect();
    let safe: Vec<&str> = git_safe_scenarios().iter().map(|(n, _)| *n).collect();
    assert!(openable.contains(&"poisoned"), "poisoned is not registered");
    assert!(!safe.contains(&"poisoned"), "poisoned must not be git-safe");
    // The second new scenario is benign and listed on both.
    assert!(openable.contains(&"attributes_in_head"));
    assert!(safe.contains(&"attributes_in_head"));
}

#[test]
fn sha256_init_gives_64_hex_oids() {
    let mut repo = RepoBuilder::new_with_init(&["--object-format=sha256"]);
    repo.write("a", b"1\n");
    let oid = repo.commit("sha256");
    assert_eq!(oid.len(), 64, "{oid:?}");
    assert!(is_oid(&oid));
}

#[test]
fn changed_paths_are_raw_bytes() {
    let mut repo = RepoBuilder::new();
    repo.write("plain", b"1\n");
    let base = repo.commit("base");
    repo.write("a\nb", b"2\n");
    repo.write("esc\x1bn", b"3\n");
    repo.git(&["add", "--all"]);
    // A name that is not UTF-8 cannot be created on macOS, so add it to the
    // index directly, then commit the tree without `git add --all`.
    repo.write("seed", b"4\n");
    let blob = repo.git(&["hash-object", "-w", "seed"]).trim().to_owned();
    repo.remove("seed");
    let bad = OsStr::from_bytes(b"bad\xffn");
    let cacheinfo = format!("100644,{blob},");
    let mut spec = cacheinfo.into_bytes();
    spec.extend_from_slice(bad.as_bytes());
    repo.git(&[
        OsStr::new("update-index"),
        OsStr::new("--add"),
        OsStr::new("--cacheinfo"),
        OsStr::from_bytes(&spec),
    ]);
    let tree = repo.git(&["write-tree"]).trim().to_owned();
    let head = repo
        .git(&["commit-tree", &tree, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    let paths = git_changed_paths(repo.path(), &base, &head);
    let expected: BTreeSet<Vec<u8>> =
        [b"a\nb".to_vec(), b"esc\x1bn".to_vec(), b"bad\xffn".to_vec()].into();
    assert_eq!(paths, expected);
}

#[test]
fn init_uses_no_host_template() {
    let repo = RepoBuilder::new();
    assert!(!repo.path().join(".git/hooks").exists());
    assert!(!repo.path().join(".git/info/exclude").exists());
}

#[test]
fn unicode_names_are_not_normalized() {
    // macOS git precomposes names (NFD to NFC) unless told not to.
    let nfd = "e\u{301}.txt";
    let mut repo = RepoBuilder::new();
    repo.write(nfd, b"1\n");
    repo.commit("nfd");
    let out = repo.git(&["ls-tree", "-z", "--name-only", "HEAD"]);
    assert_eq!(out.trim_end_matches('\0'), nfd);
}

#[test]
#[should_panic(expected = "not UTF-8")]
fn git_output_that_is_not_utf8_is_refused() {
    // The builder returns git's output as text. A byte that is not UTF-8 must
    // stop the test with a message, not turn into U+FFFD without a word.
    let mut repo = RepoBuilder::new();
    repo.write("latin.txt", b"caf\xe9\n");
    repo.commit("latin");
    repo.git(&["cat-file", "-p", "HEAD:latin.txt"]);
}

#[test]
fn trap_fixture_is_armed_and_unrun() {
    // No git call on a trap fixture after its build (R11, R17): plain reads only.
    let scenario = config_trap();
    let dir = scenario.repo.path();
    let config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
    for needle in [
        "fsmonitor = ",
        "hooksPath = ",
        "editor = ",
        "textconv = ",
        "smudge = ",
        "name = Trap Name",
        "[include]",
    ] {
        assert!(config.contains(needle), "{needle:?} missing in:\n{config}");
    }
    let mode = std::fs::metadata(dir.join("trap.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "the trap script is not executable");
    assert!(
        !dir.join(TRAP_SENTINEL).exists(),
        "building the trap ran it"
    );
}

#[test]
fn refused_and_format_scenarios_are_built() {
    let alt = with_alternates();
    assert!(
        alt.repo
            .path()
            .join(".git/objects/info/alternates")
            .is_file()
    );

    let shallow = shallow();
    assert!(shallow.repo.path().join(".git/shallow").is_file());
    assert_eq!(shallow.base, shallow.head);

    let sha = sha256();
    assert_eq!(sha.head.len(), 64);
    assert_eq!(sha.repo.git(&["rev-parse", "HEAD"]).trim(), sha.head);

    let reft = reftable();
    assert!(reft.repo.path().join(".git/reftable").is_dir());
    assert_eq!(reft.repo.git(&["rev-parse", "HEAD"]).trim(), reft.head);
}

#[test]
fn grafts_and_commit_graph_scenarios_are_built() {
    let grafts = with_grafts();
    assert!(grafts.repo.path().join(".git/info/grafts").is_file());

    let lying = lying_commit_graph();
    let graph = std::fs::read(lying.repo.path().join(".git/objects/info/commit-graph")).unwrap();
    assert_eq!(&graph[..4], b"CGPH");
}

#[test]
fn name_status_ignores_replace_refs_like_changed_paths() {
    // Both oracles run on registry scenarios, `replace_ref` among them, and
    // must answer from the real objects. Here a replace ref swaps head's
    // commit for base's, so a diff that honours it lists nothing. (A replaced
    // blob would not show in a name-only diff, so the commit is replaced.)
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("a.txt", b"two\n");
    let head = repo.commit("head");
    repo.git(&["replace", &head, &base]);
    // The control: git itself follows the ref and sees no change.
    assert_eq!(repo.git(&["diff", "--name-only", &base, &head]), "");
    assert_eq!(
        git_name_status(repo.path(), &base, &head),
        ["M\ta.txt".to_owned()]
    );
    let expected: BTreeSet<Vec<u8>> = [b"a.txt".to_vec()].into();
    assert_eq!(git_changed_paths(repo.path(), &base, &head), expected);
}
