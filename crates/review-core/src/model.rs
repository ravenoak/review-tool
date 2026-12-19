//! The review model: what `build_model` returns and the CLI prints.

use crate::Options;

/// The analyzer version stamp (ADR 0012).
pub fn analyzer_version(_opts: &Options) -> String {
    String::new()
}

/// The hash over the five inputs of the analyzer version.
pub(crate) fn version_of(
    _lock: &[u8],
    _toolchain: &[u8],
    _options_json: &[u8],
    _builtin_config: &[u8],
    _source_hash: &[u8],
) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::version_of;

    fn base() -> [&'static [u8]; 5] {
        [b"lock", b"toolchain", b"{}", b"builtin-0", b"src"]
    }

    fn with(i: usize, bytes: &'static [u8]) -> String {
        let mut inputs = base();
        inputs[i] = bytes;
        version_of(inputs[0], inputs[1], inputs[2], inputs[3], inputs[4])
    }

    #[test]
    fn every_input_changes_the_version() {
        let same = with(0, b"lock");
        for i in 0..5 {
            assert_ne!(with(i, b"changed"), same, "input {i} does not count");
        }
    }

    #[test]
    fn a_byte_moved_between_inputs_changes_the_version() {
        let a = version_of(b"ab", b"c", b"{}", b"builtin-0", b"src");
        let b = version_of(b"a", b"bc", b"{}", b"builtin-0", b"src");
        assert_ne!(a, b);
    }
}
