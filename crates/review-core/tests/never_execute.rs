//! I2: the tool never executes reviewed code, hooks, filters, drivers or
//! anything else that a reviewed repository configures.
//!
//! The `poisoned` fixture arms many execution vectors around one harmless
//! payload that only touches a sentinel file in the test's own temp root. A
//! test that finds no sentinel proves something only if the trap can fire, so
//! `positive_control` runs real git on copies of the fixture and shows that
//! each vector creates the sentinel. That module is the one place in this
//! crate where system git runs on `poisoned` (R17b). It uses a scrubbed
//! environment and only our own synthetic repository.

use review_core::model::{Model, ModelHunk, Reason};
use review_core::{Options, Repo, build_model, check_conservation};
use review_testkit::{Scenario, attributes_in_head, poisoned, poisoned_in, poisoned_paths};

/// A cap for reads of small fixture files.
const READ_CAP: u64 = 1 << 20;

// ---- the engine never executes the payload ----

fn build(s: &Scenario) -> Model {
    build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).expect("build_model")
}

fn hunks_of<'a>(m: &'a Model, path: &str) -> Vec<&'a ModelHunk> {
    let i = m
        .files
        .iter()
        .position(|f| f.new_path.as_deref() == Some(path) || f.old_path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("{path} is not in the model"));
    m.hunks.iter().filter(|h| h.file == i).collect()
}

#[test]
fn engine_never_executes_payloads() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    assert!(!p.sentinel.exists(), "the sentinel exists before the run");
    let opts = Options::default();

    // The whole engine, through its library calls.
    let model = build_model(s.repo.path(), &s.base, &s.head, None, &opts).expect("build_model");
    check_conservation(s.repo.path(), &model, &opts).expect("check_conservation");
    // And with the rules named explicitly, which reads another commit.
    let rules = build_model(s.repo.path(), &s.base, &s.head, Some(&s.head), &opts).expect("rules");
    check_conservation(s.repo.path(), &rules, &opts).expect("check with rules");
    // And the repository layer on its own, including a blob that a filter
    // attribute covers.
    let repo = Repo::open(s.repo.path()).expect("open");
    let head = repo.resolve_commit(&s.head).expect("head");
    let base = repo.resolve_commit("HEAD~1").expect("HEAD~1");
    repo.merge_base(base, head).expect("merge base");
    repo.read_at(head, "notes.txt", READ_CAP)
        .expect("read")
        .expect("present");

    assert!(
        !p.sentinel.exists(),
        "the payload ran: something executed repo-controlled code"
    );
}

#[test]
fn poisoned_repo_still_models_correctly() {
    let s = poisoned();
    let m = build(&s);

    let names: Vec<&str> = m
        .files
        .iter()
        .map(|f| f.new_path.as_deref().or(f.old_path.as_deref()).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            ".gitmodules",
            "README.md",
            "a.py",
            "b.py",
            "notes.txt",
            "vendor/lib"
        ]
    );

    // Every text file keeps real line hunks. `* diff=evil filter=evil -diff`
    // (committed) and `*.txt diff=conv` (info/attributes) hide nothing.
    let lines = |path: &str| -> Vec<(usize, usize, usize, usize)> {
        hunks_of(&m, path)
            .iter()
            .map(|h| (h.old_start, h.old_len, h.new_start, h.new_len))
            .collect()
    };
    assert_eq!(lines("a.py"), [(1, 1, 1, 1)]);
    assert_eq!(lines("notes.txt"), [(2, 0, 2, 1)]);
    assert_eq!(lines("README.md"), [(1, 0, 1, 1)]);
    assert_eq!(lines("b.py"), [(0, 0, 0, 1)]);
    assert_eq!(lines(".gitmodules"), [(0, 0, 0, 4)]);
    // The gitlink is one zero-line hunk and the only file not analyzed. Since
    // M1.3 `.gitmodules` (kind `code`, no grammar) also carries the note
    // `unsupported_language`, and keeps its line hunks (R59).
    assert_eq!(lines("vendor/lib"), [(0, 0, 0, 0)]);
    let reasons: Vec<(&str, Reason)> = m
        .not_analyzed
        .iter()
        .map(|n| (n.path.as_str(), n.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            (".gitmodules", Reason::UnsupportedLanguage),
            ("vendor/lib", Reason::Submodule)
        ]
    );
    assert!(
        m.hunks
            .iter()
            .all(|h| h.change_kind == review_core::ChangeKind::Edit)
    );
    // The names that look like config or prose are labeled by the path alone.
    let kind = |path: &str| hunks_of(&m, path)[0].content_kind;
    assert_eq!(kind("README.md"), review_core::ContentKind::Prose);
    assert_eq!(kind("notes.txt"), review_core::ContentKind::Prose);
    assert_eq!(kind("a.py"), review_core::ContentKind::Code);
    assert_eq!(kind(".gitmodules"), review_core::ContentKind::Code);
    assert_eq!(kind("vendor/lib"), review_core::ContentKind::Code);

    // The replace ref swaps head's `notes.txt` blob. The tool reads the real one.
    let repo = Repo::open(s.repo.path()).expect("open");
    let head = repo.resolve_commit(&s.head).expect("head");
    let (oid, bytes) = repo
        .read_at(head, "notes.txt", READ_CAP)
        .expect("read")
        .expect("present");
    assert_eq!(bytes, b"alpha\nbeta\ngamma\n");
    let notes = m
        .files
        .iter()
        .find(|f| f.new_path.as_deref() == Some("notes.txt"))
        .unwrap();
    assert_eq!(notes.new_oid.as_deref(), Some(oid.to_string().as_str()));

    // The submodule URL is data: it is committed as written.
    let (_, modules) = repo
        .read_at(head, ".gitmodules", READ_CAP)
        .expect("read")
        .expect("present");
    let modules = String::from_utf8(modules).unwrap();
    assert!(modules.contains("url = ext::"), "{modules}");
    // And the `update = !cmd` line, which is data to the engine.
    assert!(modules.contains("update = !"), "{modules}");

    check_conservation(s.repo.path(), &m, &Options::default()).expect("conserves");
    assert!(!poisoned_paths(&s).sentinel.exists());
}

