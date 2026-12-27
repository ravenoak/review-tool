//! The command line of review-tool: `model`, `raw`, `check` and `schema`.
//!
//! stdout is the data stream: the model JSON, the raw diff, the check line or
//! the schema.
//! Nothing is printed there until the model is built (and, for `check`,
//! verified). stderr gets the provenance line (ADR 0010) once the model is
//! built, then any error. Every line on either stream is escaped once (I3):
//! core escapes its own error messages, and the CLI escapes the text that it
//! or clap builds. Core's text is not escaped again (#18): it only goes through
//! a backstop that escapes a raw control or invisible character, never the
//! backslash. The tool runs no
//! program (I2).

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::Path;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};
use review_core::model::Reason;
use review_core::{Error, GLOB_WORK_EXCEEDED, Model, Options, build_model, model_schema};

mod args;
mod exit;
mod raw;
mod show;

pub use exit::exit_code;

use args::{Cli, Command};
use show::{report, report_escaped, show};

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

/// `base=<oid> head=<oid> merge_base=<oid> rules=<oids> (explicit|from --base)`,
/// taken from the built model.
fn provenance(model: &Model) -> String {
    format!(
        "base={} head={} merge_base={} rules={} ({})",
        model.revisions.base,
        model.revisions.head,
        model.revisions.merge_base,
        model.rules.oids.join(","),
        if model.rules.explicit {
            "explicit"
        } else {
            "from --base"
        }
    )
}

/// Why a command stopped.
#[derive(Debug)]
pub(crate) enum Stop {
    /// An error to print on stderr, with its exit code, as it is. Core has
    /// escaped its messages already (I3), and the CLI's own fixed texts hold
    /// nothing that needs it (#18).
    Failed(Error),
    /// An error whose text the CLI built from something outside core, such as
    /// the message of an I/O error. It is escaped when printed.
    Own(Error),
    /// The reader of stdout went away (a closed pipe). Exit 2 and print
    /// nothing: the reader already knows.
    Quiet,
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Failed(e)
    }
}

impl Stop {
    /// A failed write to stdout. A closed pipe is quiet; anything else is an
    /// error that does not claim to come from git. The OS text is escaped.
    pub(crate) fn write(e: std::io::Error) -> Stop {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            Stop::Quiet
        } else {
            Stop::Own(Error::Usage(format!("cannot write the output: {e}")))
        }
    }
}

/// The end of a `raw` run: `missing` files could not be shown in full. The
/// output says which; the exit code says it is incomplete.
fn finish_raw(missing: usize) -> Result<(), Stop> {
    if missing == 0 {
        return Ok(());
    }
    Err(Stop::Failed(Error::Usage(format!(
        "raw: {missing} file(s) could not be shown in full; they are marked in the output"
    ))))
}

/// Builds the model, prints the provenance line, and then prints the data of
/// the command in one write.
fn execute(
    command: &Command,
    out: &mut dyn Write,
    err: &mut dyn Write,
    verify: Verify,
    opts: &Options,
) -> Result<(), Stop> {
    let (revs, rules) = match command {
        Command::Model { revs, rules } | Command::Check { revs, rules } => {
            (revs, rules.rules.as_deref())
        }
        Command::Raw { revs } => (revs, None),
        // The schema is a function of the types: no repository, no model, no
        // provenance line, no input.
        Command::Schema => {
            out.write_all(model_schema().as_bytes())
                .map_err(Stop::write)?;
            return out.flush().map_err(Stop::write);
        }
    };
    let model = build_model(&revs.repo, &revs.base, &revs.head, rules, opts)?;
    report(err, "", &provenance(&model));
    // A config that exists but is not applied (R42), or a budget that ran out
    // (R44): the reader should not have to find that in the JSON. A config over
    // the blob cap is not read (#63). After `glob_work_exceeded` the config's
    // own globs did classify the earlier files, so the line says what is t0.
    if model.config.reason == Some(Reason::TooLarge) {
        report(err, "", "config: too_large (built-in rules apply)");
    }
    match model.config.error.as_deref() {
        Some(GLOB_WORK_EXCEEDED) => report(
            err,
            "",
            &format!("config: {GLOB_WORK_EXCEEDED} (later files are t0)"),
        ),
        Some(code) => report(err, "", &format!("config: {code} (built-in rules apply)")),
        None => {}
    }
    let data = match command {
        Command::Model { .. } => model.to_json(),
        // The hunks come from `build_model`: `raw` only prints them.
        Command::Raw { .. } => {
            let missing = raw::render(&revs.repo, &model, opts, out)?;
            out.flush().map_err(Stop::write)?;
            return finish_raw(missing);
        }
        // Printed above, before any model was built.
        Command::Schema => return Ok(()),
        Command::Check { .. } => {
            verify(&revs.repo, &model, opts)?;
            format!(
                "conservation: ok ({} files, {} hunks, {} not analyzed)\n",
                model.files.len(),
                model.hunks.len(),
                model.not_analyzed.len()
            )
        }
    };
    out.write_all(data.as_bytes()).map_err(Stop::write)?;
    out.flush().map_err(Stop::write)
}

