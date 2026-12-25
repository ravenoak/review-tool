//! Exit codes (spec, CLI section).

use review_core::Error;

/// The table that `--help` prints. `exit_code` implements it, and a test pins
/// both.
pub const EXIT_CODES_HELP: &str = "\
Exit codes:
  0  success
  1  conservation failure: the model does not account for the whole diff
  2  usage or environment error: bad arguments, a revision that does not
     resolve to one commit, no merge base, a repository that is refused
     (alternates, grafts, shallow, reftable) or cannot be opened or read, or
     a change of more than 250,000 changed entries (files, and directories
     touched, added or removed), a path nested more than 1,024 directories
     or a path over 4,096 bytes, which is refused with no model (use git diff for it).
     Also `raw` when it could not show a file in full (a blob it could not
     read, or a plain diff left out for its size or diff-work bound): the
     output marks which, and the run exits 2 after printing the rest";

/// The exit code for an error. Every variant is named, with no catch-all arm,
/// so a variant added to `Error` stops the build here until it is mapped.
pub fn exit_code(error: &Error) -> u8 {
    match error {
        Error::Usage(_) => 2,
        Error::Git(_) => 2,
        Error::Conservation(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::exit_code;
    use review_core::Error;

    /// Matches on every variant with no catch-all arm, so adding a variant to
    /// `Error` breaks this build until the table below and `exit_code` cover it.
    fn expected(error: &Error) -> u8 {
        match error {
            Error::Usage(_) => 2,
            Error::Git(_) => 2,
            Error::Conservation(_) => 1,
        }
    }

    #[test]
    fn exit_codes_are_mapped_for_every_error_variant() {
        let all = [
            Error::Usage("u".into()),
            Error::Git("g".into()),
            Error::Conservation("c".into()),
        ];
        for error in &all {
            assert_eq!(exit_code(error), expected(error), "{error:?}");
        }
        // The two failures that must never swap: a conservation failure is 1,
        // a usage or environment error is 2.
        assert_eq!(exit_code(&Error::Conservation("c".into())), 1);
        assert_eq!(exit_code(&Error::Usage("u".into())), 2);
        assert_eq!(exit_code(&Error::Git("g".into())), 2);
    }
}
