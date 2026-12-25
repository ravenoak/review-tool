//! The analyzer version stamp (ADR 0012).

use sha2::{Digest, Sha256};

use crate::Options;

/// The built-in config file (ADR 0005, ADR 0020): its exact text. It changes
/// when the built-in rules do. `build.rs` hashes it with the rest of `src/` as
/// well, and the model names it here so that the dependence is on record.
const BUILTIN_CONFIG: &[u8] = crate::config::BUILTIN_TOML.as_bytes();

/// How many inputs the analyzer version hashes.
const VERSION_INPUTS: usize = 8;

/// The analyzer version stamp (ADR 0012): the hash of the lockfile, the
/// toolchain file, the serialized options, the built-in config, the hash of
/// this crate's sources (computed by `build.rs`), this crate's `Cargo.toml`
/// (gix features change behavior and the lockfile does not record them), the
/// workspace `Cargo.toml` (profiles) and `build.rs`. Any change to one of them
/// gives a new version. Over-invalidating is the safe direction.
///
/// Every file named here must be covered by an `eol=lf` rule in the root
/// `.gitattributes`, or a CRLF checkout changes the version. A test checks it.
pub fn analyzer_version(opts: &Options) -> String {
    // Plain numbers: serializing cannot fail.
    let options = serde_json::to_vec(opts).expect("options serialize as JSON");
    version_of([
        include_bytes!("../../../../Cargo.lock"),
        include_bytes!("../../../../rust-toolchain.toml"),
        &options,
        BUILTIN_CONFIG,
        env!("REVIEW_CORE_SRC_HASH").as_bytes(),
        include_bytes!("../../Cargo.toml"),
        include_bytes!("../../../../Cargo.toml"),
        include_bytes!("../../build.rs"),
    ])
}

/// The hash over the inputs, in the order `analyzer_version` lists them. Each
/// is framed by its length (8 bytes, little endian), so a byte moved from one
/// input to the next changes the result (R21).
pub(crate) fn version_of(inputs: [&[u8]; VERSION_INPUTS]) -> String {
    let mut sha = Sha256::new();
    for input in inputs {
        sha.update((input.len() as u64).to_le_bytes());
        sha.update(input);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::version_of;

    use super::VERSION_INPUTS;

    fn base() -> [&'static [u8]; VERSION_INPUTS] {
        [
            b"lock",
            b"toolchain",
            b"{}",
            b"builtin-0",
            b"src",
            b"core-manifest",
            b"workspace-manifest",
            b"build-script",
        ]
    }

    fn with(i: usize, bytes: &'static [u8]) -> String {
        let mut inputs = base();
        inputs[i] = bytes;
        version_of(inputs)
    }

    /// The built-in rules file is an input of the analyzer version, and it is
    /// the text the parser reads: one include, not two that could differ.
    #[test]
    fn builtin_toml_is_in_analyzer_version() {
        assert!(super::BUILTIN_CONFIG.starts_with(b"# The built-in rules"));
        assert!(std::ptr::eq(
            super::BUILTIN_CONFIG.as_ptr(),
            crate::config::BUILTIN_TOML.as_ptr()
        ));
        // Input 3 is the built-in config: a changed byte gives a new version.
        assert_ne!(with(3, b"version = 2"), version_of(base()));
    }

    #[test]
    fn every_input_changes_the_version() {
        let same = version_of(base());
        for i in 0..VERSION_INPUTS {
            assert_ne!(with(i, b"changed"), same, "input {i} does not count");
        }
    }

    /// The three inputs added for #16, by name, so a failure says which one.
    #[test]
    fn the_manifests_and_the_build_script_change_the_version() {
        let same = version_of(base());
        for (i, name) in [
            (5, "crates/review-core/Cargo.toml"),
            (6, "workspace Cargo.toml"),
            (7, "build.rs"),
        ] {
            assert_ne!(with(i, b"changed"), same, "{name} is not hashed");
        }
    }

    #[test]
    fn a_byte_moved_between_inputs_changes_the_version() {
        let mut a = base();
        let mut b = base();
        (a[0], a[1]) = (b"ab", b"c");
        (b[0], b[1]) = (b"a", b"bc");
        assert_ne!(version_of(a), version_of(b));
        // The same for the newest inputs, with the older ones equal.
        let (mut a, mut b) = (base(), base());
        (a[5], a[6]) = (b"ab", b"c");
        (b[5], b[6]) = (b"a", b"bc");
        assert_ne!(version_of(a), version_of(b));
    }
}