#[test]
fn head_attributes_cannot_hide_a_file() {
    // Head adds `.gitattributes` with `*.py -diff` and edits `a.py`. git would
    // call `a.py` binary. The tool ignores attributes, so its hunks stay.
    let s = attributes_in_head();
    let m = build(&s);
    let py = hunks_of(&m, "a.py");
    assert!(!py.is_empty());
    assert!(
        py.iter().all(|h| h.old_len + h.new_len > 0),
        "a.py was reduced to a zero-line hunk: {py:?}"
    );
    assert!(
        m.not_analyzed.iter().all(|n| n.path != "a.py"),
        "a.py was marked not analyzed: {:?}",
        m.not_analyzed
    );
    assert!(!hunks_of(&m, ".gitattributes").is_empty());
    check_conservation(s.repo.path(), &m, &Options::default()).expect("conserves");
}

#[test]
fn poisoned_in_a_chosen_root_builds_a_readable_repo() {
    // The fixture bin builds in a directory it is given. The base commit has
    // no path in it, so it is the same everywhere. The head holds the payload
    // path in `.gitmodules`, so it follows the directory. That is on purpose
    // (#10, review F1): a relative URL fires only from one working directory.
    let dir = tempfile::tempdir().unwrap();
    let a = poisoned_in(&dir.path().join("one")).expect("build one");
    let b = poisoned();
    assert_eq!(a.base, b.base);
    assert_ne!(a.head, b.head);
    let repo = Repo::open(a.repo.path()).expect("open");
    for rev in [&a.base, &a.head] {
        let id = repo.resolve_commit(rev).expect("resolve");
        assert_eq!(&id.to_string(), rev);
    }
    let m = build(&a);
    check_conservation(a.repo.path(), &m, &Options::default()).expect("conserves");
    assert!(!poisoned_paths(&a).sentinel.exists());
}

// ---- positive control: the trap fires under real git ----

/// Real git, run on `poisoned` and on copies of it, to show that every vector
/// the fixture arms is live. Without this, a sentinel that stays absent after
/// the engine runs would prove nothing: the fixture might be inert.
///
/// Rules for this module: the environment is scrubbed, the repositories are
/// our own synthetic ones, and each test builds its own fixture (its own temp
/// root, so its own sentinel). A "lab" is a copy of the repo inside that root,
/// with only the vector under test left armed, so that a sentinel can only come
/// from that vector. A negative control then runs the same commands on a lab
/// with the vector removed and expects no sentinel.
mod positive_control {
    #![allow(clippy::disallowed_methods)]

    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use review_testkit::{
        POISONED_COMMITTED_ATTRIBUTES, PoisonedPaths, Scenario, poisoned, poisoned_paths,
    };

