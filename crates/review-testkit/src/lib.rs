//! Dev-only fixture builder: synthetic git repositories for tests.
//!
//! Every git call here runs with a scrubbed environment, so the host's git
//! configuration, identity and hooks cannot change a fixture. The same inputs
//! give the same commit ids on every machine. One exception: the head commit of
//! `poisoned` holds the absolute path of its build directory in `.gitmodules`
//! (#10), because the trap must fire from any working directory.

// This crate builds fixtures by running git. No other crate may do that.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod corpus;
mod deadline;
mod scenarios;
pub mod schema_check;

pub use deadline::with_timeout;

pub use scenarios::{
    BAD_CONFIG_CODES, BASIC_HEAD_BYTES, BASIC_PATH, BIDI_PATH, CONFIG_AT_BASE, CONFIG_AT_FORK,
    CONFIG_AT_HEAD, CONFIG_MOVED_ON_BASE, CONFIG_PATH, EMPTY_BLOB_OID, Ent, GITLINK_OID,
    GOVERNANCE_CONFIG_AT_BASE, GOVERNANCE_CONFIG_AT_HEAD, HOSTILE_CONFIG_PATH, HOSTILE_DIR_ENTRY,
    HOSTILE_FILE_ENTRY, LOCKFILE_UNPROVABLE_CAP, LYING_DIR_PATH, LYING_FILE_PATH,
    LYING_MOVED_INNER, LYING_MOVED_PATH, LYING_RULES_CONFIG, Lie, MARKER_ATTRIBUTES, ODD_DIR_ADDED,
    ODD_DIR_DELETED, ODD_DIR_MODIFIED, PARENT_CONFIG, POISONED_COMMITTED_ATTRIBUTES,
    POISONED_PAYLOAD, POISONED_REPO_DIR, POISONED_SENTINEL, PoisonedPaths, RAISING_CONFIG,
    REPLACE_ORIGINAL, REPLACE_PATH, Repeat, SIBLINGS_CHANGED, SIBLINGS_DIR, Shared, TRAP_SENTINEL,
    TRUNK_CONFIG, TreeEnt, UNION_CONFIG_AT_BASE, UNION_CONFIG_AT_FORK, UNION_CONFIG_AT_TRUNK,
    WIDE_CHANGED, WIDE_DIR, annotated_tag, attributes_in_base, attributes_in_head, bad_config,
    bad_config_bytes, bare, basename_and_limit, bidi, bidi_added_line, bidi_variant,
    binary_modified, cohorts, config_gitlink_parent, config_in_base, config_in_head_only,
    config_moved_after_fork, config_only_in_head, config_symlink, config_symlinked_parent,
    config_trap, corrupt_base, corrupt_rules, deep_chain, deep_chains, deleted, dir_file_swap,
    directory_rename, distinct_garbage_rules, diverged, duplicate_names, duplicate_siblings,
    empty_file_added, empty_file_renamed, eq_classes, exact_lock_renames,
    exact_renames_into_lock_names, file_to_symlink, generated_markers,
    governance_and_config_change, hostile_config_at_explicit_base, hostile_config_at_merge_base,
    hostile_config_entry, hostile_config_parent, hostile_dir_modes, hostile_tree,
    hostile_tree_diff, hostile_tree_swap, identical, large_blob, lfs_pointer, lock_binary_blob,
    lock_comment_blob, lock_pointer_blob, lockfile_and_generated, lockfile_baseline,
    lockfile_new_source, lockfile_unprovable, long_path, lying_commit_graph,
    lying_dir_modifications, lying_rules, lying_siblings, many_directories, many_renames,
    mechanical_group_with_deviant, mode_and_edit, mode_only, mode_spellings, moved_items, non_utf8,
    odd_modes, odd_paths, ordered_root, parse_reasons, poisoned, poisoned_in, poisoned_paths,
    raw_byte_path, reftable, rename_edit, rename_pure, replace_ref, rules_union, sha256, shallow,
    shared_blob_pair, shared_rules, shared_sibling_dirs, siblings_in_order, stack, submodule_added,
    symbols, symlink_added, test_links, test_links_py, test_links_py_lying_test,
    test_links_py_tests_dir, test_links_repeated_name, test_links_shared_dirs,
    test_links_tests_dir, test_links_wide_tests, tree_scenario, unrelated, unsorted_tree, uses,
    whitespace_changes, wide_directory, wide_siblings, with_alternates, with_grafts,
};
pub use scenarios::{
    HOSTILE_MARKDOWN_SIDE_CAP, HOSTILE_SIBLINGS, HOSTILE_WORDING_CLAUSES, WordingFile,
    clause_matches, governance_clauses, hostile_clause_matching, hostile_markdown, hostile_table,
    hostile_wording, many_paragraphs, one_long_paragraph, wording_changes, wording_changes_files,
};

