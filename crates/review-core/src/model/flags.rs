//! Character and marker flags (ADR 0021, R48 to R50).
//!
//! Flags only add attention (P4): none changes a tier, a content kind or the
//! visibility of a hunk. They are computed from the added lines of a hunk (the
//! new side; a removed line is not scanned, R48) and from two reads that are
//! data and never rules (I4): the head `.gitattributes` (R49) and the new and
//! old `Cargo.lock` (R50). The engine and the verifier call these functions on
//! the same inputs, so they agree by construction.

use std::collections::BTreeSet;

use gix::bstr::ByteSlice;
use gix_glob::Pattern;

use super::classify::Flag;
use super::not_analyzed::{is_binary, is_lfs_pointer};
use crate::config::{ascii_fold_map, compile, factor, matches, trim_leading_slashes};
use crate::linediff::{LineHunk, lines};
use crate::text::{Hidden, hidden_class};
use crate::{Found, Options, Repo};

/// The `@generated` marker counts in the first this many lines of the new file
/// (R49).
const MARKER_LINES: usize = 40;
/// The marker text. Case-sensitive.
const MARKER: &[u8] = b"@generated";
/// Lines of the head `.gitattributes` that are read (R49). The rest are not.
const MAX_ATTR_LINES: usize = 2000;
/// The path of the attributes file in the head commit. Only the root file is
/// read.
const ATTRIBUTES_PATH: &str = ".gitattributes";

/// What a line holds that a reader cannot see or that moves the cursor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CharFlags {
    pub bidi: bool,
    pub zero_width: bool,
    pub control: bool,
}

/// The character flags of one line (with its terminator, if it has one). The
/// line ending is a LF, or a CR and a LF, and is not a character to flag; a CR
/// anywhere else is a control. Bytes that are not UTF-8 are skipped (the file is
/// listed as `non_utf8` already). One pass over the line, no allocation.
pub(crate) fn char_flags(line: &[u8]) -> CharFlags {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let mut flags = CharFlags::default();
    for chunk in line.utf8_chunks() {
        for c in chunk.valid().chars() {
            match hidden_class(c) {
                Some(Hidden::Bidi) => flags.bidi = true,
                Some(Hidden::ZeroWidth) => flags.zero_width = true,
                Some(Hidden::Control) => flags.control = true,
                None => {}
            }
        }
        if flags.bidi && flags.zero_width && flags.control {
            break;
        }
    }
    flags
}

/// The flags each hunk gets from its added lines: the character flags and the
/// `@generated` marker (`claims_generated`). One entry per hunk, in the order of
/// `hunks`, each sorted by name. A hunk with no added line has none, and a hunk
/// that lies outside `new` or out of order gets none: the text is read once, in
/// order, and the work is linear in its size.
pub(crate) fn hunk_content_flags(new: &[u8], hunks: &[LineHunk]) -> Vec<Vec<Flag>> {
    let mut text = lines(new);
    // The index of the line `text` yields next.
    let mut at = 0usize;
    hunks
        .iter()
        .map(|h| {
            if h.new_len == 0 || h.new_start < at {
                return Vec::new();
            }
            // Skip the unchanged lines before the hunk.
            let mut skip = h.new_start - at;
            while skip > 0 && text.next().is_some() {
                skip -= 1;
                at += 1;
            }
            if skip > 0 {
                return Vec::new();
            }
            let mut found = CharFlags::default();
            let mut marker = false;
            for _ in 0..h.new_len {
                let Some(line) = text.next() else {
                    break;
                };
                let seen = char_flags(line);
                found.bidi |= seen.bidi;
                found.zero_width |= seen.zero_width;
                found.control |= seen.control;
                marker |= at < MARKER_LINES && line.find(MARKER).is_some();
                at += 1;
            }
            let mut flags = Vec::new();
            if found.bidi {
                flags.push(Flag::Bidi);
            }
            if marker {
                flags.push(Flag::ClaimsGenerated);
            }
            if found.control {
                flags.push(Flag::Control);
            }
            if found.zero_width {
                flags.push(Flag::ZeroWidth);
            }
            flags
        })
        .collect()
}