/// Runs one command line (the program name first) with the given streams and
/// verifier, and returns the exit code (see `exit::EXIT_CODES_HELP`).
fn run_with(args: Vec<OsString>, out: &mut dyn Write, err: &mut dyn Write, verify: Verify) -> u8 {
    // The default caps. M0b has no flag for them.
    run_with_options(args, out, err, verify, &Options::default())
}

/// `run_with` under the given caps: the seam that lets a test set a small one.
fn run_with_options(
    args: Vec<OsString>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    verify: Verify,
    opts: &Options,
) -> u8 {
    if let Some(message) = control_character_in(&args) {
        report_escaped(err, "error: ", &message);
        return 2;
    }
    // The program name is one of two fixed names, never `argv[0]` as typed:
    // clap would print it in help (stdout) and in usage lines.
    let name = program_name(args.first().map(OsString::as_os_str));
    let parsed = Cli::command()
        .bin_name(name)
        .display_name(name)
        .try_get_matches_from(args)
        .and_then(|matches| Cli::from_arg_matches(&matches));
    let cli = match parsed {
        Ok(cli) => cli,
        Err(e) => return clap_failure(&e, out, err),
    };
    match execute(&cli.command, out, err, verify, opts) {
        Ok(()) => 0,
        Err(Stop::Quiet) => 2,
        Err(Stop::Failed(e)) => {
            // Core escaped the message already: print it as it is, so that a
            // backslash is not escaped a second time (#18).
            report_escaped(err, "error: ", &e.to_string());
            exit_code(&e)
        }
        Err(Stop::Own(e)) => {
            report(err, "error: ", &e.to_string());
            exit_code(&e)
        }
    }
}

/// `rvt` if the program was started by that name, else `review-tool` (ADR 0007).
/// Only the file name of `argv[0]` is compared, and only two fixed strings come
/// out, so nothing typed reaches the output.
fn program_name(argv0: Option<&OsStr>) -> &'static str {
    let is_rvt = argv0.and_then(|a| Path::new(a).file_name()) == Some(OsStr::new("rvt"));
    if is_rvt { "rvt" } else { "review-tool" }
}

/// The message for the first argument (after the program name) that holds a
/// control character, or `None`. clap echoes an argument it rejects, and a line
/// feed in it would forge a line. The argument in the message is escaped and
/// cut, so the message is one line. A byte that is not UTF-8 is not a control
/// character, but C0, DEL and C1 are, also in an argument that is not valid
/// UTF-8 as a whole (it is read lossily).
fn control_character_in(args: &[OsString]) -> Option<String> {
    /// The most bytes of an argument that the message repeats.
    const SHOWN_BYTES: usize = 200;
    let has_control = |arg: &OsStr| {
        let bytes = arg.as_encoded_bytes();
        bytes.iter().any(|&b| b < 0x20 || b == 0x7f)
            || String::from_utf8_lossy(bytes).chars().any(char::is_control)
    };
    let (i, arg) = args
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, a)| has_control(a))?;
    let bytes = arg.as_encoded_bytes();
    let cut = bytes.len() > SHOWN_BYTES;
    Some(format!(
        "argument {i} contains a control character: {}{}",
        show(&bytes[..bytes.len().min(SHOWN_BYTES)]),
        if cut { "..." } else { "" }
    ))
}

