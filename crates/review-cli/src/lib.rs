//! The command line of review-tool: `model`, `raw` and `check`.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use review_core::{Error, Model, Options};

mod exit;

pub use exit::exit_code;

/// What `check` calls to verify a model.
type Verify<'a> = &'a dyn Fn(&Path, &Model, &Options) -> Result<(), Error>;

/// Runs the command line and returns the exit code.
pub fn run() -> std::process::ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let verify = |path: &Path, model: &Model, opts: &Options| {
        review_core::check_conservation(path, model, opts)
    };
    let code = run_with(
        args,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
        &verify,
    );
    std::process::ExitCode::from(code)
}

/// Runs one command line (the program name first) with the given streams and
/// verifier. Skeleton.
fn run_with(
    _args: Vec<OsString>,
    _out: &mut dyn Write,
    _err: &mut dyn Write,
    _verify: Verify,
) -> u8 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_testkit::rename_edit;

    /// `check` builds the model with the engine and then verifies it, so the
    /// public API cannot make the engine disagree with itself. This test
    /// injects a verifier that fails, to show what the CLI does with a
    /// conservation failure: exit 1, nothing on stdout, the provenance line
    /// and the failure on stderr.
    #[test]
    fn check_fails_with_exit_1_on_conservation_failure() {
        let s = rename_edit();
        let args: Vec<OsString> = [
            "review-tool".as_ref(),
            "check".as_ref(),
            "--repo".as_ref(),
            s.repo.path().as_os_str(),
            "--base".as_ref(),
            s.base.as_ref(),
            "--head".as_ref(),
            s.head.as_ref(),
        ]
        .iter()
        .map(|a: &&std::ffi::OsStr| (*a).to_owned())
        .collect();
        let failing = |_: &Path, _: &Model, _: &Options| -> Result<(), Error> {
            Err(Error::Conservation("reconstruct (file 0)".into()))
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(args, &mut out, &mut err, &failing);
        let err = String::from_utf8(err).expect("stderr is UTF-8");
        assert_eq!(code, 1, "{err}");
        assert!(out.is_empty(), "stdout holds {out:?}");
        assert!(err.starts_with("base="), "{err}");
        assert!(err.contains("(from --base)\n"), "{err}");
        assert!(
            err.ends_with("error: conservation: reconstruct (file 0)\n"),
            "{err}"
        );
    }
}