/// True if the file name is `Cargo.lock`, the one lockfile whose sources are
/// read in M1.2 (R50). For the flag only, the name is matched as a
/// case-insensitive filesystem reads it: ASCII case folded, and the characters
/// that fold to ASCII mapped (U+212A is `k`), as the `t0` floor does (R40).
/// `cargo.lock` is then the file Cargo reads, and a head must not rename the
/// lockfile out of the flag. The content kind and the tier stay exact: `t2` is
/// more attention than `t3`.
pub(crate) fn is_cargo_lock(path: &[u8]) -> bool {
    const NAME: &[u8] = b"Cargo.lock";
    let name = path.rsplit(|&b| b == b'/').next().unwrap_or_default();
    name.eq_ignore_ascii_case(NAME)
        || ascii_fold_map(name).is_some_and(|mapped| mapped.eq_ignore_ascii_case(NAME))
}

/// The directory part of a path: everything before the last `/`, or nothing.
fn parent_dir(path: &[u8]) -> &[u8] {
    path.iter()
        .rposition(|&b| b == b'/')
        .map_or(&[][..], |i| &path[..i])
}

/// True if the old blob is the baseline `lockfile_new_source` compares the new
/// `Cargo.lock` with: the old and the new path are both `Cargo.lock` names (the
/// folded matcher) with the same parent directory, so only a case-only rename
/// keeps it, as a file at the same place is the same lockfile (R50, R53). A file
/// that held sources under another name, or in another directory, and lands as a
/// lockfile has every source new to Cargo: its baseline is empty. One function
/// for the engine and the verifier.
pub(crate) fn baseline_is_old(old_path: Option<&[u8]>, new_path: Option<&[u8]>) -> bool {
    match (old_path, new_path) {
        (Some(o), Some(n)) => {
            is_cargo_lock(o) && is_cargo_lock(n) && parent_dir(o) == parent_dir(n)
        }
        _ => false,
    }
}

/// The baseline bytes for `lockfile_new_source`: `old` if `baseline_is_old`, else
/// nothing.
pub(crate) fn lock_baseline<'a>(
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    old: &'a [u8],
) -> &'a [u8] {
    if baseline_is_old(old_path, new_path) {
        old
    } else {
        &[]
    }
}

/// True for an exact rename (equal blob ids) into a `Cargo.lock` name whose
/// baseline is not the old blob: from another name, or from another directory.
/// The content did not change, so no line was compared, and the baseline is empty
/// (R50, R53).
pub(crate) fn exact_into_lock<T: PartialEq>(
    old_path: Option<&[u8]>,
    new_path: Option<&[u8]>,
    old_oid: &Option<T>,
    new_oid: &Option<T>,
) -> bool {
    new_path.is_some_and(is_cargo_lock)
        && old_path.is_some()
        && !baseline_is_old(old_path, new_path)
        && old_oid.is_some()
        && old_oid == new_oid
}

/// The most bytes of blobs that one model parses for the baseline of an exact
/// rename into a `Cargo.lock` name (R53 text, F3 of the second review). Counted
/// in file order over distinct blobs; a blob that would pass it is not read and
/// flags. A constant, not an option: a head must not be able to lift it.
pub(crate) const MAX_LOCK_BASELINE_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    /// How many blobs `empty_baseline_flag` was given (read) and how many it
    /// parsed on this thread.
    pub(crate) static LOCK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static LOCK_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes parsed so far for exact-rename baselines, against a cap. One for
/// each model, in the engine and in the verifier, so honest runs agree.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LockBaselineBudget {
    used: u64,
    cap: u64,
}

impl LockBaselineBudget {
    pub(crate) fn new(cap: u64) -> LockBaselineBudget {
        LockBaselineBudget { used: 0, cap }
    }

    /// True if a blob of `size` bytes can still be parsed.
    pub(crate) fn fits(&self, size: u64) -> bool {
        self.used.saturating_add(size) <= self.cap
    }

    fn charge(&mut self, size: u64) {
        self.used = self.used.saturating_add(size);
    }

    #[cfg(test)]
    pub(crate) fn used(&self) -> u64 {
        self.used
    }
}

impl Default for LockBaselineBudget {
    fn default() -> LockBaselineBudget {
        LockBaselineBudget::new(MAX_LOCK_BASELINE_BYTES)
    }
}

