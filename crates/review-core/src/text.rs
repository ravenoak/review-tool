//! Escaping of untrusted bytes for text output (I3).

use std::fmt::Write;

/// Escapes `bytes` so the result holds no control character and no invalid
/// UTF-8, and no two distinct inputs give the same output.
///
/// - `\` becomes `\\`.
/// - C0 controls and DEL become `\xNN`, so ESC is `\x1b` and newline is `\x0a`.
/// - C1 controls (U+0080 to U+009F) become `\u{N}`.
/// - Each byte of an invalid UTF-8 sequence becomes `\xNN`.
/// - Everything else is kept as is.
///
/// A backslash in the output always starts an escape, and each escape maps
/// back to exactly one byte sequence, so the mapping is injective. Hex is
/// lowercase.
pub fn escape_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        let (valid, bad) = match std::str::from_utf8(rest) {
            Ok(all) => (all, 0),
            Err(e) => {
                let (ok, _) = rest.split_at(e.valid_up_to());
                let bad = e.error_len().unwrap_or(rest.len() - ok.len());
                // The prefix up to `valid_up_to` is valid UTF-8 by contract.
                (std::str::from_utf8(ok).unwrap_or_default(), bad)
            }
        };
        for c in valid.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\0'..='\x1f' | '\x7f' => {
                    let _ = write!(out, "\\x{:02x}", c as u32);
                }
                '\u{80}'..='\u{9f}' => {
                    let _ = write!(out, "\\u{{{:x}}}", c as u32);
                }
                _ => out.push(c),
            }
        }
        let skip = valid.len();
        for b in &rest[skip..skip + bad] {
            let _ = write!(out, "\\x{b:02x}");
        }
        rest = &rest[skip + bad..];
    }
    out
}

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
            failure_persistence: None,
            ..Config::default()
        });
        let bytes = || proptest::collection::vec(tricky_byte(), 0..12);
        let run = std::cell::Cell::new(0u32);
        runner
            .run(&(bytes(), bytes()), |(a, b)| {
                prop_assume!(a != b);
                run.set(run.get() + 1);
                prop_assert_ne!(escape_text(&a), escape_text(&b));
                Ok(())
            })
            .unwrap();
        println!("escaping_is_injective: {} cases run", run.get());
        assert_eq!(run.get(), CASES);
    }
}