/// What to do with clap's own failure. Help goes to stdout with exit 0. Any
/// other message echoes the arguments, which may hold anything, so it goes
/// through the escape on stderr, one line at a time, with exit 2.
fn clap_failure(e: &clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let text = e.render().to_string();
    if !e.use_stderr() {
        return match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            Ok(()) => 0,
            Err(_) => 2,
        };
    }
    let first = if e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
        "error: a subcommand or an argument is missing\n\n"
    } else {
        ""
    };
    report(err, first, &text);
    2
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

    /// Core escapes its error text (I3), and the CLI prints it as it is (#18).
    /// The verifier here returns text as core writes it: a control byte already
    /// shown as `\x1b`. The CLI must not escape the backslash again.
    #[test]
    fn a_core_error_is_printed_as_core_escaped_it() {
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
            Err(Error::Conservation("path a\\x1bb\\x0ac".into()))
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(args, &mut out, &mut err, &failing);
        let err = String::from_utf8(err).expect("stderr is UTF-8");
        assert_eq!(code, 1, "{err}");
        assert!(
            err.ends_with("error: conservation: path a\\x1bb\\x0ac\n"),
            "{err}"
        );
    }

    /// The stderr text of `model` over `s` with `opts`.
    fn model_stderr(s: &review_testkit::Scenario, opts: &Options) -> String {
        let args: Vec<OsString> = [
            "review-tool".as_ref(),
            "model".as_ref(),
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
        let real = |path: &Path, model: &Model, opts: &Options| {
            review_core::check_conservation(path, model, opts)
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with_options(args, &mut out, &mut err, &real, opts);
        let err = String::from_utf8(err).expect("stderr is UTF-8");
        assert_eq!(code, 0, "{err}");
        err
    }

    /// F2: a spent glob work budget leaves `source` at `rules`, because the
    /// config's globs classified the earlier files. The line must not say that
    /// the built-in rules apply: the later files are `t0`.
    #[test]
    fn a_spent_glob_budget_says_later_files_are_t0() {
        let opts = Options {
            max_glob_work: 1,
            ..Options::default()
        };
        let err = model_stderr(&review_testkit::governance_and_config_change(), &opts);
        let lines: Vec<&str> = err.lines().collect();
        assert_eq!(lines.len(), 2, "{err}");
        assert_eq!(lines[1], "config: glob_work_exceeded (later files are t0)");
    }

    /// F3 (#63): a config over the blob cap is not read, and the line says so.
    #[test]
    fn a_config_over_the_blob_cap_is_said_on_stderr() {
        let opts = Options {
            max_blob_bytes: 30,
            ..Options::default()
        };
        let err = model_stderr(&review_testkit::stack(), &opts);
        let lines: Vec<&str> = err.lines().collect();
        assert_eq!(lines.len(), 2, "{err}");
        assert_eq!(lines[1], "config: too_large (built-in rules apply)");
    }

    /// R35: a change over the file limit is refused by every command with
    /// exit 2, nothing on stdout, no provenance line (no model was built) and
    /// one error line that gives the limit and names no path.
    #[test]
    fn a_change_over_the_file_limit_exits_2_for_every_command() {
        let s = review_testkit::many_renames();
        let opts = Options {
            max_changed_files: 2,
            ..Options::default()
        };
        for cmd in ["model", "raw", "check"] {
            let args: Vec<OsString> = [
                "review-tool".as_ref(),
                cmd.as_ref(),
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
            let real = |path: &Path, model: &Model, opts: &Options| {
                review_core::check_conservation(path, model, opts)
            };
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run_with_options(args, &mut out, &mut err, &real, &opts);
            let err = String::from_utf8(err).expect("stderr is UTF-8");
            assert_eq!(code, 2, "{cmd}: {err}");
            assert!(out.is_empty(), "{cmd}: stdout holds {out:?}");
            assert_eq!(err.lines().count(), 1, "{cmd}: {err}");
            assert!(
                err.starts_with("error: ")
                    && err.contains(
                        "more than the limit of 2 changed entries (files, and directories touched, added or removed)"
                    ),
                "{cmd}: {err}"
            );
            assert!(err.contains("use git diff"), "{cmd}: {err}");
        }
    }

    /// A backstop for I3: if core ever let a raw control or invisible character
    /// into a message, the CLI escapes it once (not the backslash). Raw ESC, a
    /// raw line feed and a raw U+202E must not reach stderr, and the line feed
    /// must not forge a line.
    #[test]
    fn raw_control_characters_in_a_core_error_are_escaped_once() {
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
            Err(Error::Conservation(
                "a\u{1b}[2J\nerror: forged \u{202e}z and \\x1bb".into(),
            ))
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(args, &mut out, &mut err, &failing);
        let err = String::from_utf8(err).expect("stderr is UTF-8");
        assert_eq!(code, 1, "{err}");
        assert!(
            !err.contains('\u{1b}') && !err.contains('\u{202e}'),
            "{err:?}"
        );
        assert_eq!(
            err.lines().count(),
            2,
            "provenance and one error line: {err:?}"
        );
        assert!(
            err.ends_with(
                "error: conservation: a\\x1b[2J\\x0aerror: forged \\u{202e}z and \\x1bb\n"
            ),
            "{err:?}"
        );
    }

    /// A writer that always fails with this kind of error.
    struct Broken(std::io::ErrorKind);

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.0, "the reader is gone"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn run_raw_into(out: &mut dyn Write) -> (u8, String) {
        let s = rename_edit();
        let args: Vec<OsString> = [
            "review-tool".as_ref(),
            "raw".as_ref(),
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
        let ok = |_: &Path, _: &Model, _: &Options| -> Result<(), Error> { Ok(()) };
        let mut err = Vec::new();
        let code = run_with(args, out, &mut err, &ok);
        (code, String::from_utf8(err).expect("stderr is UTF-8"))
    }

    #[test]
    fn a_closed_pipe_exits_2_and_says_nothing_more() {
        let (code, err) = run_raw_into(&mut Broken(std::io::ErrorKind::BrokenPipe));
        assert_eq!(code, 2);
        // Only the provenance line, printed before the data: no error line.
        assert!(err.starts_with("base="), "{err}");
        assert!(!err.contains("error:"), "{err}");
    }

    #[test]
    fn another_write_error_is_an_error_that_does_not_blame_git() {
        let (code, err) = run_raw_into(&mut Broken(std::io::ErrorKind::PermissionDenied));
        assert_eq!(code, 2);
        assert!(err.contains("error: cannot write the output"), "{err}");
        assert!(!err.contains("git:"), "{err}");
    }

    /// A failed write of the data is never blamed on git, whichever command
    /// wrote it (#24). A closed pipe stays quiet, with exit 2.
    #[test]
    fn a_failed_write_has_neutral_wording_for_every_command() {
        let s = rename_edit();
        for cmd in ["model", "raw", "check"] {
            for (kind, quiet) in [
                (std::io::ErrorKind::BrokenPipe, true),
                (std::io::ErrorKind::PermissionDenied, false),
            ] {
                let args: Vec<OsString> = [
                    cmd.as_ref(),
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
                let args = [vec![OsString::from("review-tool")], args].concat();
                let ok = |_: &Path, _: &Model, _: &Options| -> Result<(), Error> { Ok(()) };
                let mut err = Vec::new();
                let code = run_with(args, &mut Broken(kind), &mut err, &ok);
                let err = String::from_utf8(err).expect("stderr is UTF-8");
                assert_eq!(code, 2, "{cmd} {kind:?}: {err}");
                assert!(!err.contains("git:"), "{cmd} {kind:?}: {err}");
                assert_eq!(
                    err.contains("error: cannot write the output"),
                    !quiet,
                    "{cmd} {kind:?}: {err}"
                );
            }
        }
    }

    /// `schema` writes with the same neutral text as the other commands (#24): a
    /// closed pipe is quiet, with exit 2, and another write error is not blamed
    /// on git. It builds no model, so nothing else is printed.
    #[test]
    fn a_failed_write_of_the_schema_has_neutral_wording() {
        for (kind, quiet) in [
            (std::io::ErrorKind::BrokenPipe, true),
            (std::io::ErrorKind::PermissionDenied, false),
        ] {
            let args = vec![OsString::from("review-tool"), OsString::from("schema")];
            let ok = |_: &Path, _: &Model, _: &Options| -> Result<(), Error> { Ok(()) };
            let mut err = Vec::new();
            let code = run_with(args, &mut Broken(kind), &mut err, &ok);
            let err = String::from_utf8(err).expect("stderr is UTF-8");
            assert_eq!(code, 2, "{kind:?}: {err}");
            assert!(!err.contains("git:"), "{kind:?}: {err}");
            assert_eq!(
                err,
                if quiet {
                    ""
                } else {
                    "error: cannot write the output: the reader is gone\n"
                },
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_raw_run_that_could_not_show_every_file_exits_2_with_a_message() {
        assert!(finish_raw(0).is_ok());
        let Err(Stop::Failed(e)) = finish_raw(3) else {
            panic!("expected a failure");
        };
        assert_eq!(exit_code(&e), 2);
        assert!(
            e.to_string()
                .contains("3 file(s) could not be shown in full"),
            "{e}"
        );
        // An incomplete raw run is not a git error, so it has no `git:` label.
        assert_eq!(
            e.to_string(),
            "raw: 3 file(s) could not be shown in full; they are marked in the output"
        );
    }
}
