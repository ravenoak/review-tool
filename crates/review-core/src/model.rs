//! The review model: what `build_model` returns and the CLI prints.

use sha2::{Digest, Sha256};

use crate::Options;

/// The built-in config, as far as it exists in M0b: a version constant. Config
/// is not parsed until M1, and this changes when the built-in rules do.
const BUILTIN_CONFIG: &[u8] = b"builtin-0";

/// The analyzer version stamp (ADR 0012): the hash of the lockfile, the
/// toolchain file, the serialized options, the built-in config and the hash of
/// this crate's sources (computed by `build.rs`). Any change to one of them
/// gives a new version. Over-invalidating is the safe direction.
pub fn analyzer_version(opts: &Options) -> String {
    // Plain numbers: serializing cannot fail.
    let options = serde_json::to_vec(opts).expect("options serialize as JSON");
    version_of(
        include_bytes!("../../../Cargo.lock"),
        include_bytes!("../../../rust-toolchain.toml"),
        &options,
        BUILTIN_CONFIG,
        env!("REVIEW_CORE_SRC_HASH").as_bytes(),
    )
}

/// The hash over the five inputs. Each is framed by its length (8 bytes, little
/// endian), so a byte moved from one input to the next changes the result (R21).
pub(crate) fn version_of(
    lock: &[u8],
    toolchain: &[u8],
    options_json: &[u8],
    builtin_config: &[u8],
    source_hash: &[u8],
) -> String {
    let mut sha = Sha256::new();
    for input in [lock, toolchain, options_json, builtin_config, source_hash] {
        sha.update((input.len() as u64).to_le_bytes());
        sha.update(input);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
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