const AUTHOR_NAME: &str = "Fixture Author";
const AUTHOR_EMAIL: &str = "fixture@example.invalid";
/// 2026-01-01T00:00:00Z as Unix seconds. Commit n gets this plus 60 n.
const EPOCH_START: u64 = 1_767_225_600;
const EPOCH_STEP: u64 = 60;

/// A git command with only `PATH` kept from the host environment. `tick` is
/// the number of commits made so far, which sets the fixed dates.
fn scrubbed_git(dir: &Path, tick: u64) -> Command {
    let date = format!("{} +0000", EPOCH_START + EPOCH_STEP * tick);
    let mut cmd = Command::new("git");
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", AUTHOR_NAME)
        .env("GIT_AUTHOR_EMAIL", AUTHOR_EMAIL)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_NAME", AUTHOR_NAME)
        .env("GIT_COMMITTER_EMAIL", AUTHOR_EMAIL)
        .env("GIT_COMMITTER_DATE", &date)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.precomposeUnicode=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .current_dir(dir);
    cmd
}

/// Runs `cmd` and returns stdout. Panics with stderr on failure: a fixture
/// that cannot be built is a test bug. Panics too if stdout is not UTF-8: the
/// result is text (oids, refs), and a path that is not UTF-8 must be read as
/// bytes (see `git_changed_paths`), not guessed at.
fn run<S: AsRef<OsStr>>(mut cmd: Command, args: &[S]) -> String {
    let out = cmd.args(args).output().expect("cannot run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args.iter().map(AsRef::as_ref).collect::<Vec<&OsStr>>(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap_or_else(|e| {
        panic!(
            "git {:?} printed output that is not UTF-8: {e}",
            args.iter().map(AsRef::as_ref).collect::<Vec<&OsStr>>()
        )
    })
}

/// A repository in a temporary directory, removed when the builder drops.
pub struct RepoBuilder {
    path: PathBuf,
    /// The temp directory that holds `path`, if this builder owns one.
    guard: Option<tempfile::TempDir>,
    commits: u64,
}

impl RepoBuilder {
    /// An empty repository on branch `main`.
    pub fn new() -> Self {
        Self::new_with_init(&[])
    }

    /// Like `new`, with extra arguments for `git init`, for example
    /// `--object-format=sha256`. The template directory is always empty, so a
    /// host template cannot change what is staged.
    pub fn new_with_init(init_args: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("cannot create a temp dir");
        Self::init(dir.path().to_path_buf(), Some(dir), init_args)
    }

    /// An empty repository at `path`, which is created if it is missing and is
    /// not removed on drop. For fixtures that must outlive the process, such
    /// as the `fixture` binary's.
    pub fn new_at(path: &Path) -> Self {
        fs::create_dir_all(path).expect("cannot create the repository directory");
        Self::init(path.to_path_buf(), None, &[])
    }

    fn init(path: PathBuf, guard: Option<tempfile::TempDir>, init_args: &[&str]) -> Self {
        let repo = Self {
            path,
            guard,
            commits: 0,
        };
        let mut args = vec!["init", "--quiet", "--template="];
        args.extend_from_slice(init_args);
        repo.git(&args);
        repo
    }

