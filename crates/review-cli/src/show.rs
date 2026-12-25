//! Text for a terminal (I3). Everything that came from a repository, a path or
//! an argument goes through here before it is printed.

use std::io::Write;

use review_core::escape_text;

/// True for a code point in one of the Unicode blocks of combining marks.
/// Block-based, not the full Mn and Me categories: the set is small and fixed,
/// and a mark outside it (for example an Indic vowel sign) does not draw on a
/// preceding `+`, `-` or space the way these do.
fn is_combining(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036f   // Combining Diacritical Marks
        | 0x1ab0..=0x1aff // Combining Diacritical Marks Extended
        | 0x1dc0..=0x1dff // Combining Diacritical Marks Supplement
        | 0x20d0..=0x20ff // Combining Diacritical Marks for Symbols
        | 0xfe20..=0xfe2f // Combining Half Marks
    )
}

/// `escape_text` of `bytes`, and a combining mark at the very start is written
/// as `\u{hex}` as well. Printed after a prefix such as `+`, a leading mark
/// would be drawn on the prefix and change how it looks. This only adds an
/// escape, so it is the attention-adding direction, and the result stays
/// injective: a backslash in the output always starts an escape.
///
/// A tab is a control character, so `escape_text` writes it as `\x09`.
pub fn show(bytes: &[u8]) -> String {
    let text = escape_text(bytes);
    match text.chars().next() {
        Some(c) if is_combining(c) => format!("\\u{{{:x}}}{}", c as u32, &text[c.len_utf8()..]),
        _ => text,
    }
}

/// Writes `text` to `w`, one escaped line at a time, each ending in a line
/// feed. `first_prefix` goes before the first line. A line feed in `text` ends
/// a line and is never part of an escaped line, so the output holds no control
/// byte but those line feeds. A failed write is ignored: there is nowhere left
/// to say so.
pub fn report(w: &mut dyn Write, first_prefix: &str, text: &str) {
    let mut prefix = first_prefix;
    let mut buf = String::new();
    for line in text.lines() {
        buf.push_str(prefix);
        buf.push_str(&show(line.as_bytes()));
        buf.push('\n');
        prefix = "";
    }
    let _ = w.write_all(buf.as_bytes());
    let _ = w.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_unchanged() {
        assert_eq!(show(b"plain text"), "plain text");
    }

    #[test]
    fn tab_and_controls_are_escaped() {
        assert_eq!(show(b"a\tb"), "a\\x09b");
        assert_eq!(show(b"\x1b[2J"), "\\x1b[2J");
    }

    #[test]
    fn a_leading_combining_mark_is_escaped_and_an_inner_one_is_not() {
        assert_eq!(show("\u{301}a".as_bytes()), "\\u{301}a");
        assert_eq!(show("\u{20d0}a".as_bytes()), "\\u{20d0}a");
        assert_eq!(show("a\u{301}".as_bytes()), "a\u{301}");
    }

    /// Any mark that draws on a `+`, `-` or space before it, not only the
    /// ones in the old block list: a Thai vowel sign (Mn), a Devanagari vowel
    /// sign (Mc) and an enclosing circle (Me, #6). A leading letter stays.
    #[test]
    fn a_leading_mark_of_any_script_is_escaped() {
        for (mark, escaped) in [
            ("\u{e31}", "\\u{e31}"),
            ("\u{93e}", "\\u{93e}"),
            ("\u{300}", "\\u{300}"),
            ("\u{20dd}", "\\u{20dd}"),
        ] {
            assert_eq!(show(format!("{mark}a").as_bytes()), format!("{escaped}a"));
            // Not at the start, it is left alone.
            assert_eq!(show(format!("a{mark}").as_bytes()), format!("a{mark}"));
        }
        assert_eq!(show("abc".as_bytes()), "abc");
        assert_eq!(
            show("\u{e01}a".as_bytes()),
            "\u{e01}a",
            "a Thai letter is not a mark"
        );
    }

    #[test]
    fn report_escapes_each_line_and_prefixes_the_first() {
        let mut out = Vec::new();
        report(&mut out, "error: ", "one \u{1b}\ntwo \u{202e}\n");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "error: one \\x1b\ntwo \\u{202e}\n"
        );
    }
}