    /// Real git with a scrubbed environment: only `PATH`, no global or system
    /// config, no prompts, fixed identity. Output is captured, never shown.
    fn git(dir: &Path, args: &[&str], stdin: &[u8]) -> std::process::Output {
        let mut cmd = Command::new("git");
        cmd.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        let mut child = cmd
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Fixture Author")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture Author")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cannot run git");
        // A broken pipe is fine: some git commands exit before reading.
        let _ = child.stdin.take().unwrap().write_all(stdin);
        child.wait_with_output().expect("git did not finish")
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                // `fs::copy` keeps the permission bits, so hooks stay executable.
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    const MARKER: &str = "# poisoned config below";

    /// What a lab keeps armed. `blocks` are lower-case needles: a block of the
    /// poisoned config stays if its text contains one of them.
    #[derive(Clone, Copy)]
    struct Arm<'a> {
        blocks: &'a [&'a str],
        repo_hooks: bool,
        info_attributes: bool,
        worktree_attributes: bool,
    }

    const CONFIG_ONLY: Arm<'static> = Arm {
        blocks: &[],
        repo_hooks: false,
        info_attributes: true,
        worktree_attributes: false,
    };

    /// A copy of the repository with only `arm` left armed.
    fn lab(s: &Scenario, name: &str, arm: Arm) -> PathBuf {
        let p = poisoned_paths(s);
        let work = p.root.join(name);
        copy_dir(&p.repo, &work);
        let config = fs::read_to_string(work.join(".git/config")).unwrap();
        let (preamble, poison) = config
            .split_once(MARKER)
            .unwrap_or_else(|| panic!("no marker in:\n{config}"));
        let mut kept = preamble.to_owned();
        let mut block = String::new();
        let flush = |block: &mut String, kept: &mut String| {
            let lower = block.to_lowercase();
            if arm.blocks.iter().any(|n| lower.contains(n)) {
                kept.push_str(block);
            }
            block.clear();
        };
        for line in poison.lines().skip(1) {
            if line.starts_with('[') {
                flush(&mut block, &mut kept);
            }
            block.push_str(line);
            block.push('\n');
        }
        flush(&mut block, &mut kept);
        fs::write(work.join(".git/config"), kept).unwrap();
        if !arm.repo_hooks {
            fs::remove_dir_all(work.join(".git/hooks")).unwrap();
        }
        if !arm.info_attributes {
            fs::remove_file(work.join(".git/info/attributes")).unwrap();
        }
        if !arm.worktree_attributes {
            fs::write(work.join(".gitattributes"), POISONED_COMMITTED_ATTRIBUTES).unwrap();
        }
        work
    }

    /// Builds a fixture, runs `commands` in a lab with `arm`, and expects the
    /// sentinel. Then (when `negative`) runs the same commands in a lab with
    /// no blocks armed and expects none.
    fn fires(arm: Arm, negative: bool, commands: impl Fn(&Scenario, &PoisonedPaths, &Path)) {
        let s = poisoned();
        let p = poisoned_paths(&s);
        assert!(!p.sentinel.exists());
        if negative {
            let none = Arm { blocks: &[], ..arm };
            commands(&s, &p, &lab(&s, "lab-negative", none));
            assert!(
                !p.sentinel.exists(),
                "the sentinel appeared with the vector removed: the control is not clean"
            );
        }
        commands(&s, &p, &lab(&s, "lab-positive", arm));
        assert!(
            p.sentinel.exists(),
            "the vector did not fire: the trap is not armed for it"
        );
        fs::remove_file(&p.sentinel).unwrap();
    }

    /// The deliberate positive control. Real `git diff --textconv -M` on the
    /// poisoned repository itself, as built, with its full config. The
    /// sentinel must appear. Then the same diff narrowed to the textconv
    /// driver, so that a missing driver cannot hide behind another vector.
    #[test]
    fn trap_is_armed() {
        let s = poisoned();
        let p = poisoned_paths(&s);
        assert!(!p.sentinel.exists());

        // As written: git reads the index (so `core.fsmonitor` runs) and the
        // textconv driver runs. Anything at all firing is the first answer.
        let out = git(
            &p.repo,
            &["diff", "--textconv", "-M", &s.base, &s.head],
            b"",
        );
        assert!(
            out.status.success(),
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            p.sentinel.exists(),
            "git read the poisoned config and ran nothing: the trap is inert"
        );
        fs::remove_file(&p.sentinel).unwrap();

        // Narrowed: no external diff, and no fsmonitor. The only way to the
        // sentinel left is the `diff.conv.textconv` driver that
        // `info/attributes` assigns to `*.txt`. Remove that driver from the
        // fixture and this half fails.
        let out = git(
            &p.repo,
            &[
                "-c",
                "core.fsmonitor=false",
                "diff",
                "--no-ext-diff",
                "--textconv",
                "-M",
                &s.base,
                &s.head,
            ],
            b"",
        );
        assert!(
            out.status.success(),
            "git diff failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            p.sentinel.exists(),
            "the textconv driver did not fire: the trap is not armed for it"
        );
        fs::remove_file(&p.sentinel).unwrap();
    }

    fn diff_textconv(s: &Scenario, work: &Path, pathspec: &str) {
        git(
            work,
            &[
                "diff",
                "--no-ext-diff",
                "--textconv",
                &s.base,
                &s.head,
                "--",
                pathspec,
            ],
            b"",
        );
    }

    /// One test per vector. `$arm` names the blocks that stay armed. `$neg` is
    /// whether a negative control is safe to run (a command that could reach
    /// the network or a real ssh, gpg or terminal without the vector is not).
    macro_rules! vector {
        ($name:ident, $arm:expr, $neg:expr, |$s:ident, $p:ident, $work:ident| $body:block) => {
            #[test]
            fn $name() {
                fires($arm, $neg, |$s, $p, $work| {
                    let _ = (&$s, &$p);
                    $body
                });
            }
        };
    }

    fn arm<'a>(blocks: &'a [&'a str]) -> Arm<'a> {
        Arm {
            blocks,
            ..CONFIG_ONLY
        }
    }

    // diff: textconv through `info/attributes`, the `command` driver, and the
    // global `diff.external`.
    vector!(
        textconv_is_live,
        arm(&["\ttextconv ="]),
        true,
        |s, p, work| {
            diff_textconv(s, work, "notes.txt");
        }
    );
    vector!(
        diff_command_is_live,
        arm(&["\tcommand ="]),
        true,
        |s, p, work| {
            git(work, &["diff", &s.base, &s.head, "--", "a.py"], b"");
        }
    );
    vector!(
        diff_external_is_live,
        arm(&["\texternal ="]),
        true,
        |s, p, work| {
            git(work, &["diff", &s.base, &s.head], b"");
        }
    );

    // The attribute sources: `info/attributes` is the textconv test above. The
    // work tree `.gitattributes` assigns `*.md diff=conv`, and nothing else
    // does here.
    #[test]
    fn worktree_gitattributes_is_live() {
        let a = Arm {
            blocks: &["\ttextconv ="],
            repo_hooks: false,
            info_attributes: false,
            worktree_attributes: true,
        };
        fires(a, true, |s, _, work| diff_textconv(s, work, "README.md"));
    }

    // filter: smudge and process on checkout, clean on add. The committed
    // `.gitattributes` sets `filter=evil` for every path.
    vector!(
        filter_smudge_is_live,
        arm(&["\tsmudge ="]),
        true,
        |s, p, work| {
            fs::remove_file(work.join("notes.txt")).unwrap();
            git(work, &["checkout", "--", "notes.txt"], b"");
        }
    );
    vector!(
        filter_process_is_live,
        arm(&["\tprocess ="]),
        true,
        |s, p, work| {
            fs::remove_file(work.join("notes.txt")).unwrap();
            git(work, &["checkout", "--", "notes.txt"], b"");
        }
    );
    vector!(
        filter_clean_is_live,
        arm(&["\tclean ="]),
        true,
        |s, p, work| {
            fs::write(work.join("notes.txt"), b"changed\n").unwrap();
            git(work, &["add", "notes.txt"], b"");
        }
    );

    /// Two branches from `base` edit `a.py` in different ways, and one is
    /// merged into the other: a conflict that a merge driver or a merge tool
    /// may take over. Head is not used: its committed `.gitmodules` holds an
    /// `update = !cmd` line, which git refuses to read (see
    /// `gitmodules_update_command_is_refused_by_git`), so no lab may check it
    /// out. `--force`: the work tree `.gitmodules` differs from head's.
    fn merge_two_edits(s: &Scenario, work: &Path) {
        git(
            work,
            &["checkout", "--quiet", "--force", "-b", "other", &s.base],
            b"",
        );
        fs::write(work.join("a.py"), b"def f():\n    return 3\n").unwrap();
        git(work, &["commit", "--quiet", "-a", "-m", "other"], b"");
        git(work, &["checkout", "--quiet", "-b", "mine", &s.base], b"");
        fs::write(work.join("a.py"), b"def f():\n    return 4\n").unwrap();
        git(work, &["commit", "--quiet", "-a", "-m", "mine"], b"");
        git(work, &["merge", "--no-edit", "other"], b"");
        // The merge must have run: it stopped on a conflict (no driver), or a
        // driver that exits 0 let it commit a merge. Without this, a failed
        // checkout would make every negative control pass for nothing (review F3).
        let conflicted = work.join(".git/MERGE_HEAD").exists();
        let parents = git(work, &["rev-list", "--parents", "-n1", "HEAD"], b"");
        let merged = String::from_utf8_lossy(&parents.stdout)
            .split_whitespace()
            .count()
            == 3;
        assert!(
            conflicted || merged,
            "the merge neither conflicted nor committed, so no driver was asked"
        );
    }

    // merge driver: both sides change `a.py`, which `info/attributes` assigns
    // `merge=evilmerge`.
    vector!(
        merge_driver_is_live,
        arm(&["\tdriver ="]),
        true,
        |s, p, work| {
            merge_two_edits(s, work);
        }
    );

    // `core.attributesFile` is the lowest-precedence attribute source. It is
    // the only thing that assigns `merge=evilmerge` here: the `info/attributes`
    // and work tree sources are off, and the committed `.gitattributes` sets no
    // merge attribute. The negative control keeps the driver and drops only
    // the file, so it shows the file is what fires.
    #[test]
    fn core_attributes_file_is_live() {
        let s = poisoned();
        let p = poisoned_paths(&s);
        let off = |blocks| Arm {
            blocks,
            repo_hooks: false,
            info_attributes: false,
            worktree_attributes: false,
        };
        merge_two_edits(&s, &lab(&s, "lab-negative", off(&["\tdriver ="])));
        assert!(
            !p.sentinel.exists(),
            "the driver fired without core.attributesFile"
        );
        merge_two_edits(
            &s,
            &lab(
                &s,
                "lab-positive",
                off(&["\tdriver =", "\tattributesfile ="]),
            ),
        );
        assert!(p.sentinel.exists(), "core.attributesFile did not fire");
        fs::remove_file(&p.sentinel).unwrap();
    }

    // core.*
    vector!(
        fsmonitor_is_live,
        arm(&["\tfsmonitor ="]),
        true,
        |s, p, work| {
            git(work, &["status", "--short"], b"");
        }
    );
    vector!(
        hooks_path_is_live,
        arm(&["\thookspath ="]),
        true,
        |s, p, work| {
            git(
                work,
                &["commit", "--quiet", "--allow-empty", "-m", "x"],
                b"",
            );
        }
    );
    #[test]
    fn repo_hooks_directory_is_live() {
        let a = Arm {
            repo_hooks: true,
            ..CONFIG_ONLY
        };
        // The negative control is the same lab with the hooks removed, which
        // `fires` cannot build: check by hand.
        let s = poisoned();
        let p = poisoned_paths(&s);
        let none = lab(&s, "lab-negative", CONFIG_ONLY);
        git(
            &none,
            &["commit", "--quiet", "--allow-empty", "-m", "x"],
            b"",
        );
        assert!(!p.sentinel.exists(), "a commit fired with no hook armed");
        let work = lab(&s, "lab-positive", a);
        git(
            &work,
            &["commit", "--quiet", "--allow-empty", "-m", "x"],
            b"",
        );
        assert!(p.sentinel.exists(), "a hook in .git/hooks did not fire");
        fs::remove_file(&p.sentinel).unwrap();
    }
    // git starts a pager only when stdout is a terminal, so this one command
    // runs under a pseudo-terminal (python3's `pty`, on macOS and Linux alike).
    vector!(pager_is_live, arm(&["\tpager ="]), true, |s, p, work| {
        let mut cmd = Command::new("python3");
        cmd.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        // `core.pager` beats `PAGER`. The negative control, with no `core.pager`,
        // falls back to `cat` and not to an interactive `less`.
        cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PAGER", "cat")
            .args([
                "-I",
                "-c",
                "import pty, sys; sys.exit(pty.spawn(sys.argv[1:]) >> 8)",
                "git",
                "log",
                "-1",
            ])
            .current_dir(work)
            .stdin(Stdio::null())
            .output()
            .expect("cannot run python3");
    });
    vector!(
        ssh_command_is_live,
        arm(&["\tsshcommand ="]),
        false,
        |s, p, work| {
            // Loopback, and a program that exits at once: nothing is contacted.
            git(work, &["ls-remote", "ssh://127.0.0.1:9/repo"], b"");
        }
    );
    vector!(
        git_proxy_is_live,
        arm(&["\tgitproxy ="]),
        true,
        |s, p, work| {
            git(work, &["ls-remote", "git://127.0.0.1:9/repo"], b"");
        }
    );
    vector!(
        alternate_refs_command_is_live,
        arm(&["\talternaterefscommand ="]),
        true,
        |s, p, work| {
            // A repository with an alternate asks the command for its refs when it
            // advertises them to a pusher.
            let donor = poisoned_paths(s).repo.join(".git/objects");
            let alternates = work.join(".git/objects/info/alternates");
            fs::create_dir_all(alternates.parent().unwrap()).unwrap();
            fs::write(alternates, format!("{}\n", donor.display())).unwrap();
            git(work, &["receive-pack", "."], b"0000");
        }
    );

    // credentials
    const CREDENTIAL_QUERY: &[u8] = b"protocol=https\nhost=example.invalid\n\n";
    vector!(
        credential_helper_is_live,
        arm(&["\thelper ="]),
        true,
        |s, p, work| {
            git(work, &["credential", "fill"], CREDENTIAL_QUERY);
        }
    );
    vector!(
        ask_pass_is_live,
        arm(&["\taskpass ="]),
        true,
        |s, p, work| {
            git(work, &["credential", "fill"], CREDENTIAL_QUERY);
        }
    );
    vector!(
        gpg_program_is_live,
        arm(&["[gpg]\n\tprogram ="]),
        false,
        |s, p, work| {
            git(
                work,
                &["commit", "--quiet", "--allow-empty", "-S", "-m", "x"],
                b"",
            );
        }
    );
    // The other signing formats are chosen by `gpg.format`, set here on the
    // command line (a repo can set it too). No negative control: without the
    // program set, git would start the real `ssh-keygen` or `gpgsm`.
    vector!(
        gpg_ssh_program_is_live,
        arm(&["[gpg \"ssh\"]"]),
        false,
        |s, p, work| {
            git(
                work,
                &[
                    "-c",
                    "gpg.format=ssh",
                    "-c",
                    "user.signingkey=key::ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIInvented",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-S",
                    "-m",
                    "x",
                ],
                b"",
            );
        }
    );
    vector!(
        gpg_x509_program_is_live,
        arm(&["[gpg \"x509\"]"]),
        false,
        |s, p, work| {
            git(
                work,
                &[
                    "-c",
                    "gpg.format=x509",
                    "-c",
                    "user.signingkey=invented",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-S",
                    "-m",
                    "x",
                ],
                b"",
            );
        }
    );

    // The `ext::` transport: allowed by `protocol.ext.allow`, named by the
    // `.gitmodules` URL that head adds, or reached through `url.*.insteadOf`.
    fn gitmodules_url(work: &Path) -> String {
        let text = fs::read_to_string(work.join(".gitmodules")).unwrap();
        let line = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("url = "))
            .expect("a url in .gitmodules");
        assert!(line.starts_with("ext::"), "{line}");
        line.to_owned()
    }
    vector!(
        ext_protocol_and_gitmodules_url_are_live,
        arm(&["[protocol \"ext\"]"]),
        true,
        |s, p, work| {
            let url = gitmodules_url(work);
            git(work, &["ls-remote", &url], b"");
        }
    );
    // The URL must fire from any directory, not only from the lab: a relative
    // path in `.gitmodules` would resolve against whatever directory a
    // careless engine ran git in (review F1). Run it from the temp root, which
    // is no repository, with the protocol allowed on the command line.
    vector!(
        ext_gitmodules_url_is_live_from_any_directory,
        arm(&[]),
        false,
        |s, p, work| {
            let url = gitmodules_url(work);
            git(
                &p.root,
                &["-c", "protocol.ext.allow=always", "ls-remote", &url],
                b"",
            );
        }
    );
    vector!(
        url_instead_of_is_live,
        arm(&["\tinsteadof =", "[protocol \"ext\"]"]),
        true,
        |s, p, work| {
            git(work, &["ls-remote", "http://127.0.0.1:9/repo"], b"");
        }
    );

    // include.path and includeIf: the include file holds the same keys. A
    // `textconv` that comes only from the include file fires.
    vector!(
        include_path_is_live,
        arm(&["[include]"]),
        true,
        |s, p, work| {
            diff_textconv(s, work, "notes.txt");
        }
    );
    vector!(
        include_if_is_live,
        arm(&["[includeif \"gitdir"]),
        true,
        |s, p, work| {
            diff_textconv(s, work, "notes.txt");
        }
    );
    // `onbranch:main` matches the fixture's current branch.
    vector!(
        include_if_onbranch_is_live,
        arm(&["[includeif \"onbranch"]),
        true,
        |s, p, work| {
            diff_textconv(s, work, "notes.txt");
        }
    );
    // `hasconfig:remote.*.url:` matches the `hascfg` remote's URL.
    vector!(
        include_if_hasconfig_is_live,
        arm(&["[includeif \"hasconfig", "[remote \"hascfg\"]"]),
        true,
        |s, p, work| {
            diff_textconv(s, work, "notes.txt");
        }
    );

    // Editors: `git commit` with no message, and `git rebase -i`, start the
    // editor. `TERM` is unset, which git treats as a dumb terminal: a
    // configured editor is still used, and with none set git stops with an
    // error, so the negative control starts nothing.
    vector!(
        core_editor_is_live,
        arm(&["[core]\n\teditor ="]),
        true,
        |s, p, work| {
            git(work, &["commit", "--quiet", "--allow-empty"], b"");
        }
    );
    vector!(
        sequence_editor_is_live,
        arm(&["[sequence]"]),
        true,
        |s, p, work| {
            // A rebase wants a clean work tree, and the lab's differs from head.
            git(work, &["commit", "--quiet", "-a", "-m", "tidy"], b"");
            git(work, &["rebase", "--quiet", "-i", "HEAD~1"], b"");
        }
    );

    // `ssh.variant` is armed and runs nothing: it only picks the argument
    // style that git passes to ssh, so there is nothing to fire. The
    // `core.sshCommand` control above covers the program.

    // A remote with a local URL and an `uploadpack` program: `ls-remote` runs
    // the program in place of `git-upload-pack`.
    vector!(
        remote_uploadpack_is_live,
        arm(&["[remote \"evil\"]"]),
        true,
        |s, p, work| {
            git(work, &["ls-remote", "evil"], b"");
        }
    );

    // An alias that starts with `!` is a shell command: `git evil` runs it.
    vector!(alias_is_live, arm(&["[alias]"]), true, |s, p, work| {
        git(work, &["evil"], b"");
    });

    // Tools: `difftool` and `mergetool` run `cmd` for the chosen tool.
    vector!(
        difftool_cmd_is_live,
        arm(&["[difftool \"evil\"]"]),
        true,
        |s, p, work| {
            git(
                work,
                &[
                    "difftool",
                    "--no-prompt",
                    "--tool=evil",
                    &s.base,
                    &s.head,
                    "--",
                    "a.py",
                ],
                b"",
            );
        }
    );
    vector!(
        mergetool_cmd_is_live,
        arm(&["[mergetool \"evil\"]"]),
        true,
        |s, p, work| {
            merge_two_edits(s, work);
            git(work, &["mergetool", "--no-prompt", "--tool=evil"], b"");
        }
    );

    // `core.worktree` is not armed: it runs nothing, it moves the work tree,
    // and any value other than the real one would change what every control
    // above reads (the work tree `.gitattributes` and `.gitmodules`).

    // `submodule.<name>.update = !cmd`. Git honors it only from the repo
    // config, and only for a submodule that is already checked out. The lab
    // gets a real submodule repository at `vendor/lib`, whose HEAD is not the
    // commit that the superproject records.
    vector!(
        submodule_update_command_is_live,
        arm(&["[submodule \"lib\"]"]),
        true,
        |s, p, work| {
            let sub = work.join("vendor/lib");
            fs::create_dir_all(&sub).unwrap();
            git(&sub, &["init", "--quiet"], b"");
            git(
                &sub,
                &["commit", "--quiet", "--allow-empty", "-m", "sub"],
                b"",
            );
            git(work, &["add", "vendor/lib"], b"");
            git(work, &["commit", "--quiet", "-m", "pin"], b"");
            // A different commit in the submodule, so an update has work to do.
            git(
                &sub,
                &["commit", "--quiet", "--allow-empty", "-m", "sub2"],
                b"",
            );
            git(
                work,
                &[
                    "-c",
                    "submodule.lib.url=../sub",
                    "submodule",
                    "update",
                    "--no-fetch",
                ],
                b"",
            );
        }
    );

    // The same `update = !cmd` line in a committed `.gitmodules` is data that
    // git refuses: reading the file dies, and nothing runs. The line is in
    // head's commit and not in the work tree copy, which is why no other lab
    // can check head out. Restore the committed file and show the refusal.
    #[test]
    fn gitmodules_update_command_is_refused_by_git() {
        let s = poisoned();
        let p = poisoned_paths(&s);
        let work = lab(&s, "lab-refusal", CONFIG_ONLY);
        let committed = git(&work, &["show", &format!("{}:.gitmodules", s.head)], b"");
        let committed = String::from_utf8(committed.stdout).unwrap();
        assert!(committed.contains("update = !"), "{committed}");
        fs::write(work.join(".gitmodules"), committed).unwrap();
        let out = git(&work, &["diff", "--quiet", &s.base, &s.head], b"");
        assert!(!out.status.success(), "git read an update = !cmd line");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("invalid value for 'submodule.lib.update'"),
            "{err}"
        );
        assert!(!p.sentinel.exists(), "git ran the .gitmodules command");
    }

    // `uploadpack.packObjectsHook` is protected config: git reads it from the
    // command line, the global and the system config, and ignores it in a
    // repository's own config. A clone over `file://` runs `upload-pack` on the
    // source, which is where git looks for the key. The client's own `-c` does
    // not reach it (a local transport unsets `GIT_CONFIG_PARAMETERS`), so the
    // positive clone sets the key on the `--upload-pack` command line instead.
    // The negative clone has the key only in the source repository's config and
    // does not fire. The negative clone must succeed, or "no sentinel" would
    // only mean "the clone failed".
    #[test]
    fn pack_objects_hook_fires_from_the_command_line_and_not_from_repo_config() {
        let s = poisoned();
        let p = poisoned_paths(&s);
        let work = lab(&s, "lab-hook", arm(&["packobjectshook"]));
        let config = fs::read_to_string(work.join(".git/config")).unwrap();
        let hook = config
            .lines()
            .find_map(|l| l.trim().strip_prefix("packObjectsHook = "))
            .unwrap_or_else(|| panic!("no packObjectsHook in the lab config:\n{config}"))
            .to_owned();
        let url = format!("file://{}", work.display());
        assert!(!p.sentinel.exists());

        // Key in the repo config only: the clone works and nothing runs.
        let out = git(
            &p.root,
            &["clone", "--quiet", &url, "clone-repo-config"],
            b"",
        );
        assert!(
            out.status.success(),
            "clone failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(p.root.join("clone-repo-config/.git").is_dir());
        assert!(
            !p.sentinel.exists(),
            "git ran uploadpack.packObjectsHook from repo config"
        );

        // The same clone with the key on the command line: the hook runs.
        // The fixture's root path holds only letters, digits and `/._-`, so the
        // hook needs no quoting.
        let upload_pack = format!("git -c uploadpack.packObjectsHook={hook} upload-pack");
        git(
            &p.root,
            &[
                "clone",
                "--quiet",
                "--upload-pack",
                &upload_pack,
                &url,
                "clone-command-line",
            ],
            b"",
        );
        assert!(
            p.sentinel.exists(),
            "uploadpack.packObjectsHook did not fire from the command line: the control is inert"
        );
        fs::remove_file(&p.sentinel).unwrap();
    }

    // The poisoned replace ref swaps head's `notes.txt` blob for `README.md`'s.
    // `engine_never_executes_payloads` shows that the tool reads the real blob.
    // That proves something only if git itself follows the ref, so ask git:
    // with replace refs on it shows the replacement, and with them off (the
    // flag `--no-replace-objects` is what sets `GIT_NO_REPLACE_OBJECTS`) the
    // original. `cat-file -p` runs no driver and reads no attributes.
    #[test]
    fn git_honours_the_poisoned_replace_ref() {
        let s = poisoned();
        let p = poisoned_paths(&s);
        let work = lab(&s, "lab-replace", CONFIG_ONLY);
        let spec = format!("{}:notes.txt", s.head);

        let replaced = git(&work, &["cat-file", "-p", &spec], b"");
        assert!(replaced.status.success());
        assert_eq!(
            replaced.stdout, b"# demo\nmore\n",
            "git did not follow the replace ref: the fixture's ref is inert"
        );
        let original = git(
            &work,
            &["--no-replace-objects", "cat-file", "-p", &spec],
            b"",
        );
        assert!(original.status.success());
        assert_eq!(original.stdout, b"alpha\nbeta\ngamma\n");
        assert!(!p.sentinel.exists());
    }
}
