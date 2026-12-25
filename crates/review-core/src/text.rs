//! Escaping of untrusted bytes for text output (I3).

use std::fmt::Write;

use crate::text_tables::{COMBINING_MARK_RANGES, ESCAPE_RANGES};

/// Whether `cp` is in one of the sorted, disjoint inclusive ranges.
fn in_ranges(table: &[(u32, u32)], cp: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_invisible(c: char) -> bool {
    in_ranges(ESCAPE_RANGES, c as u32)
}

/// Whether `c` is a combining mark: general category Mn or Me. A mark that
/// starts a text is drawn on whatever precedes it, such as a `+` prefix, so the
/// callers that print a prefix escape it.
pub fn is_combining_mark(c: char) -> bool {
    in_ranges(COMBINING_MARK_RANGES, c as u32)
}

/// Escapes `bytes` so the result holds no control, invisible or
/// direction-changing character and no invalid UTF-8, and no two distinct
/// inputs give the same output.
///
/// - `\` becomes `\\`.
/// - C0 controls and DEL become `\xNN`, so ESC is `\x1b` and newline is `\x0a`.
/// - C1 controls (U+0080 to U+009F) and every code point in `ESCAPE_RANGES`
///   (Cf, Zl, Zp, Zs but U+0020, and Default_Ignorable_Code_Point, Unicode
///   18.0) become `\u{hex}`.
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
                c if matches!(c, '\u{80}'..='\u{9f}') || is_invisible(c) => {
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
    use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};

    /// Seeds of failing proptest cases are saved here and replayed first on
    /// every run (#27). Commit the file when a failure adds a line to it.
    const REGRESSIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/proptest-regressions/text.txt");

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

    /// Test-only inverse of `escape_text`: `\\` is a backslash, `\xNN` is one
    /// byte, `\u{N}` is one code point, anything else stands for its own bytes.
    fn unescape(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                continue;
            }
            match it.next().expect("a backslash starts an escape") {
                '\\' => out.push(b'\\'),
                'x' => {
                    let hex: String = it.by_ref().take(2).collect();
                    out.push(u8::from_str_radix(&hex, 16).expect("two hex digits"));
                }
                'u' => {
                    assert_eq!(it.next(), Some('{'));
                    let hex: String = it.by_ref().take_while(|&h| h != '}').collect();
                    let cp = u32::from_str_radix(&hex, 16).expect("hex digits");
                    let ch = char::from_u32(cp).expect("a scalar value");
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                other => panic!("unknown escape \\{other}"),
            }
        }
        out
    }

    #[test]
    fn unescape_inverts_known_cases() {
        assert_eq!(
            unescape("a\\\\b\\x1b\\u{202e}\\xff é"),
            b"a\\b\x1b\xe2\x80\xae\xff \xc3\xa9"
        );
    }

    /// A chunk of bytes for the strategies below. Mostly the characters the
    /// escapes are built from, so near-collisions (`\x1b` typed by hand vs. an
    /// ESC byte) get tested, plus whole UTF-8 sequences that reach the C1 and
    /// invisible-character branches, truncated sequences and any single byte.
    fn tricky_chunk() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            3 => proptest::sample::select(b"\\xu{}0189abf\x1b\x7f\n[".to_vec()).prop_map(|b| vec![b]),
            2 => proptest::sample::select(vec![0xc2u8, 0x85, 0xe9, 0xff, 0x80]).prop_map(|b| vec![b]),
            2 => proptest::sample::select(vec![
                vec![0xe2u8, 0x80, 0xae],       // U+202E
                vec![0xef, 0xbb, 0xbf],         // U+FEFF
                vec![0xf3, 0xa0, 0x80, 0x81],   // U+E0001
                vec![0xc2, 0x85],               // U+0085
                vec![0xc2, 0xad],               // U+00AD
                vec![0xe2, 0x82],               // truncated U+20AC
            ]),
            1 => any::<u8>().prop_map(|b| vec![b]),
        ]
    }

    fn tricky_bytes() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(tricky_chunk(), 0..8).prop_map(|chunks| chunks.concat())
    }

    #[test]
    fn escaping_is_injective() {
        const CASES: u32 = 512;
        let mut runner = TestRunner::new(Config {
            cases: CASES,
            failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
            ..Config::default()
        });
        let bytes = tricky_bytes;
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
        assert!(run.get() >= CASES, "{} cases ran", run.get());
    }

    #[test]
    fn escaping_has_a_left_inverse() {
        const CASES: u32 = 512;
        let mut runner = TestRunner::new(Config {
            cases: CASES,
            failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
            ..Config::default()
        });
        let run = std::cell::Cell::new(0u32);
        runner
            .run(&tricky_bytes(), |a| {
                run.set(run.get() + 1);
                let out = escape_text(&a);
                prop_assert_eq!(unescape(&out), a);
                Ok(())
            })
            .unwrap();
        println!("escaping_has_a_left_inverse: {} cases run", run.get());
        assert!(run.get() >= CASES, "{} cases ran", run.get());
    }

    #[test]
    fn escapes_never_collide_with_literal_text() {
        assert_ne!(escape_text(b"\x1b"), escape_text(b"\\x1b"));
        assert_ne!(escape_text("\u{85}".as_bytes()), escape_text(b"\\u{85}"));
        assert_ne!(escape_text(&[0xff]), escape_text(b"\\xff"));
    }

    #[test]
    fn c1_boundaries() {
        assert_eq!(escape_text("\u{80}".as_bytes()), "\\u{80}");
        assert_eq!(escape_text("\u{9f}".as_bytes()), "\\u{9f}");
        assert_eq!(escape_text("\u{a0}".as_bytes()), "\\u{a0}");
    }

    #[test]
    fn truncated_tail_is_escaped_bytewise() {
        assert_eq!(escape_text(&[0xe2, 0x82]), "\\xe2\\x82");
        assert_eq!(escape_text(&[b'a', 0xe2, 0x82]), "a\\xe2\\x82");
    }

    #[test]
    fn invalid_byte_then_valid_text() {
        assert_eq!(escape_text(&[0xff, b'a', b'b']), "\\xffab");
        assert_eq!(escape_text(&[0xe2, 0x82, b'x']), "\\xe2\\x82x");
        assert_eq!(escape_text(b"a\xffb\xc3\xa9"), "a\\xffbé");
    }

    /// Every listed code point (both ends of each range) must be escaped.
    #[test]
    fn escapes_invisible_and_format_characters() {
        for (lo, hi) in [
            (0xad, 0xad),
            (0x34f, 0x34f),
            (0x600, 0x605),
            (0x61c, 0x61c),
            (0x6dd, 0x6dd),
            (0x70f, 0x70f),
            (0x890, 0x891),
            (0x8e2, 0x8e2),
            (0x115f, 0x1160),
            (0x17b4, 0x17b5),
            (0x180b, 0x180f),
            (0x200b, 0x200f),
            (0x2028, 0x202e),
            (0x2060, 0x206f),
            (0x3164, 0x3164),
            (0xfe00, 0xfe0f),
            (0xfeff, 0xfeff),
            (0xffa0, 0xffa0),
            (0xfff0, 0xfffb),
            (0x110bd, 0x110bd),
            (0x110cd, 0x110cd),
            (0x13430, 0x1343f),
            (0x1bca0, 0x1bca3),
            (0x1d173, 0x1d17a),
            (0xe0000, 0xe0fff),
        ] {
            for cp in [lo, hi] {
                let c = char::from_u32(cp).unwrap();
                assert_eq!(
                    escape_text(c.to_string().as_bytes()),
                    format!("\\u{{{cp:x}}}"),
                    "U+{cp:04X}"
                );
            }
        }
    }

    #[test]
    fn neighbours_of_the_invisible_ranges_are_kept() {
        // The last three sit just outside an entry's end: U+00AC under
        // (0xad, 0xad), U+1D17B over (0x1d173, 0x1d17a), and U+E1000 over the
        // last range (0xe0000, 0xe0fff), so the last entry has no upper
        // neighbour that goes unchecked. None is in the table, C1, or C0.
        for cp in [
            0xa1, 0x2010, 0x2027, 0x2030, 0x205e, 0x2070, 0xfffc, 0xfffd, 0xac, 0x1d17b, 0xe1000,
        ] {
            let c = char::from_u32(cp).unwrap();
            assert_eq!(
                escape_text(c.to_string().as_bytes()),
                c.to_string(),
                "U+{cp:04X}"
            );
        }
    }

    /// Every Unicode space separator (Zs) except the plain space is escaped, so
    /// a name cannot pass for another with a look-alike gap (m3).
    const SPACE_SEPARATORS: [u32; 17] = [
        0x00a0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008,
        0x2009, 0x200a, 0x202f, 0x205f, 0x3000, 0x2028,
    ];

    #[test]
    fn escapes_every_space_separator_but_the_plain_space() {
        for cp in SPACE_SEPARATORS {
            let c = char::from_u32(cp).unwrap();
            let out = escape_text(c.to_string().as_bytes());
            assert_eq!(out, format!("\\u{{{cp:x}}}"), "U+{cp:04X}");
            // The way back.
            assert_eq!(unescape(&out), c.to_string().as_bytes(), "U+{cp:04X}");
        }
        assert_eq!(escape_text(b" "), " ");
        // Neighbours stay: U+200B is already an escape (Cf), U+2010 is a dash.
        for cp in [0xa1_u32, 0x167f, 0x1681, 0x2030, 0x205e, 0x3001, 0x2010] {
            let c = char::from_u32(cp).unwrap();
            assert_eq!(
                escape_text(c.to_string().as_bytes()),
                c.to_string(),
                "U+{cp:04X}"
            );
        }
    }

    #[test]
    fn space_separators_in_a_name_are_visible_in_the_escape() {
        assert_eq!(
            escape_text("a\u{a0}b\u{3000}c".as_bytes()),
            "a\\u{a0}b\\u{3000}c"
        );
    }

    #[test]
    fn trojan_source_line_has_no_bidi_control() {
        let out = escape_text("if x { // \u{202e} } \u{2066}".as_bytes());
        assert_eq!(out, "if x { // \\u{202e} } \\u{2066}");
    }

    /// The table the module held inline before it was generated (#7), kept
    /// here only to show that the generated one escapes the same code points.
    const OLD_INVISIBLE: &[(u32, u32)] = &[
        (0xa0, 0xa0),
        (0xad, 0xad),
        (0x34f, 0x34f),
        (0x600, 0x605),
        (0x61c, 0x61c),
        (0x6dd, 0x6dd),
        (0x70f, 0x70f),
        (0x890, 0x891),
        (0x8e2, 0x8e2),
        (0x115f, 0x1160),
        (0x1680, 0x1680),
        (0x17b4, 0x17b5),
        (0x180b, 0x180f),
        (0x2000, 0x200f),
        (0x2028, 0x202f),
        (0x205f, 0x206f),
        (0x3000, 0x3000),
        (0x3164, 0x3164),
        (0xfe00, 0xfe0f),
        (0xfeff, 0xfeff),
        (0xffa0, 0xffa0),
        (0xfff0, 0xfffb),
        (0x110bd, 0x110bd),
        (0x110cd, 0x110cd),
        (0x13430, 0x1343f),
        (0x1bca0, 0x1bca3),
        (0x1d173, 0x1d17a),
        (0xe0000, 0xe0fff),
    ];

    /// What `escape_text` wrote for one scalar value before the table was
    /// generated, built from the old table and the rules that stay in code.
    fn old_escape(c: char) -> String {
        let cp = c as u32;
        match c {
            '\\' => "\\\\".to_owned(),
            '\0'..='\x1f' | '\x7f' => format!("\\x{cp:02x}"),
            '\u{80}'..='\u{9f}' => format!("\\u{{{cp:x}}}"),
            _ if OLD_INVISIBLE.iter().any(|&(lo, hi)| lo <= cp && cp <= hi) => {
                format!("\\u{{{cp:x}}}")
            }
            _ => c.to_string(),
        }
    }

    /// The anchor for the generated table (#7): over every scalar value from
    /// U+0000 to U+10FFFF, `escape_text` gives what it gave with the inline
    /// table. Any range lost or added in generation fails this.
    #[test]
    fn the_generated_table_escapes_exactly_what_the_old_one_did() {
        let mut escaped = 0u32;
        let mut buf = [0u8; 4];
        for cp in 0..=0x10ffffu32 {
            let Some(c) = char::from_u32(cp) else {
                continue; // a surrogate is not a scalar value, and not UTF-8
            };
            let got = escape_text(c.encode_utf8(&mut buf).as_bytes());
            assert_eq!(got, old_escape(c), "U+{cp:04X}");
            escaped += u32::from(got != c.to_string());
        }
        // 0x20 + 1 (C0, DEL) + 32 (C1) + 1 (backslash) + the table's code points.
        assert!(escaped > 1000, "{escaped} code points are escaped");
    }

    /// Both tables are sorted, disjoint and merged: no range touches the next
    /// (`hi + 1 == next lo` would be one range), and each range is ordered.
    /// Reads only the committed file: no network.
    #[test]
    fn the_tables_are_sorted_disjoint_and_merged() {
        for (name, table) in [
            ("ESCAPE_RANGES", ESCAPE_RANGES),
            (
                "COMBINING_MARK_RANGES",
                crate::text_tables::COMBINING_MARK_RANGES,
            ),
        ] {
            assert!(!table.is_empty(), "{name}");
            for &(lo, hi) in table {
                assert!(lo <= hi && hi <= 0x10ffff, "{name}: {lo:x}..={hi:x}");
            }
            for w in table.windows(2) {
                assert!(w[0].1 + 1 < w[1].0, "{name}: {w:x?}");
            }
        }
    }
}