    /// Removes `dir` when this builder drops. For a fixture whose repository
    /// sits inside a larger temp root.
    pub fn keep(&mut self, dir: tempfile::TempDir) {
        assert!(self.guard.is_none(), "this builder already owns a temp dir");
        self.guard = Some(dir);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a file, creating parent directories. `rel` is relative to the
    /// repository root and may point into `.git`, for a raw config write.
    pub fn write(&mut self, rel: impl AsRef<Path>, bytes: &[u8]) {
        let path = self.target(rel.as_ref());
        fs::create_dir_all(path.parent().unwrap()).expect("cannot create directories");
        fs::write(path, bytes).expect("cannot write a file");
    }

    pub fn symlink(&mut self, rel: impl AsRef<Path>, target: &str) {
        let path = self.target(rel.as_ref());
        fs::create_dir_all(path.parent().unwrap()).expect("cannot create directories");
        symlink(target, path).expect("cannot create a symlink");
    }

    pub fn remove(&mut self, rel: impl AsRef<Path>) {
        fs::remove_file(self.target(rel.as_ref())).expect("cannot remove a file");
    }

    pub fn chmod_x(&mut self, rel: impl AsRef<Path>) {
        let path = self.target(rel.as_ref());
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("cannot chmod");
    }

    /// Runs git in the repository and returns stdout. It does not advance
    /// the commit clock: use `commit` for that.
    pub fn git<S: AsRef<OsStr>>(&self, args: &[S]) -> String {
        run(scrubbed_git(self.path(), self.commits), args)
    }

    /// Stages everything, commits (an empty commit is allowed) and returns
    /// the commit id in hex. Each commit is 60 seconds after the previous one.
    pub fn commit(&mut self, msg: &str) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--allow-empty", "-m", msg]);
        let oid = self.git(&["rev-parse", "HEAD"]).trim().to_owned();
        self.commits += 1;
        oid
    }

    /// Creates a branch at `HEAD` without switching to it.
    pub fn branch(&mut self, name: &str) {
        self.git(&["branch", name]);
    }

    pub fn checkout(&mut self, name: &str) {
        self.git(&["checkout", "--quiet", name]);
    }

    fn target(&self, rel: &Path) -> std::path::PathBuf {
        assert!(rel.is_relative(), "{rel:?} is not relative");
        self.path().join(rel)
    }
}

impl Default for RepoBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// A repository plus the two revisions a test compares.
pub struct Scenario {
    pub repo: RepoBuilder,
    pub base: String,
    pub head: String,
}

/// Every scenario that `Repo::open` accepts, by name. Each task that adds an
/// openable scenario appends it here. Oracle tests skip the name "poisoned".
///
/// The list holds scenarios whose repository data lies to git on purpose:
/// `lying_commit_graph` has a commit-graph that disagrees with the commits,
/// and `replace_ref` and `poisoned` carry replace refs. Any system git call on
/// a registry scenario must pass `-c core.commitGraph=false` and
/// `--no-replace-objects`, as `git_changed_paths` and `git_name_status` do. A
/// `merge-base`, a three-dot diff or a `rev-list` reads the commit-graph, and
/// without the flag it answers from the lie. Only run git on the
/// `git_safe_scenarios` subset, never on a trap.
pub fn openable_scenarios() -> Vec<(&'static str, Scenario)> {
    vec![
        ("config_trap", config_trap()),
        ("replace_ref", replace_ref()),
        ("annotated_tag", annotated_tag()),
        ("bare", bare()),
        ("diverged", diverged()),
        ("lying_commit_graph", lying_commit_graph()),
        ("unrelated", unrelated()),
        ("rename_pure", rename_pure()),
        ("rename_edit", rename_edit()),
        ("mode_only", mode_only()),
        ("mode_and_edit", mode_and_edit()),
        ("empty_file_added", empty_file_added()),
        ("symlink_added", symlink_added()),
        ("file_to_symlink", file_to_symlink()),
        ("submodule_added", submodule_added()),
        ("deleted", deleted()),
        ("binary_modified", binary_modified()),
        ("many_renames", many_renames()),
        ("directory_rename", directory_rename()),
        ("dir_file_swap", dir_file_swap()),
        ("raw_byte_path", raw_byte_path()),
        ("attributes_in_base", attributes_in_base()),
        ("empty_file_renamed", empty_file_renamed()),
        ("basename_and_limit", basename_and_limit()),
        ("non_utf8", non_utf8()),
        ("lfs_pointer", lfs_pointer()),
        ("large_blob", large_blob()),
        ("config_in_base", config_in_base()),
        ("config_only_in_head", config_only_in_head()),
        ("stack", stack()),
        ("bidi", bidi()),
        ("odd_paths", odd_paths()),
        ("identical", identical()),
        ("config_symlinked_parent", config_symlinked_parent()),
        ("config_gitlink_parent", config_gitlink_parent()),
        ("config_moved_after_fork", config_moved_after_fork()),
        ("hostile_tree", hostile_tree()),
        ("hostile_tree_diff", hostile_tree_diff()),
        ("hostile_tree_swap", hostile_tree_swap()),
        ("hostile_dir_modes", hostile_dir_modes()),
        ("odd_modes", odd_modes()),
        ("eq_classes", eq_classes()),
        ("poisoned", poisoned()),
        ("attributes_in_head", attributes_in_head()),
        (
            "governance_and_config_change",
            governance_and_config_change(),
        ),
        ("rules_union", rules_union()),
        ("config_in_head_only", config_in_head_only()),
        ("config_symlink", config_symlink()),
        ("bad_config_parse_error", bad_config("parse_error")),
        ("bad_config_unknown_version", bad_config("unknown_version")),
        ("bad_config_unknown_key", bad_config("unknown_key")),
        ("bad_config_invalid_glob", bad_config("invalid_glob")),
        ("bad_config_negated_glob", bad_config("negated_glob")),
        ("bad_config_too_many_globs", bad_config("too_many_globs")),
        ("bidi_added_line", bidi_added_line()),
        ("lockfile_new_source", lockfile_new_source()),
        ("generated_markers", generated_markers()),
        ("lockfile_unprovable", lockfile_unprovable()),
        ("lockfile_baseline", lockfile_baseline()),
        ("whitespace_changes", whitespace_changes()),
        ("lockfile_and_generated", lockfile_and_generated()),
        (
            "mechanical_group_with_deviant",
            mechanical_group_with_deviant(),
        ),
        ("parse_reasons", parse_reasons()),
        ("moved_items", moved_items()),
        ("symbols", symbols()),
        ("uses", uses()),
        ("test_links", test_links()),
        ("test_links_py", test_links_py()),
        ("cohorts", cohorts()),
        ("governance_clauses", governance_clauses()),
        ("hostile_markdown", hostile_markdown()),
        ("clause_matches", clause_matches()),
        ("hostile_clause_matching", hostile_clause_matching()),
        ("wording_changes", wording_changes()),
        ("hostile_wording", hostile_wording()),
    ]
}

