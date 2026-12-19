//! Escaping of untrusted bytes for text output (I3).

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, TestRunner};

    #[test]
    fn plain_ascii_unchanged() {
        assert_eq!(escape_text(b"abc-1"), "abc-1");
    }

    #[test]
    fn escapes_c0_and_del() {
        let out = escape_text(b"\x1b[31m");
        assert_eq!(out, "\\x1b[31m");
        assert!(!out.contains('\u{1b}'));
        assert_eq!(escape_text(b"\n"), "\\x0a");
        assert_eq!(escape_text(b"\x7f"), "\\x7f");
    }

    #[test]
    fn escapes_c1() {
        assert_eq!(escape_text("\u{85}".as_bytes()), "\\u{85}");
    }

    #[test]
    fn invalid_utf8_bytes() {
        assert_eq!(escape_text(&[0xff]), "\\xff");
    }

    #[test]
    fn backslash_is_escaped() {
        assert_eq!(escape_text(b"a\\b"), "a\\\\b");
    }

    #[test]
    fn keeps_non_ascii_letters() {
        assert_eq!(escape_text("é".as_bytes()), "é");
    }

    /// Bytes drawn mostly from the characters the escapes are built from, so
    /// that near-collisions (`\x1b` typed by hand vs. an ESC byte) get tested.
    fn tricky_byte() -> impl Strategy<Value = u8> {
        prop_oneof![
            3 => proptest::sample::select(
                b"\\xu{}0189abf\x1b\x7f\n[".to_vec()
            ),
            2 => proptest::sample::select(vec![0xc2u8, 0x85, 0xe9, 0xff, 0x80]),
            1 => any::<u8>(),
        ]
    }

    #[test]
    fn escaping_is_injective() {
        const CASES: u32 = 512;
        let mut runner = TestRunner::new(Config {
            cases: CASES,
            ..Config::default()
        });
        let bytes = || proptest::collection::vec(tricky_byte(), 0..12);
        let mut run = 0u32;
        runner
            .run(&(bytes(), bytes()), |(a, b)| {
                run += 1;
                prop_assume!(a != b);
                prop_assert_ne!(escape_text(&a), escape_text(&b));
                Ok(())
            })
            .unwrap();
        println!("escaping_is_injective: {run} cases run");
        assert!(run >= CASES);
    }
}
