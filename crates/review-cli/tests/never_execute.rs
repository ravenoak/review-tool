//! I2 through the binaries: `model`, `raw` and `check` on the poisoned fixture
//! run nothing the repository configures. The positive control that shows the
//! trap fires is in `review-core/tests/never_execute.rs`; without it, an absent
//! sentinel here would prove nothing.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use review_core::{Options, build_model};
use review_testkit::{Scenario, poisoned, poisoned_paths};

const TOOL: &str = env!("CARGO_BIN_EXE_review-tool");
const RVT: &str = env!("CARGO_BIN_EXE_rvt");

/// Runs one of our binaries with an empty environment. This starts the program
/// under test, never git and never anything from a reviewed repository.
#[allow(clippy::disallowed_methods)]
fn run(exe: &str, cwd: &Path, args: &[OsString]) -> (Option<i32>, Vec<u8>, String) {
    let out = Command::new(exe)
        .env_clear()
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("cannot run the binary");
    (
        out.status.code(),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn args(cmd: &str, s: &Scenario, extra: &[&str]) -> Vec<OsString> {
    let mut v: Vec<OsString> = vec![
        cmd.into(),
        "--repo".into(),
        s.repo.path().into(),
        "--base".into(),
        (&s.base).into(),
        "--head".into(),
        (&s.head).into(),
    ];
    v.extend(extra.iter().map(OsString::from));
    v
}

#[test]
fn cli_never_executes_payloads() {
    let s = poisoned();
    let p = poisoned_paths(&s);
    assert!(!p.sentinel.exists(), "the sentinel exists before the run");

    // What the library says about this repository, built once in this test.
    // The head oid of `poisoned` depends on the temp directory it was built
    // in, so the expected text can only be made in the same test.
    let expected = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
        .expect("build_model")
        .to_json();

    // Run from inside the repository too: the work tree is the cwd, so a
    // tool that looked at the current directory would read the hooks and
    // `.gitattributes` of the work tree.
    for (exe, cwd) in [
        (TOOL, p.root.as_path()),
        (TOOL, s.repo.path()),
        (RVT, s.repo.path()),
    ] {
        for cmd in ["model", "raw", "check"] {
            let (code, stdout, stderr) = run(exe, cwd, &args(cmd, &s, &[]));
            assert_eq!(code, Some(0), "{cmd}: {stderr}");
            assert!(!stdout.is_empty() || cmd == "check", "{cmd}: no output");
            assert!(!p.sentinel.exists(), "{cmd} ran the payload");
            // `model` prints the library's model, byte for byte: a run that
            // exits 0 with the wrong content is not a pass.
            if cmd == "model" {
                assert_eq!(
                    String::from_utf8_lossy(&stdout),
                    expected,
                    "the CLI model differs from the library model"
                );
            }
        }
        // Naming the rules revision reads another commit's config.
        let (code, _, stderr) = run(exe, cwd, &args("check", &s, &["--rules", &s.head]));
        assert_eq!(code, Some(0), "{stderr}");
        assert!(!p.sentinel.exists(), "check --rules ran the payload");
    }
}