/// Scenarios whose repository config or objects can run a program, or that git
/// may misread, by name. A scenario in `openable_scenarios` is either here or
/// in `git_safe_scenarios`, and never in both. Add a scenario here if it runs
/// a program or git cannot be trusted on it; otherwise add it to
/// `git_safe_scenarios`.
pub fn trap_scenario_names() -> &'static [&'static str] {
    &[
        "config_trap",
        // A tree no git client writes: git may refuse or misread it.
        "hostile_tree",
        // The same kind of tree, with a diff that reaches the lying entries.
        "hostile_tree_diff",
        "hostile_tree_swap",
        "hostile_dir_modes",
        "poisoned",
    ]
}

/// Scenarios that a test may run system git on (R17b). An explicit allowlist,
/// never "everything but the traps": a new trap fixture must not be covered by
/// git by default. Each new benign scenario is added here by hand, and the
/// oracle test's floor catches one that was forgotten.
///
/// Excluded on purpose: `config_trap` and `poisoned` (their repo config runs a
/// program if git reads it). `lying_commit_graph` and `replace_ref` are listed:
/// the oracles (`git_changed_paths`, `git_name_status`) are two-dot diffs and
/// both run with `--no-replace-objects` and `-c core.commitGraph=false`. A
/// caller that runs git differently on these two must do the same (see
/// `openable_scenarios`).
pub fn git_safe_scenarios() -> Vec<(&'static str, Scenario)> {
    vec![
        ("replace_ref", replace_ref()),
        ("annotated_tag", annotated_tag()),
        ("bare", bare()),
        ("diverged", diverged()),
        ("lying_commit_graph", lying_commit_graph()),
        ("unrelated", unrelated()),
        ("rename_pure", rename_pure()),
        ("rename_edit", rename_edit()),
        ("mode_only", mode_only()),
        ("mode_and_edit", mode_and_edit()),
        ("empty_file_added", empty_file_added()),
        ("symlink_added", symlink_added()),
        ("file_to_symlink", file_to_symlink()),
        ("submodule_added", submodule_added()),
        ("deleted", deleted()),
        ("binary_modified", binary_modified()),
        ("many_renames", many_renames()),
        ("directory_rename", directory_rename()),
        ("dir_file_swap", dir_file_swap()),
        ("raw_byte_path", raw_byte_path()),
        ("attributes_in_base", attributes_in_base()),
        ("empty_file_renamed", empty_file_renamed()),
        ("basename_and_limit", basename_and_limit()),
        ("non_utf8", non_utf8()),
        ("lfs_pointer", lfs_pointer()),
        ("large_blob", large_blob()),
        ("config_in_base", config_in_base()),
        ("config_only_in_head", config_only_in_head()),
        ("stack", stack()),
        ("bidi", bidi()),
        ("odd_modes", odd_modes()),
        ("eq_classes", eq_classes()),
        ("odd_paths", odd_paths()),
        ("identical", identical()),
        ("config_symlinked_parent", config_symlinked_parent()),
        ("config_gitlink_parent", config_gitlink_parent()),
        ("config_moved_after_fork", config_moved_after_fork()),
        ("attributes_in_head", attributes_in_head()),
        (
            "governance_and_config_change",
            governance_and_config_change(),
        ),
        ("rules_union", rules_union()),
        ("config_in_head_only", config_in_head_only()),
        ("config_symlink", config_symlink()),
        ("bad_config_parse_error", bad_config("parse_error")),
        ("bad_config_unknown_version", bad_config("unknown_version")),
        ("bad_config_unknown_key", bad_config("unknown_key")),
        ("bad_config_invalid_glob", bad_config("invalid_glob")),
        ("bad_config_negated_glob", bad_config("negated_glob")),
        ("bad_config_too_many_globs", bad_config("too_many_globs")),
        ("bidi_added_line", bidi_added_line()),
        ("lockfile_new_source", lockfile_new_source()),
        ("generated_markers", generated_markers()),
        ("lockfile_unprovable", lockfile_unprovable()),
        ("lockfile_baseline", lockfile_baseline()),
        ("whitespace_changes", whitespace_changes()),
        ("lockfile_and_generated", lockfile_and_generated()),
        (
            "mechanical_group_with_deviant",
            mechanical_group_with_deviant(),
        ),
        ("parse_reasons", parse_reasons()),
        ("moved_items", moved_items()),
        ("symbols", symbols()),
        ("uses", uses()),
        ("test_links", test_links()),
        ("test_links_py", test_links_py()),
        ("cohorts", cohorts()),
        ("governance_clauses", governance_clauses()),
        ("hostile_markdown", hostile_markdown()),
        ("clause_matches", clause_matches()),
        ("hostile_clause_matching", hostile_clause_matching()),
        ("wording_changes", wording_changes()),
        ("hostile_wording", hostile_wording()),
    ]
}