/// The flag for an exact rename into `Cargo.lock` from another name (R50), from
/// the bytes of the blob, or `None` if they were not read (over the blob cap,
/// binary, an LFS pointer, a symlink, a gitlink, a lying entry): the tool cannot
/// prove there is no source then. Bytes that do not parse flag too. Every blob
/// that was read is charged to `budget` (the caller checked `fits` from the
/// header before it read the blob), binary text and a pointer too: they are read
/// and scanned, and not parsed.
pub(crate) fn empty_baseline_flag(budget: &mut LockBaselineBudget, bytes: Option<&[u8]>) -> bool {
    let Some(b) = bytes else { return true };
    #[cfg(test)]
    LOCK_READS.with(|c| c.set(c.get() + 1));
    // The blob was read and scanned, so it is charged whatever it holds.
    budget.charge(b.len() as u64);
    // Binary text and a pointer are not Cargo.lock text: unprovable, so flagged,
    // whatever the parser would say, and not parsed.
    if is_binary(b) || is_lfs_pointer(b) {
        return true;
    }
    #[cfg(test)]
    LOCK_PARSES.with(|c| c.set(c.get() + 1));
    lock_new_source(&[], b)
}

/// True if a `Cargo.lock` has a new side that was never compared with the old
/// one: the pair has no line hunks, the file has a new side, and the blob ids
/// differ (R50). That happens when the file is over the blob cap, past a diff
/// bound or the hunk cap, binary, an LFS pointer, a symlink, a gitlink or a
/// lying entry. The tool cannot prove there is no new source, so it flags, or a
/// head could pad the file to avoid the flag. Equal ids (an exact rename, a
/// mode change) have the same content and are not flagged. The rule reads the
/// path and the ids only, so the verifier applies it with no blob. An added
/// empty `Cargo.lock` is flagged too (no old id), which only adds attention.
pub(crate) fn lock_not_compared<T: PartialEq>(
    new_path: Option<&[u8]>,
    old_oid: &Option<T>,
    new_oid: &Option<T>,
) -> bool {
    new_path.is_some_and(is_cargo_lock) && new_oid.is_some() && old_oid != new_oid
}

/// The `source` strings of the `package` tables of a `Cargo.lock`, or `None` if
/// the text is not TOML. Deep nesting is refused by the parser, and the text is
/// within `max_blob_bytes` already.
fn lock_sources(bytes: &[u8]) -> Option<BTreeSet<String>> {
    let table: toml::Table = toml::from_slice(bytes).ok()?;
    let mut sources = BTreeSet::new();
    if let Some(toml::Value::Array(packages)) = table.get("package") {
        for package in packages {
            if let toml::Value::Table(t) = package
                && let Some(toml::Value::String(source)) = t.get("source")
            {
                sources.insert(source.clone());
            }
        }
    }
    Some(sources)
}

/// True if the tool cannot prove that the new `Cargo.lock` has no `source` the
/// old one lacks (R50 as ruled; a head must not hide a source by making the
/// file unparsable):
/// - `new` does not parse: true;
/// - `old` does not parse: every source of `new` is new, so true if `new` has
///   any;
/// - both parse: true if `new` has a source that `old` lacks.
///
/// An empty `old` (an added file) parses and has no sources. The caller does
/// not ask for a file with no new side.
pub(crate) fn lock_new_source(old: &[u8], new: &[u8]) -> bool {
    match (lock_sources(old), lock_sources(new)) {
        (_, None) => true,
        (None, Some(new)) => !new.is_empty(),
        (Some(old), Some(new)) => new.iter().any(|s| !old.contains(s)),
    }
}

/// The `linguist-generated` claims of the head `.gitattributes`, read as data:
/// the lines that name the attribute, in order, and the work of matching them.
#[derive(Debug, Clone, Default)]
pub(crate) struct HeadAttrs {
    /// Each glob and the value the line gives the attribute.
    claims: Vec<(Pattern, bool)>,
    /// The sum of the work factors of the globs (R44).
    factor: u64,
}

impl HeadAttrs {
    /// The claims in the text of a `.gitattributes` (R49): the first 2,000
    /// lines; a line is a glob and attributes separated by white space. A glob
    /// over 256 bytes or with more than 8 wildcards, a glob that is negated,
    /// quoted or ends in a slash, a comment and a macro are skipped, and so is
    /// a line that does not name `linguist-generated`. On a line, the attribute
    /// is true when set (`linguist-generated` or `=true`) and false when unset,
    /// unspecified (`!`) or given any other value; the last one on the line
    /// counts. Git's own attribute machinery is never run.
    pub(crate) fn parse(bytes: &[u8]) -> HeadAttrs {
        let mut attrs = HeadAttrs::default();
        for line in lines(bytes).take(MAX_ATTR_LINES) {
            let mut tokens = line
                .split(|b| b.is_ascii_whitespace())
                .filter(|t| !t.is_empty());
            let Some(pattern) = tokens.next() else {
                continue;
            };
            if matches!(pattern[0], b'#' | b'[' | b'"') {
                continue;
            }
            let mut value = None;
            for token in tokens {
                value = match token {
                    b"linguist-generated" | b"linguist-generated=true" => Some(true),
                    b"-linguist-generated" | b"!linguist-generated" => Some(false),
                    t if t.starts_with(b"linguist-generated=") => Some(false),
                    _ => value,
                };
            }
            let Some(value) = value else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(pattern) else {
                continue;
            };
            // The bounds of a config glob apply: the work is the same.
            let Ok(glob) = compile(text) else {
                continue;
            };
            attrs.factor = attrs.factor.saturating_add(factor(text));
            attrs.claims.push((glob, value));
        }
        attrs
    }

