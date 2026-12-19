//! Exit codes.

/// The exit code for an error. Skeleton.
pub fn exit_code(_error: &review_core::Error) -> u8 {
    0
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