/// Oracle: `git diff --name-status --no-renames base head`, one entry per
/// line, sorted. Runs in the same scrubbed environment as the builder, and
/// with `--no-replace-objects` and `-c core.commitGraph=false` like
/// `git_changed_paths`: it may run on any `openable_scenarios` entry that is
/// not a trap, `lying_commit_graph` and `replace_ref` among them.
pub fn git_name_status(repo: &Path, base: &str, head: &str) -> Vec<String> {
    let out = run(
        scrubbed_git(repo, 0),
        &[
            "--no-replace-objects",
            "-c",
            "core.commitGraph=false",
            "diff",
            "--name-status",
            "--no-renames",
            base,
            head,
        ],
    );
    let mut lines: Vec<String> = out.lines().map(str::to_owned).collect();
    lines.sort();
    lines
}

/// Oracle for paths: `git diff -z --name-only --no-renames base head`, as raw
/// bytes, with no quoting.
pub fn git_changed_paths(repo: &Path, base: &str, head: &str) -> BTreeSet<Vec<u8>> {
    // Replace refs and the commit-graph are repository data: turn both off so
    // the answer is the same on every scenario, `lying_commit_graph` included.
    let out = scrubbed_git(repo, 0)
        .args([
            "--no-replace-objects",
            "-c",
            "core.commitGraph=false",
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            base,
            head,
        ])
        .output()
        .expect("cannot run git");
    assert!(
        out.status.success(),
        "git diff failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}
