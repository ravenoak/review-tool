//! Text for a terminal (I3). Everything that came from a repository, a path or
//! an argument goes through here before it is printed.

use std::io::Write;

use review_core::{escape_controls, escape_text, is_combining_mark};

/// `escape_text` of `bytes`, and a combining mark at the very start is written
/// as `\u{hex}` as well. The marks are the full Mn, Mc and Me table of
/// `review-core` (`is_combining_mark`), not a list of blocks. Printed after a
/// prefix such as `+`, a leading mark would be drawn on the prefix and change
/// how it looks. This only adds an escape, so it is the attention-adding
/// direction, and the result stays injective: a backslash in the output always
/// starts an escape.
///
/// A tab is a control character, so `escape_text` writes it as `\x09`.
pub fn show(bytes: &[u8]) -> String {
    escape_leading_mark(escape_text(bytes))
}

/// A combining mark at the very start of `text` is written as `\u{hex}`.
fn escape_leading_mark(text: String) -> String {
    match text.chars().next() {
        Some(c) if is_combining_mark(c) => {
            format!("\\u{{{:x}}}{}", c as u32, &text[c.len_utf8()..])
        }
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

/// Text from core, which has escaped it already (I3): a backslash that starts
/// an escape is not escaped again, so `\x1b` stays `\x1b`. As a backstop, a raw
/// control or invisible character that core let through is escaped once (a line
/// feed too, so the text stays one line). It is printed behind a prefix, so a
/// combining mark at its start is escaped as in `show`.
pub fn core_text(text: &str) -> String {
    escape_leading_mark(escape_controls(text.as_bytes()))
}

/// Like `report`, for a message from core: one line, behind `prefix`, shown by
/// `core_text`.
pub fn report_escaped(w: &mut dyn Write, prefix: &str, text: &str) {
    let _ = w.write_all(format!("{prefix}{}\n", core_text(text)).as_bytes());
    let _ = w.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message of core is printed behind a prefix (`error: `, `# not shown: `),
    /// so a combining mark that starts it would be drawn on the prefix, as for
    /// any other text (F3). One in the middle is left alone.
    #[test]
    fn core_text_escapes_a_leading_combining_mark_only() {
        assert_eq!(core_text("\u{301}abc"), "\\u{301}abc");
        assert_eq!(core_text("a\u{301}"), "a\u{301}");
        assert_eq!(core_text("cannot use \\x1b"), "cannot use \\x1b");
        let mut out = Vec::new();
        report_escaped(&mut out, "error: ", "\u{20dd}x");
        assert_eq!(String::from_utf8(out).unwrap(), "error: \\u{20dd}x\n");
    }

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

    /// A reserved code point in a combining-mark block was escaped by the old
    /// block list and stays escaped (P4, #6).
    #[test]
    fn a_leading_reserved_code_point_in_a_mark_block_is_escaped() {
        assert_eq!(show("\u{1af1}a".as_bytes()), "\\u{1af1}a");
        assert_eq!(show("\u{20f1}a".as_bytes()), "\\u{20f1}a");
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