    /// The work units of matching the claims against a path of `path_len` bytes
    /// (R44): the wildcards of each glob plus one, times `path_len + 1`.
    /// Saturating. Zero if there is no claim.
    pub(crate) fn units(&self, path_len: usize) -> u64 {
        self.factor
            .saturating_mul((path_len as u64).saturating_add(1))
    }

    /// Whether the claims make `path` generated: the last line that matches the
    /// path wins, and the glob is case-sensitive, like git's without
    /// `core.ignorecase`.
    pub(crate) fn claims(&self, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.claims
            .iter()
            .rfind(|(glob, _)| matches(glob, path, false))
            .is_some_and(|(_, value)| *value)
    }
}

/// Reads `.gitattributes` at the head commit, as data (I4: it is never a rule),
/// and soft: no file, a symlink, a directory, a blob over `max_blob_bytes` or
/// any error give no claims. The one reader of the engine and the verifier.
pub(crate) fn read_head_attrs(repo: &Repo, head: gix::ObjectId, opts: &Options) -> HeadAttrs {
    let Ok(Found::File(oid)) = repo.find_file(head, ATTRIBUTES_PATH) else {
        return HeadAttrs::default();
    };
    match repo.blob_size(oid) {
        Ok(size) if size <= opts.max_blob_bytes => {}
        _ => return HeadAttrs::default(),
    }
    repo.read_blob(oid)
        .map(|bytes| HeadAttrs::parse(&bytes))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::escape_text;
    use proptest::prelude::*;

    fn any_flag(f: CharFlags) -> bool {
        f.bidi || f.zero_width || f.control
    }

    /// The Unicode bidi control characters (the Bidi_Control property).
    const BIDI: [u32; 12] = [
        0x061c, 0x200e, 0x200f, 0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x2066, 0x2067, 0x2068,
        0x2069,
    ];

    /// The space separators `escape_text` escapes. They show as a gap, so they
    /// are not flagged here: look-alike spaces are the `confusable` flag's.
    fn is_space_separator(cp: u32) -> bool {
        matches!(
            cp,
            0xa0 | 0x1680 | 0x2000..=0x200a | 0x202f | 0x205f | 0x3000
        )
    }

    /// The mapping of ADR 0021 (R48), stated from the code point alone.
    fn expected(cp: u32) -> CharFlags {
        let control = (cp < 0x20 && !matches!(cp, 0x09 | 0x0a))
            || cp == 0x7f
            || (0x80..=0x9f).contains(&cp)
            || matches!(cp, 0x2028 | 0x2029);
        let bidi = BIDI.contains(&cp);
        CharFlags {
            bidi,
            control,
            zero_width: crate::text_tables::ESCAPE_RANGES
                .iter()
                .any(|&(lo, hi)| (lo..=hi).contains(&cp))
                && !bidi
                && !control
                && !is_space_separator(cp),
        }
    }

    /// `char_flags` and `escape_text` cannot drift apart: for every code point,
    /// a character is flagged exactly when `escape_text` changes it, but for the
    /// backslash, tab and line feed (text structure) and the space separators.
    /// A character is in one class only, and the class is the one of ADR 0021.
    #[test]
    fn char_flags_agree_with_escape_text() {
        for cp in 0..0x11_0000u32 {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            // The neighbors keep a leading or trailing CR from being a line end.
            let text = format!("x{c}x");
            let flags = char_flags(text.as_bytes());
            let escaped = escape_text(text.as_bytes()) != text;
            let structural = matches!(c, '\\' | '\t' | '\n') || is_space_separator(cp);
            assert_eq!(
                any_flag(flags),
                escaped && !structural,
                "U+{cp:04X} flagged {flags:?}, escaped {escaped}"
            );
            assert_eq!(flags, expected(cp), "U+{cp:04X}");
        }
    }

    /// A CR is the line ending when it ends the line: before the LF, or at the end
    /// of a last line that has no LF. A CR anywhere else is a control character.
    /// Stated from the rule, not from the code.
    #[test]
    fn a_cr_is_the_line_ending_only_at_the_end_of_the_line() {
        let none = CharFlags::default();
        let control = CharFlags {
            control: true,
            ..none
        };
        assert_eq!(char_flags(b"a\r"), none, "a last line with no LF");
        assert_eq!(char_flags(b"\r"), none);
        assert_eq!(char_flags(b"a\r\n"), none);
        assert_eq!(char_flags(b"a\rb\n"), control);
        assert_eq!(char_flags(b"a\rb"), control);
        assert_eq!(char_flags(b"a\r\r"), control, "only one CR is the ending");
        // Through the hunks: the last line of the new file has no LF.
        let none_flags = [Vec::<Flag>::new()];
        assert_eq!(hunk_content_flags(b"one\ntwo\r", &[hunk(1, 1)]), none_flags);
        assert_eq!(
            hunk_content_flags(b"one\ntw\ro\n", &[hunk(1, 1)]),
            [vec![Flag::Control]]
        );
    }

    #[test]
    fn a_line_ending_a_tab_and_bad_bytes_are_not_flagged() {
        let none = CharFlags::default();
        let control = CharFlags {
            control: true,
            ..none
        };
        for line in [
            &b"abc\n"[..],
            b"abc\r\n",
            b"abc\t\n",
            b"abc",
            b"\r\n",
            b"\n",
            b"",
            b"caf\xc3\xa9\n",
            b"a\xffb\n",
            // A truncated sequence of U+202E is invalid bytes, not a bidi mark.
            b"a\xe2\x80\n",
        ] {
            assert_eq!(char_flags(line), none, "{line:?}");
        }
        // A CR that does not end the line is a control character, and so are
        // the others; one CR before the LF is the ending and a second is not.
        for line in [
            &b"a\rb\n"[..],
            b"a\r\r\n",
            b"a\x00b",
            b"a\x1b[2Jb\n",
            b"a\x7f",
        ] {
            assert_eq!(char_flags(line), control, "{line:?}");
        }
        // Valid text after an invalid byte is still read.
        let bidi = CharFlags { bidi: true, ..none };
        assert_eq!(char_flags(b"\xff\xe2\x80\xae\n"), bidi);
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 512,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// For arbitrary text, a line has a flag exactly when a character of it,
        /// the line ending aside, is one `escape_text` changes for a reason other
        /// than text structure.
        #[test]
        fn char_flags_of_a_string_follow_its_characters(
            parts in proptest::collection::vec(
                prop_oneof![
                    Just("a".to_owned()),
                    Just("\u{e9}".to_owned()),
                    Just("\t".to_owned()),
                    Just("\r".to_owned()),
                    Just("\n".to_owned()),
                    Just("\u{202e}".to_owned()),
                    Just("\u{200b}".to_owned()),
                    Just("\u{a0}".to_owned()),
                    Just("\u{1b}".to_owned()),
                    any::<char>().prop_map(|c| c.to_string()),
                ],
                0..12,
            )
        ) {
            let text: String = parts.concat();
            let core = text.strip_suffix('\n').unwrap_or(&text);
            let core = core.strip_suffix('\r').unwrap_or(core);
            let want = core.chars().any(|c| {
                let s = c.to_string();
                escape_text(s.as_bytes()) != s
                    && !matches!(c, '\\' | '\t' | '\n')
                    && !is_space_separator(c as u32)
            });
            prop_assert_eq!(any_flag(char_flags(text.as_bytes())), want, "{:?}", text);
        }
    }

    fn hunk(new_start: usize, new_len: usize) -> LineHunk {
        LineHunk {
            old_start: new_start,
            old_len: 0,
            new_start,
            new_len,
        }
    }

    #[test]
    fn a_hunk_gets_the_flags_of_its_added_lines_only() {
        let new = "l0\nl1\nl2 \u{200b}\nl3 \u{202e}\nl4\n";
        // Two hunks: line 1 alone, and line 2 alone.
        let got = hunk_content_flags(new.as_bytes(), &[hunk(1, 1), hunk(2, 1), hunk(3, 1)]);
        assert_eq!(got, [vec![], vec![Flag::ZeroWidth], vec![Flag::Bidi]]);
        // One hunk over both: both flags, sorted.
        let got = hunk_content_flags(new.as_bytes(), &[hunk(2, 2)]);
        assert_eq!(got, [vec![Flag::Bidi, Flag::ZeroWidth]]);
        // A hunk with no added line (a deletion) is not flagged by its
        // neighbors, and a hunk with no lines at all is not either.
        let got = hunk_content_flags(new.as_bytes(), &[hunk(3, 0), hunk(0, 0)]);
        assert_eq!(got, [vec![], vec![]]);
    }

    #[test]
    fn a_hunk_out_of_range_or_out_of_order_gets_nothing_and_does_not_panic() {
        let new = b"l0\nl1\n";
        let got = hunk_content_flags(new, &[hunk(5, 3), hunk(1, 100), hunk(0, 1)]);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(Vec::is_empty), "{got:?}");
        let got = hunk_content_flags(b"", &[hunk(0, 1)]);
        assert_eq!(got, [Vec::<Flag>::new()]);
    }

    /// `@generated` counts on an added line in the first 40 lines of the new
    /// file: line 40 (index 39) does, line 41 does not (R49).
    #[test]
    fn the_marker_counts_in_the_first_forty_lines_of_added_lines() {
        let file = |marker_at: usize| -> Vec<u8> {
            (0..60)
                .map(|i| {
                    if i == marker_at {
                        "// @generated\n".to_owned()
                    } else {
                        format!("line {i}\n")
                    }
                })
                .collect::<String>()
                .into_bytes()
        };
        for (index, claims) in [(0, true), (38, true), (39, true), (40, false), (59, false)] {
            let got = hunk_content_flags(&file(index), &[hunk(index, 1)]);
            let want: Vec<Flag> = if claims {
                vec![Flag::ClaimsGenerated]
            } else {
                Vec::new()
            };
            assert_eq!(got, [want], "marker at line index {index}");
        }
        // The marker is on a line that is not in a hunk: not added, no flag.
        assert_eq!(
            hunk_content_flags(&file(2), &[hunk(10, 1)]),
            [Vec::<Flag>::new()]
        );
        // Case matters, and a marker inside a longer line counts.
        let text = b"// @Generated\n// x @generated y\n";
        assert_eq!(
            hunk_content_flags(text, &[hunk(0, 1), hunk(1, 1)]),
            [vec![], vec![Flag::ClaimsGenerated]]
        );
    }

    fn lock(sources: &[&str]) -> Vec<u8> {
        sources
            .iter()
            .map(|s| format!("[[package]]\nname = \"p\"\nversion = \"1\"\nsource = \"{s}\"\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn lock_new_source_needs_a_source_the_old_lockfile_lacks() {
        let a = lock(&["registry+a"]);
        let ab = lock(&["registry+a", "registry+b"]);
        assert!(lock_new_source(&a, &ab));
        assert!(lock_new_source(b"", &a), "a new lockfile has new sources");
        assert!(!lock_new_source(&ab, &a), "a source removed is not new");
        assert!(!lock_new_source(&a, &a));
        // The same source on two packages is one source.
        assert!(!lock_new_source(&a, &lock(&["registry+a", "registry+a"])));
        // A package with no source, or a `package` that is not a list of tables.
        assert!(!lock_new_source(&a, b"[[package]]\nname = \"p\"\n"));
        assert!(!lock_new_source(&a, b"package = 3\n"));
        assert!(!lock_new_source(&a, b"package = [1, 2]\n"));
        // The tool cannot prove there is no new source when a side does not
        // parse (ruling on R50): an unparsable new side flags, an unparsable old
        // side makes every source of the new side new, and both flags.
        assert!(lock_new_source(&a, b"[[package\n"));
        assert!(lock_new_source(&a, b"\xff\xfe not toml"));
        assert!(lock_new_source(b"[[package\n", &a));
        assert!(lock_new_source(b"[[package\n", b"[[also bad\n"));
        assert!(lock_new_source(b"", b"[[package\n"));
        // An unparsable old side and a new side with no source: nothing new.
        assert!(!lock_new_source(b"[[package\n", b""));
        assert!(!lock_new_source(
            b"[[package\n",
            b"[[package]]\nname = \"p\"\nversion = \"1\"\n"
        ));
    }

    /// Hostile text: deep nesting and a very long string fail to parse or parse
    /// without a panic or a stack overflow. Text that does not parse flags.
    #[test]
    fn lock_new_source_survives_hostile_text() {
        let deep = format!("a = {}", "[".repeat(200_000));
        assert!(lock_new_source(b"", deep.as_bytes()));
        let tables = format!("{}x = 1\n", "[a]\n".repeat(50_000));
        assert!(lock_new_source(b"", tables.as_bytes()));
        let long = format!("[[package]]\nsource = \"{}\"\n", "r".repeat(900_000));
        assert!(
            lock_new_source(b"", long.as_bytes()),
            "a long source is a source"
        );
    }

    #[test]
    fn only_a_file_named_cargo_lock_is_a_cargo_lock() {
        assert!(is_cargo_lock(b"Cargo.lock"));
        assert!(is_cargo_lock(b"a/b/Cargo.lock"));
        // The flag follows the name a case-insensitive filesystem reads (F2 of
        // the M1.2 review): ASCII case and the characters that fold to ASCII.
        assert!(is_cargo_lock(b"cargo.lock"));
        assert!(is_cargo_lock(b"CARGO.LOCK"));
        assert!(is_cargo_lock(b"a/Cargo.loc\xe2\x84\xaa"));
        assert!(!is_cargo_lock(b"cargo.lockx"));
        assert!(!is_cargo_lock(b"cargo.loc"));
        assert!(!is_cargo_lock(b"Cargo.lock/x"));
        assert!(!is_cargo_lock(b"xCargo.lock"));
        assert!(!is_cargo_lock(b"a/package-lock.json"));
    }

    fn claims(attrs: &[u8], path: &str) -> bool {
        HeadAttrs::parse(attrs).claims(path.as_bytes())
    }

    #[test]
    fn linguist_generated_claims_follow_the_last_matching_line() {
        let t = [
            (&b"*.pb.rs linguist-generated\n"[..], "a/b.pb.rs", true),
            (b"*.pb.rs linguist-generated\n", "a/b.rs", false),
            (
                b"vendor/** linguist-generated=true\n",
                "vendor/x/y.rs",
                true,
            ),
            (
                b"vendor/** linguist-generated=true\n",
                "src/vendor/x.rs",
                false,
            ),
            (b"a.rs linguist-generated=false\n", "a.rs", false),
            (b"a.rs linguist-generated=TRUE\n", "a.rs", false),
            (b"a.rs !linguist-generated\n", "a.rs", false),
            (b"a.rs -linguist-generated\n", "a.rs", false),
            // Last match wins, over lines and within one.
            (
                b"* linguist-generated\n*.keep -linguist-generated\n",
                "x.keep",
                false,
            ),
            (
                b"* linguist-generated\n*.keep -linguist-generated\n",
                "x.rs",
                true,
            ),
            (
                b"*.keep -linguist-generated\n* linguist-generated\n",
                "x.keep",
                true,
            ),
            (
                b"a.rs linguist-generated -linguist-generated\n",
                "a.rs",
                false,
            ),
            (
                b"a.rs -linguist-generated linguist-generated\n",
                "a.rs",
                true,
            ),
            // Other attributes on the line, other separators and line endings.
            (b"a.rs text linguist-generated eol=lf\n", "a.rs", true),
            (b"a.rs\tlinguist-generated\r\n", "a.rs", true),
            (b"  a.rs   linguist-generated  \n", "a.rs", true),
            (b"a.rs linguist-generated", "a.rs", true),
            // Not the attribute, or not a usable line.
            (b"a.rs linguist-generated-extra\n", "a.rs", false),
            (b"a.rs xlinguist-generated\n", "a.rs", false),
            (b"# a.rs linguist-generated\n", "a.rs", false),
            (
                b"[attr]generated linguist-generated\n",
                "[attr]generated",
                false,
            ),
            (b"\"a b.rs\" linguist-generated\n", "a b.rs", false),
            // A pattern that starts with a quote and is not a closed quoted
            // one is skipped as well, so the file named `"a` is not claimed.
            (b"\"a linguist-generated\n", "\"a", false),
            (b"\"a b.rs\" linguist-generated\n", "\"a", false),
            (b"!a.rs linguist-generated\n", "a.rs", false),
            (b"a.rs\n", "a.rs", false),
            (b"", "a.rs", false),
            // Case-sensitive, like git without core.ignorecase.
            (b"a.rs linguist-generated\n", "A.RS", false),
            // A glob with the most wildcards allowed.
            (
                b"a*b*c*d*e*f*g*h*i linguist-generated\n",
                "a1b2c3d4e5f6g7h8i",
                true,
            ),
        ];
        for (attrs, path, want) in t {
            assert_eq!(
                claims(attrs, path),
                want,
                "{:?} on {path}",
                String::from_utf8_lossy(attrs)
            );
        }
    }

    /// The bounds of the head attributes read (R49): 2,000 lines, 256 bytes and
    /// 8 wildcards for a glob. A line past a bound is ignored, and so are the
    /// claims past it.
    #[test]
    fn the_attributes_are_read_within_bounds() {
        let filler = |n: usize| "# filler\n".repeat(n);
        // Line 2000 counts, line 2001 does not.
        let at = |n: usize| format!("{}*.gen linguist-generated\n", filler(n - 1));
        assert!(claims(at(2000).as_bytes(), "x.gen"));
        assert!(!claims(at(2001).as_bytes(), "x.gen"));
        // A glob of 256 bytes counts, one of 257 does not.
        let glob = |len: usize| format!("{}x linguist-generated\n", "a".repeat(len - 1));
        assert!(claims(
            glob(256).as_bytes(),
            &format!("{}x", "a".repeat(255))
        ));
        assert!(!claims(
            glob(257).as_bytes(),
            &format!("{}x", "a".repeat(256))
        ));
        // Nine wildcards do not count.
        assert!(!claims(
            b"a*b*c*d*e*f*g*h*i*j linguist-generated\n",
            "a1b2c3d4e5f6g7h8i9j"
        ));
        // One enormous line is ignored, and quickly.
        let huge = vec![b'a'; 1_000_000];
        assert!(!HeadAttrs::parse(&huge).claims(b"a"));
    }

    /// The work of matching the claims is a unit of the meter: each line is a
    /// glob that costs its wildcards plus one, for each byte of the path plus
    /// one (R44).
    #[test]
    fn attribute_units_are_wildcards_plus_one_per_glob() {
        let attrs = HeadAttrs::parse(
            b"*.pb.rs linguist-generated\nvendor/** linguist-generated\nplain linguist-generated\n",
        );
        // 2 + 3 + 1 = 6 per byte of the path plus one.
        assert_eq!(attrs.units(9), 6 * 10);
        assert_eq!(HeadAttrs::parse(b"a.rs text\n").units(9), 0);
        assert_eq!(HeadAttrs::default().units(9), 0);
        assert_eq!(attrs.units(usize::MAX), u64::MAX, "saturates");
    }

    /// F6: a blob that is binary or an LFS pointer is unprovable and flags, by
    /// the checks and not by what the TOML parser happens to reject. It is read,
    /// so it is charged to the budget (reading and scanning it is work), but it
    /// is not parsed. A comment with a NUL is the case a parser may accept.
    #[test]
    fn a_binary_or_pointer_baseline_flags_and_is_charged_but_not_parsed() {
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 5\n",
            "a".repeat(64)
        );
        for (what, bytes) in [
            ("a NUL in a comment", b"# \0\n".to_vec()),
            ("an LFS pointer", pointer.into_bytes()),
        ] {
            let mut budget = LockBaselineBudget::new(1000);
            LOCK_PARSES.with(|c| c.set(0));
            assert!(empty_baseline_flag(&mut budget, Some(&bytes)), "{what}");
            assert_eq!(budget.used(), bytes.len() as u64, "{what}: charged");
            assert_eq!(LOCK_PARSES.with(|c| c.get()), 0, "{what}: not parsed");
        }
    }

    /// Bytes that were not read flag and cost nothing; a parsed comment is
    /// charged its size and holds no source.
    #[test]
    fn an_unread_baseline_flags_free_and_a_parsed_one_is_charged() {
        let mut budget = LockBaselineBudget::new(1000);
        assert!(empty_baseline_flag(&mut budget, None));
        assert_eq!(budget.used(), 0);
        assert!(!empty_baseline_flag(&mut budget, Some(b"# a comment\n")));
        assert_eq!(budget.used(), 12);
    }

    #[test]
    fn the_parse_budget_fits_up_to_its_cap_and_never_overflows() {
        let mut budget = LockBaselineBudget::new(10);
        assert!(budget.fits(10));
        assert!(!budget.fits(11));
        budget.charge(u64::MAX);
        budget.charge(u64::MAX);
        assert_eq!(budget.used(), u64::MAX, "saturates");
        assert!(!budget.fits(0));
    }
}
