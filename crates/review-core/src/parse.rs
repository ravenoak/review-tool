//! The parse verdict of one side of one file (ADR 0022, R54 to R60).
//!
//! One function parses one side of one file with tree-sitter and says whether it
//! parsed, was refused as a parse error, or was cut off by a bound. It keeps no
//! tree (R60). `parse_with` lends the tree of a clean parse to a closure and
//! drops it after (R62); a walk in that closure must use a `TreeCursor`, never
//! recursion, because a 1 MiB file reaches depth 524,289.
//!
//! The bound is counters only, never a clock (I5):
//!
//! * The input is served in `CHUNK_BYTES` pieces and the bytes served are counted.
//!   A lexer that re-scans calls the reader again, so the count measures lexer
//!   work. Past the cap the reader returns nothing, which ends the lexing.
//! * A logger flags the four C core messages that mark the start of error
//!   recovery. The logger cannot cancel a parse, so the progress callback (at most
//!   100 parser actions later) returns `Break`.
//! * The progress callback counts itself, as a safety net.
//!
//! Measured on macOS arm64 in a debug build (the C is compiled at the profile's
//! optimization level, and no `opt-level` override was needed): repeated `~in `
//! and `\t=~` at 1 MiB stop in under 10 ms; Rust `r#"` at 1 MiB stops at the
//! served-bytes cap (12.6 MB served, 0 callbacks) in 1.5 s; valid `1+1+...+1`
//! 1 MiB (tree depth 524,289) takes 2.8 s in Python and 3.7 s in Rust, and
//! `x = [[[...]]]` 1 MiB 5.5 s. The whole module's tests take about 15 s. Release
//! times are in the spike record.
//!
//! The logger and the progress callback run in `extern "C"` frames: a panic in
//! either aborts the process. Both use `Cell` and atomics, saturating arithmetic
//! and `starts_with`, and nothing that can panic.
use std::cell::Cell;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tree_sitter::{ParseOptions, Parser, Tree};

use crate::model::Reason;
use crate::model::language::Language;

/// The size of one piece of input. The bytes served depend on it, so it is part
/// of the bound's definition and a constant.
pub(crate) const CHUNK_BYTES: usize = 4096;

/// The largest side that is parsed: 1 MiB, the default `max_blob_bytes`. A larger
/// side (a caller raised the blob cap) gets `Budget(SideTooLarge)` and no parse
/// (F4, R54): one parse takes up to 649 MiB of memory for each MiB of input
/// (measured in the spike), and a constant here keeps that out of the options.
pub(crate) const MAX_PARSE_SIDE_BYTES: usize = 1024 * 1024;

/// The prefixes of the C core's log messages that mark error recovery
/// (`parser.c`: `skip_token symbol:..`, `recover_to_previous state:..`,
/// `recover_with_missing symbol:..`, `skip_unrecognized_character`). Not
/// `recover_eof` and not `detect_error`: both are logged for valid files. The
/// text is not an API, so the crates are pinned with `=` and a test per bump
/// (`recovery_rule_fires_on_the_four_messages`).
pub(crate) const RECOVERY_MESSAGES: [&str; 4] = [
    "skip_token",
    "recover_to_previous",
    "recover_with_missing",
    "skip_unrecognized_character",
];

/// Whether a log message of the C core marks the start of error recovery. The
/// logger calls this in an `extern "C"` frame: it must never panic.
pub(crate) fn is_recovery_message(message: &str) -> bool {
    RECOVERY_MESSAGES.iter().any(|m| message.starts_with(m))
}

/// The caps of one parse, as a function of the input length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Bytes served may reach `len * read_factor + read_slack`.
    pub read_factor: u64,
    pub read_slack: u64,
    /// Callbacks may reach `len / callback_divisor + callback_slack`.
    pub callback_divisor: u64,
    pub callback_slack: u64,
}

impl Limits {
    /// R54: served bytes `8 * len + 4 MiB`, callbacks `len / 8 + 1024`.
    pub(crate) const DEFAULT: Limits = Limits {
        read_factor: 8,
        read_slack: 4 * 1024 * 1024,
        callback_divisor: 8,
        callback_slack: 1024,
    };

    fn read_cap(&self, len: u64) -> u64 {
        len.saturating_mul(self.read_factor)
            .saturating_add(self.read_slack)
    }

    fn callback_cap(&self, len: u64) -> u64 {
        len.checked_div(self.callback_divisor)
            .unwrap_or(0)
            .saturating_add(self.callback_slack)
    }
}

/// Why a file is a parse error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    /// The C core started error recovery and the parse was stopped.
    Recovery,
    /// The parse finished and the tree has an `ERROR` or `MISSING` node.
    TreeError,
    /// No parse could be made (a grammar that did not load).
    Internal,
}

/// Which bound stopped the parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BudgetKind {
    ReadBytes,
    Callbacks,
    /// The side is over `MAX_PARSE_SIDE_BYTES`: nothing was parsed.
    SideTooLarge,
}

/// The answer for one side of one file (R55).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Clean,
    Error(ErrorKind),
    Budget(BudgetKind),
}

impl Verdict {
    /// The reason a file gets for this verdict (R55): an error is `parse_error`
    /// and a bound is `parse_budget_exceeded`. A clean parse gives none.
    pub(crate) fn reason(self) -> Option<Reason> {
        match self {
            Verdict::Clean => None,
            Verdict::Error(_) => Some(Reason::ParseError),
            Verdict::Budget(_) => Some(Reason::ParseBudgetExceeded),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// What the parses of this thread did, so that a test of the engine can show
    /// which sides were parsed, and the work they did, without timing: the sides
    /// parsed, their bytes, and the sums of the bytes served and the callbacks.
    pub(crate) static PARSES: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PARSED_BYTES: Cell<u64> = const { Cell::new(0) };
    pub(crate) static SERVED_TOTAL: Cell<u64> = const { Cell::new(0) };
    pub(crate) static CALLBACKS_TOTAL: Cell<u64> = const { Cell::new(0) };
}

/// What a parse counted, for tests: the same input gives the same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counters {
    pub served: u64,
    pub callbacks: u64,
    /// The end byte of the root node, or 0 when no tree came back. Measured: it
    /// equals the input length for every input tried (clean, and with errors), but
    /// no code relies on that. The tests use it to tell the tree of one document
    /// from the tree of another.
    pub root_end_byte: usize,
    pub recovery_seen: bool,
}

/// The verdict from what one parse saw, in the order of R55: the served-bytes
/// cap, then the callback cap (both a budget), then a recovery stop, then the
/// tree. `tree_error` is `None` when no tree came back (the parse was
/// cancelled for a reason that none of the flags names).
fn decide(
    read_over: bool,
    callbacks_over: bool,
    recovery: bool,
    tree_error: Option<bool>,
) -> Verdict {
    if read_over {
        Verdict::Budget(BudgetKind::ReadBytes)
    } else if callbacks_over {
        Verdict::Budget(BudgetKind::Callbacks)
    } else if recovery {
        Verdict::Error(ErrorKind::Recovery)
    } else {
        match tree_error {
            None => Verdict::Error(ErrorKind::Internal),
            Some(true) => Verdict::Error(ErrorKind::TreeError),
            Some(false) => Verdict::Clean,
        }
    }
}

/// The next piece of input from `rest`: at most `CHUNK_BYTES`, ending on a
/// character boundary of UTF-8 text, so the C lexer never gets half a
/// character and never has to ask again at the same offset for the rest of it
/// (F1: a lexer that asks again after the served-bytes cap ended the reader got
/// an empty chunk where it expected bytes, and read through a null pointer).
/// A piece is never empty while `rest` is not: if the first character is longer
/// than the piece, the piece is that one character.
///
/// `rest` is UTF-8 (the caller checked), so a continuation byte (`10xxxxxx`)
/// marks the inside of a character. Never panics: `get` only.
fn next_chunk(rest: &[u8]) -> &[u8] {
    chunk_of(rest, CHUNK_BYTES)
}

/// `next_chunk` with the size given, so a test can use a size below the length
/// of a character.
fn chunk_of(rest: &[u8], max: usize) -> &[u8] {
    let is_inside = |i: usize| rest.get(i).is_some_and(|b| b & 0xC0 == 0x80);
    let mut end = rest.len().min(max);
    while end > 0 && is_inside(end) {
        end -= 1;
    }
    if end == 0 && !rest.is_empty() {
        end = 1;
        while is_inside(end) {
            end += 1;
        }
    }
    rest.get(..end).unwrap_or_default()
}

/// One tree-sitter parser with the flag its logger sets.
struct Entry {
    parser: Parser,
    recovery: Arc<AtomicBool>,
}

impl Entry {
    fn new(lang: Language) -> Option<Entry> {
        let grammar = match lang {
            Language::Python => tree_sitter_python::LANGUAGE,
            Language::Rust => tree_sitter_rust::LANGUAGE,
        };
        let mut parser = Parser::new();
        parser.set_language(&grammar.into()).ok()?;
        let recovery = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&recovery);
        parser.set_logger(Some(Box::new(move |_, message| {
            if is_recovery_message(message) {
                seen.store(true, Ordering::Relaxed);
            }
        })));
        Some(Entry { parser, recovery })
    }
}

/// One parser per language, each built on first use and reused for every file.
/// A parse that was cancelled resets its parser, so a file never sees the
/// leftovers of another.
#[derive(Default)]
pub(crate) struct Parsers {
    python: Option<Entry>,
    rust: Option<Entry>,
}

impl Parsers {
    pub(crate) fn new() -> Parsers {
        Parsers::default()
    }

    fn entry(&mut self, lang: Language) -> Option<&mut Entry> {
        let slot = match lang {
            Language::Python => &mut self.python,
            Language::Rust => &mut self.rust,
        };
        if slot.is_none() {
            *slot = Entry::new(lang);
        }
        slot.as_mut()
    }

    /// The verdict for `src`, which the caller has checked is UTF-8.
    #[cfg(test)]
    pub(crate) fn check(&mut self, lang: Language, src: &[u8]) -> Verdict {
        self.check_counted(lang, src).0
    }

    #[cfg(test)]
    pub(crate) fn check_counted(&mut self, lang: Language, src: &[u8]) -> (Verdict, Counters) {
        self.check_with(lang, src, Limits::DEFAULT)
    }

    #[cfg(test)]
    pub(crate) fn check_with(
        &mut self,
        lang: Language,
        src: &[u8],
        limits: Limits,
    ) -> (Verdict, Counters) {
        let (verdict, counters, _) = self.parse_with(lang, src, limits, |_| ());
        (verdict, counters)
    }

    /// `check_with`, and on `Verdict::Clean` the answer of `f` on the tree (R62).
    /// `f` runs once, after the `has_error` check, and the tree is dropped when it
    /// returns: the tree is visible only inside the closure. `R` cannot borrow
    /// it, so a closure that returns a node (`|t| t.root_node()`) does not
    /// compile, but `Tree` is `Clone`, so `|t| t.clone()` does. The engine's
    /// closures return plain data only; review and the type of `R` at the one
    /// engine caller keep it so, and the compiler does not. The closure adds no
    /// parse, no bytes served and no callbacks, so R56 charges the side once. Any
    /// walk inside `f` must be iterative (R60).
    pub(crate) fn parse_with<R>(
        &mut self,
        lang: Language,
        src: &[u8],
        limits: Limits,
        f: impl FnOnce(&Tree) -> R,
    ) -> (Verdict, Counters, Option<R>) {
        let none = Counters {
            served: 0,
            callbacks: 0,
            root_end_byte: 0,
            recovery_seen: false,
        };
        // Over the side cap nothing is parsed, so no memory goes to a tree of
        // a side of any size a caller lets in (F4).
        if src.len() > MAX_PARSE_SIDE_BYTES {
            return (Verdict::Budget(BudgetKind::SideTooLarge), none, None);
        }
        // The reader serves whole characters, and says so only for UTF-8: a
        // source that is not never reaches it. The engine checks first
        // (`non_utf8`); this is the guarantee that does not rest on the caller.
        if std::str::from_utf8(src).is_err() {
            return (Verdict::Error(ErrorKind::Internal), none, None);
        }
        let Some(entry) = self.entry(lang) else {
            return (Verdict::Error(ErrorKind::Internal), none, None);
        };
        entry.recovery.store(false, Ordering::Relaxed);
        let len = u64::try_from(src.len()).unwrap_or(u64::MAX);
        let (read_cap, callback_cap) = (limits.read_cap(len), limits.callback_cap(len));
        let served = Cell::new(0u64);
        let callbacks = Cell::new(0u64);
        let read_over = Cell::new(false);
        let callbacks_over = Cell::new(false);
        // The reader. Past the cap it returns nothing, which ends the lexing:
        // the progress callback may never come inside one slow token.
        let mut input = |offset: usize, _: tree_sitter::Point| -> &[u8] {
            if served.get() >= read_cap {
                read_over.set(true);
                return &[];
            }
            let chunk = next_chunk(src.get(offset..).unwrap_or_default());
            served.set(served.get().saturating_add(chunk.len() as u64));
            chunk
        };
        let recovery = &entry.recovery;
        let mut progress = |_: &tree_sitter::ParseState| -> ControlFlow<()> {
            callbacks.set(callbacks.get().saturating_add(1));
            if callbacks.get() > callback_cap {
                callbacks_over.set(true);
                return ControlFlow::Break(());
            }
            if read_over.get() || recovery.load(Ordering::Relaxed) {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        };
        let tree = entry.parser.parse_with_options(
            &mut input,
            None,
            Some(ParseOptions::new().progress_callback(&mut progress)),
        );
        let root_end_byte = tree.as_ref().map_or(0, |t| t.root_node().end_byte());
        let has_error = tree.as_ref().is_some_and(|t| t.root_node().has_error());
        // After a cancelled parse the next `parse` would resume it.
        if tree.is_none() {
            entry.parser.reset();
        }
        let recovery_seen = entry.recovery.load(Ordering::Relaxed);
        let verdict = decide(
            read_over.get(),
            callbacks_over.get(),
            recovery_seen,
            tree.is_some().then_some(has_error),
        );
        #[cfg(test)]
        {
            PARSES.with(|c| c.set(c.get() + 1));
            PARSED_BYTES.with(|c| c.set(c.get() + len));
            SERVED_TOTAL.with(|c| c.set(c.get() + served.get()));
            CALLBACKS_TOTAL.with(|c| c.set(c.get() + callbacks.get()));
        }
        let counters = Counters {
            served: served.get(),
            callbacks: callbacks.get(),
            root_end_byte,
            recovery_seen,
        };
        // Only a clean tree is read, and it is dropped here (R60, R62).
        let result = if verdict == Verdict::Clean {
            tree.as_ref().map(f)
        } else {
            None
        };
        drop(tree);
        (verdict, counters, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    /// `len` bytes of `unit` repeated (the units here are ASCII).
    fn repeat(unit: &str, len: usize) -> Vec<u8> {
        unit.repeat(len / unit.len() + 1).as_bytes()[..len].to_vec()
    }

    /// `prefix`, `unit` n times, `last`, then `suffix`: a deep chain.
    fn chain(prefix: &str, unit: &str, n: usize, last: &str, suffix: &str) -> Vec<u8> {
        format!("{prefix}{}{last}{suffix}", unit.repeat(n)).into_bytes()
    }

    /// `x = [[[...]]]`, `n` deep.
    fn brackets(n: usize) -> Vec<u8> {
        let mut v = b"x = ".to_vec();
        v.extend(std::iter::repeat_n(b'[', n));
        v.extend(std::iter::repeat_n(b']', n));
        v.push(b'\n');
        v
    }

    /// Operators in a chain of exactly `MAX_PARSE_SIDE_BYTES` bytes (F4: the cap
    /// is 1 MiB, so the chain that had 524,288 operators, one byte over it, has
    /// one fewer): `1+1+...+1\n` is `2 * DEEP + 2` bytes.
    const DEEP: usize = 524_287;
    /// The same for Rust inside `fn f() { let x = ...; }\n` (17 + 1 + 4 bytes
    /// around the chain).
    const DEEP_RS: usize = 524_277;

    /// The verdict, with the counters held to the bound of R54: served bytes
    /// within `8 * len + 4 MiB` and one chunk, callbacks within `len / 8 + 1024`
    /// and one. No clock: a bound that failed would show as a count.
    fn bounded(name: &str, lang: Language, src: &[u8], want: Verdict) -> Counters {
        let (verdict, c) = Parsers::new().check_counted(lang, src);
        assert_eq!(verdict, want, "{name}: {c:?}");
        let len = src.len() as u64;
        assert!(
            c.served <= 8 * len + 4 * MIB as u64 + CHUNK_BYTES as u64,
            "{name}: served {}",
            c.served
        );
        assert!(
            c.callbacks <= len / 8 + 1025,
            "{name}: callbacks {}",
            c.callbacks
        );
        c
    }

    /// R55: an error is `parse_error`, a bound is `parse_budget_exceeded`, and a
    /// clean parse has no reason.
    #[test]
    fn a_verdict_maps_to_its_reason() {
        assert_eq!(Verdict::Clean.reason(), None);
        for kind in [
            ErrorKind::Recovery,
            ErrorKind::TreeError,
            ErrorKind::Internal,
        ] {
            assert_eq!(Verdict::Error(kind).reason(), Some(Reason::ParseError));
        }
        for kind in [
            BudgetKind::ReadBytes,
            BudgetKind::Callbacks,
            BudgetKind::SideTooLarge,
        ] {
            assert_eq!(
                Verdict::Budget(kind).reason(),
                Some(Reason::ParseBudgetExceeded)
            );
        }
    }

    #[test]
    fn every_grammar_loads() {
        // A grammar that does not load (an ABI mismatch after a bump) is
        // `Internal`; it must not happen.
        let mut parsers = Parsers::new();
        for lang in [Language::Python, Language::Rust] {
            assert!(parsers.entry(lang).is_some(), "{lang:?}");
            assert_eq!(parsers.check(lang, b""), Verdict::Clean, "{lang:?}");
        }
    }

    #[test]
    fn valid_python_and_rust_are_clean() {
        let py: &[&[u8]] = &[
            b"x = 1\n",
            b"import os\n\n\ndef f(a, b=2):\n    return [a, b, {'k': (1, 2)}]\n\n\nclass C:\n    pass\n",
            // `recover_eof` is logged for this valid input: it is not in the
            // rule, and a rule that had it would reject the file.
            &brackets(1000),
        ];
        let rs: &[&[u8]] = &[
            b"fn main() {\n    let v = vec![1, 2, 3];\n    println!(\"{:?}\", v);\n}\n",
            b"use std::fmt;\n\npub struct S<'a> {\n    pub name: &'a str,\n}\n\nimpl<'a> S<'a> {\n    fn n(&self) -> usize { self.name.len() }\n}\n",
        ];
        let mut parsers = Parsers::new();
        for src in py {
            let (v, c) = parsers.check_counted(Language::Python, src);
            assert_eq!(v, Verdict::Clean, "{}", String::from_utf8_lossy(src));
            assert!(!c.recovery_seen);
        }
        for src in rs {
            let (v, c) = parsers.check_counted(Language::Rust, src);
            assert_eq!(v, Verdict::Clean, "{}", String::from_utf8_lossy(src));
            assert!(!c.recovery_seen);
        }
    }

    #[test]
    fn syntax_errors_are_parse_errors() {
        let mut parsers = Parsers::new();
        for (lang, src) in [
            (Language::Python, &b"def b(:\n    pass\n"[..]),
            (Language::Python, b"x = ("),
            (Language::Rust, b"fn a( {"),
            (Language::Rust, b"fn a() {}\nfn b( {\nfn c() {}\n"),
        ] {
            let v = parsers.check(lang, src);
            assert!(
                matches!(
                    v,
                    Verdict::Error(ErrorKind::Recovery | ErrorKind::TreeError)
                ),
                "{lang:?} {}: {v:?}",
                String::from_utf8_lossy(src)
            );
        }
    }

    /// An error the C core finds only at the end logs no recovery message, so the
    /// verdict comes from the tree (`has_error`).
    #[test]
    fn a_tree_with_an_error_and_no_recovery_is_a_parse_error() {
        let src = repeat("m!{", 24);
        let (v, c) = Parsers::new().check_counted(Language::Rust, &src);
        assert_eq!(v, Verdict::Error(ErrorKind::TreeError), "{c:?}");
        assert!(!c.recovery_seen);
    }

    /// Review Focus 1: repeated `~in ` and `\t=~` (and a token soup) stop at the
    /// first sign of recovery with small counters, at 4 to 8 KiB and at 1 MiB.
    /// Unbounded these ran 3.8 s at 4 KiB (`\t=~`) and hours at 1 MiB (`~in `).
    #[test]
    fn hostile_inputs_that_start_recovery_stop_at_once() {
        let cases: Vec<(&str, Language, Vec<u8>)> = vec![
            ("py ~in 4k", Language::Python, repeat("~in ", 4 * 1024)),
            ("py ~in 8k", Language::Python, repeat("~in ", 8 * 1024)),
            ("py ~in 1M", Language::Python, repeat("~in ", MIB)),
            ("py tab=~ 4k", Language::Python, repeat("\t=~", 4 * 1024)),
            ("py tab=~ 8k", Language::Python, repeat("\t=~", 8 * 1024)),
            ("py tab=~ 1M", Language::Python, repeat("\t=~", MIB)),
            ("py ]|| 1M", Language::Python, repeat("]||", MIB)),
            ("rs ]|| 1M", Language::Rust, repeat("]||", MIB)),
        ];
        for (name, lang, src) in &cases {
            let c = bounded(name, *lang, src, Verdict::Error(ErrorKind::Recovery));
            assert!(c.recovery_seen, "{name}");
            assert!(
                c.served <= 4 * CHUNK_BYTES as u64 && c.callbacks <= 8,
                "{name}: {c:?}"
            );
        }
    }

    /// Review Focus 2: `r#"` repeated is quadratic inside one token. At 64 KiB the
    /// recovery rule stops it; at 1 MiB the callback never comes (0 callbacks) and
    /// the served-bytes cap ends the lexing. Unbounded, 1 MiB took over 90 s.
    #[test]
    fn a_rust_raw_string_flood_stops_at_the_served_bytes_cap() {
        let src = repeat("r#\"", 64 * 1024);
        bounded(
            "rs r#\" 64k",
            Language::Rust,
            &src,
            Verdict::Error(ErrorKind::Recovery),
        );
        let src = repeat("r#\"", MIB);
        let c = bounded(
            "rs r#\" 1M",
            Language::Rust,
            &src,
            Verdict::Budget(BudgetKind::ReadBytes),
        );
        let cap = Limits::DEFAULT.read_cap(src.len() as u64);
        assert!(c.served >= cap, "stopped at the cap: {c:?}");
    }

    /// A long valid prefix and then an error: stopped at the first callback after
    /// the error, not at the end of the file.
    #[test]
    fn an_error_after_a_long_valid_prefix_is_a_recovery_stop() {
        let src = chain("", "1+", 128 * 1024, "1+", "\n");
        bounded(
            "py prefix",
            Language::Python,
            &src,
            Verdict::Error(ErrorKind::Recovery),
        );
    }

    /// Review Focus 3: valid but extremely deep input parses and drops. The
    /// tree is not walked here (R60).
    #[test]
    fn deep_valid_input_is_clean() {
        bounded(
            "py [[[",
            Language::Python,
            &brackets(MIB / 2 - 4),
            Verdict::Clean,
        );
        let src = chain("fn f() { let x = ", "1+", DEEP_RS, "1", "; }\n");
        assert_eq!(src.len(), MAX_PARSE_SIDE_BYTES);
        bounded("rs 1+1", Language::Rust, &src, Verdict::Clean);
    }

    /// Review Focus 3: the same on a 2 MiB thread stack, for the parse and for
    /// the drop of a tree 524,289 deep. Three shapes: a Python chain and a Rust
    /// chain of `1+1+...`, and Python `x = [[[...]]]` (524,285 deep, the most
    /// that fits the 1 MiB side cap with its `x = ` and a newline). The parse
    /// and the drop of each happen on the small stack.
    #[test]
    fn deep_valid_input_parses_and_drops_on_a_two_mebibyte_stack() {
        let cases: [(&'static str, Language, Vec<u8>); 3] = [
            ("py 1+1", Language::Python, chain("", "1+", DEEP, "1", "\n")),
            (
                "rs 1+1",
                Language::Rust,
                chain("fn f() { let x = ", "1+", DEEP_RS, "1", "; }\n"),
            ),
            ("py [[[", Language::Python, brackets(524_285)),
        ];
        for (what, lang, src) in cases {
            assert!(src.len() <= MAX_PARSE_SIDE_BYTES, "{what}");
            let h = std::thread::Builder::new()
                .stack_size(2 * MIB)
                .spawn(move || bounded(what, lang, &src, Verdict::Clean))
                .expect("spawns");
            let c = h
                .join()
                .unwrap_or_else(|_| panic!("{what}: stack overflow"));
            assert!(c.root_end_byte > 0, "{what}");
        }
    }

    /// Review Focus 4: a parse that was cancelled leaves nothing for the next
    /// file on the same parser. Without `reset()` the next `parse` resumes the
    /// cancelled one and returns the tree of the old document.
    #[test]
    fn a_cancelled_parse_does_not_leak_into_the_next_file() {
        let fresh = Parsers::new().check_counted(Language::Python, b"x = 1\n");
        assert_eq!(fresh.0, Verdict::Clean);
        let mut parsers = Parsers::new();
        let hostile = repeat("~in ", 64 * 1024);
        let (v, c) = parsers.check_counted(Language::Python, &hostile);
        assert_eq!(v, Verdict::Error(ErrorKind::Recovery));
        assert_eq!(c.root_end_byte, 0, "cancelled: no tree");
        let after = parsers.check_counted(Language::Python, b"x = 1\n");
        assert_eq!(after.0, Verdict::Clean);
        assert_eq!(after.1.root_end_byte, fresh.1.root_end_byte);
        assert_eq!(
            after, fresh,
            "the same verdict and counters as a fresh parser"
        );
        // The same after a read-cap stop, which leaves a tree and no cancel.
        let flood = repeat("r#\"", MIB);
        let (v, _) = parsers.check_counted(Language::Rust, &flood);
        assert_eq!(v, Verdict::Budget(BudgetKind::ReadBytes));
        let fresh = Parsers::new().check_counted(Language::Rust, b"fn a() {}\n");
        assert_eq!(fresh.0, Verdict::Clean);
        assert_eq!(parsers.check_counted(Language::Rust, b"fn a() {}\n"), fresh);
    }

    /// The abort point is the same every time: on a fresh parser, on a reused one
    /// and on another thread.
    #[test]
    fn the_same_input_gives_the_same_counters() {
        let valid = repeat("def f(x):\n    return x + 1\n\n", 100_000);
        let cases: Vec<(Language, Vec<u8>)> = vec![
            (Language::Python, repeat("~in ", 8 * 1024)),
            (Language::Python, valid),
            (Language::Rust, repeat("r#\"", 64 * 1024)),
        ];
        for (lang, src) in cases {
            let first = Parsers::new().check_counted(lang, &src);
            let mut reused = Parsers::new();
            for _ in 0..3 {
                assert_eq!(reused.check_counted(lang, &src), first, "{lang:?} reused");
                assert_eq!(Parsers::new().check_counted(lang, &src), first, "{lang:?}");
            }
            let copy = src.clone();
            let other = std::thread::spawn(move || Parsers::new().check_counted(lang, &copy))
                .join()
                .expect("thread");
            assert_eq!(other, first, "{lang:?} on another thread");
        }
    }

    /// Each cap alone gives its own budget on a valid file, and the served-bytes
    /// cap is the first (R55).
    #[test]
    fn read_cap_and_callback_cap_each_give_their_budget() {
        let src = repeat("def f(x):\n    return x + 1\n\n", 100_000);
        let roomy = Limits::DEFAULT;
        let mut parsers = Parsers::new();
        assert_eq!(
            parsers.check_with(Language::Python, &src, roomy).0,
            Verdict::Clean
        );

        let read = Limits {
            read_factor: 0,
            read_slack: 8192,
            ..roomy
        };
        let (v, c) = parsers.check_with(Language::Python, &src, read);
        assert_eq!(v, Verdict::Budget(BudgetKind::ReadBytes), "{c:?}");
        assert!(
            (8192..8192 + CHUNK_BYTES as u64).contains(&c.served),
            "{c:?}"
        );

        let calls = Limits {
            callback_divisor: 0,
            callback_slack: 3,
            ..roomy
        };
        let (v, c) = parsers.check_with(Language::Python, &src, calls);
        assert_eq!(v, Verdict::Budget(BudgetKind::Callbacks), "{c:?}");
        assert_eq!(c.callbacks, 4, "stopped at the callback past the cap");

        // And the parser is fine afterwards.
        assert_eq!(
            parsers.check_with(Language::Python, &src, roomy).0,
            Verdict::Clean
        );
    }

    /// R55: the order of the verdict. Each row is (served-bytes cap hit, callback
    /// cap hit, recovery seen, tree: none or has an error) and the verdict.
    #[test]
    fn the_verdict_follows_the_order_of_r55() {
        use BudgetKind::{Callbacks, ReadBytes};
        use ErrorKind::{Internal, Recovery, TreeError};
        let table = [
            (true, true, true, Some(true), Verdict::Budget(ReadBytes)),
            (true, false, false, Some(false), Verdict::Budget(ReadBytes)),
            (true, false, true, None, Verdict::Budget(ReadBytes)),
            (false, true, true, Some(true), Verdict::Budget(Callbacks)),
            (false, true, false, None, Verdict::Budget(Callbacks)),
            (false, false, true, None, Verdict::Error(Recovery)),
            (false, false, true, Some(false), Verdict::Error(Recovery)),
            (false, false, false, Some(true), Verdict::Error(TreeError)),
            (false, false, false, None, Verdict::Error(Internal)),
            (false, false, false, Some(false), Verdict::Clean),
        ];
        for (read, calls, recovery, tree, want) in table {
            assert_eq!(
                decide(read, calls, recovery, tree),
                want,
                "{read} {calls} {recovery} {tree:?}"
            );
        }
    }

    #[test]
    fn the_limits_are_the_documented_constants() {
        assert_eq!(CHUNK_BYTES, 4096);
        assert_eq!(
            Limits::DEFAULT,
            Limits {
                read_factor: 8,
                read_slack: 4 * 1024 * 1024,
                callback_divisor: 8,
                callback_slack: 1024
            }
        );
        assert_eq!(Limits::DEFAULT.read_cap(10), 80 + 4 * 1024 * 1024);
        assert_eq!(Limits::DEFAULT.callback_cap(80), 10 + 1024);
        assert_eq!(Limits::DEFAULT.read_cap(u64::MAX), u64::MAX);
        assert_eq!(
            RECOVERY_MESSAGES,
            [
                "skip_token",
                "recover_to_previous",
                "recover_with_missing",
                "skip_unrecognized_character"
            ]
        );
    }

    /// The guard for a tree-sitter bump (R54): the rule reads the text of the C
    /// core's log messages. A known-bad input must set the flag, a valid one
    /// (including the `recover_eof` case) must not.
    #[test]
    fn recovery_rule_fires_on_the_four_messages() {
        for m in [
            "skip_token symbol:identifier",
            "recover_to_previous state:12, depth:3",
            "recover_with_missing symbol:)",
            "skip_unrecognized_character",
        ] {
            assert!(is_recovery_message(m), "{m}");
        }
        for m in [
            "recover_eof",
            "detect_error lookahead:identifier",
            "lexed_lookahead sym:identifier, size:1",
            "consume character:'a'",
            "",
        ] {
            assert!(!is_recovery_message(m), "{m}");
        }
        let mut parsers = Parsers::new();
        for (lang, src) in [
            (Language::Python, &b"def b(:\n    pass\n"[..]),
            (Language::Python, b"a b c\n"),
            (Language::Rust, b"fn a( {"),
            (Language::Rust, b"struct S {"),
        ] {
            let (_, c) = parsers.check_counted(lang, src);
            assert!(c.recovery_seen, "{lang:?} {}", String::from_utf8_lossy(src));
        }
        for (lang, src) in [
            (Language::Python, brackets(1000)),
            (Language::Python, b"x = 1\n".to_vec()),
            (Language::Rust, b"fn a() {}\n".to_vec()),
        ] {
            let (_, c) = parsers.check_counted(lang, &src);
            assert!(!c.recovery_seen, "{lang:?}");
        }
    }

    // ---- F1: chunks end on character boundaries ----

    /// A chunk is never empty while input is left, is at most the size (or one
    /// whole character when the size is smaller than the character), and holds
    /// whole characters.
    #[test]
    fn chunks_end_on_character_boundaries() {
        let text = "a\u{e9}\u{20ac}\u{1F600}b";
        let bytes = text.as_bytes();
        for max in 1..=12 {
            let mut offset = 0;
            while offset < bytes.len() {
                let chunk = chunk_of(&bytes[offset..], max);
                assert!(!chunk.is_empty(), "max {max} offset {offset}");
                assert!(std::str::from_utf8(chunk).is_ok(), "max {max} {chunk:?}");
                let first = std::str::from_utf8(chunk).unwrap().chars().next().unwrap();
                assert!(chunk.len() <= max.max(first.len_utf8()), "max {max}");
                offset += chunk.len();
            }
            assert_eq!(offset, bytes.len());
        }
        assert_eq!(chunk_of(b"", 4096), b"");
        assert_eq!(chunk_of(&vec![b'a'; 5000], 4096).len(), 4096);
        // A character that starts before the end of the piece and ends after
        // it moves to the next piece.
        let mut s = vec![b'a'; 4095];
        s.extend("\u{e9}b".bytes());
        assert_eq!(next_chunk(&s).len(), 4095);
        assert_eq!(next_chunk(&s[4095..]), "\u{e9}b".as_bytes());
    }

    /// F1, repro 2: the first piece would end inside `\u{e9}`. The lexer then
    /// asked again at the same offset, the served-bytes cap had been reached, the
    /// reader gave nothing, and the C code read through a null pointer. Now the
    /// piece ends before the character, and the cap is a verdict.
    #[test]
    fn a_chunk_that_would_end_inside_a_character_does_not_crash_at_the_cap() {
        let mut src = b"x = '".to_vec();
        src.extend(std::iter::repeat_n(b'a', 4090));
        src.extend("\u{e9}'\n".bytes());
        assert_eq!(
            &src[4095..4097],
            "\u{e9}".as_bytes(),
            "it straddles byte 4096"
        );
        let limits = Limits {
            read_factor: 0,
            read_slack: 1,
            ..Limits::DEFAULT
        };
        let (v, c) = Parsers::new().check_with(Language::Python, &src, limits);
        assert_eq!(v, Verdict::Budget(BudgetKind::ReadBytes), "{c:?}");
        assert_eq!(c.served, 4095, "the piece stops before the character");
    }

    /// F1, repro 1: a flood of `r#"` and an emoji. With default limits the
    /// served-bytes cap ends it (it was a segmentation fault at 300,000 bytes
    /// and more). The verdict is `Budget(ReadBytes)` with counters in the bound
    /// of R54.
    #[test]
    fn an_emoji_flood_stops_at_the_served_bytes_cap() {
        for len in [300_000, 600_000, MIB] {
            let src = "r#\"\u{1F600}".repeat(len / 7).into_bytes();
            let c = bounded(
                "rs emoji flood",
                Language::Rust,
                &src,
                Verdict::Budget(BudgetKind::ReadBytes),
            );
            let cap = Limits::DEFAULT.read_cap(src.len() as u64);
            assert!(c.served >= cap, "stopped at the cap: {c:?}");
        }
    }

    /// A source that is not UTF-8 is never parsed: the reader's guarantee does
    /// not rest on the caller having checked.
    #[test]
    fn invalid_utf8_is_an_internal_error_and_serves_nothing() {
        let mut parsers = Parsers::new();
        for (lang, src) in [
            (Language::Python, &b"x = '\xff'\n"[..]),
            (Language::Python, b"x = '\xc3'"),
            (Language::Rust, b"fn a() {}\n\xe2\x82"),
        ] {
            let (v, c) = parsers.check_counted(lang, src);
            assert_eq!(v, Verdict::Error(ErrorKind::Internal), "{src:?}");
            assert_eq!((c.served, c.callbacks, c.root_end_byte), (0, 0, 0));
        }
        // And the parser is fine afterwards.
        assert_eq!(parsers.check(Language::Python, b"x = 1\n"), Verdict::Clean);
    }

    /// A character of 2, 3 and 4 bytes on every 4,096-byte boundary, in every
    /// alignment, in a valid Python and a valid Rust file: clean, the same
    /// counters twice, and the bytes served at least the length and at most
    /// twice it and a piece.
    #[test]
    fn a_multibyte_character_on_every_chunk_boundary_is_clean() {
        let units = ["\u{e9}", "\u{20ac}", "\u{1F600}"];
        let mut parsers = Parsers::new();
        for unit in units {
            for pad in 0..4 {
                let body = unit.repeat(3000);
                let pad = "a".repeat(pad);
                let py = format!("x = '{pad}{body}'\n").into_bytes();
                let rs = format!("const X: &str = \"{pad}{body}\";\n").into_bytes();
                for (lang, src) in [(Language::Python, py), (Language::Rust, rs)] {
                    let first = parsers.check_counted(lang, &src);
                    assert_eq!(first.0, Verdict::Clean, "{lang:?} {unit:?} {first:?}");
                    assert_eq!(parsers.check_counted(lang, &src), first);
                    let len = src.len() as u64;
                    assert!(
                        (len..=2 * len + CHUNK_BYTES as u64).contains(&first.1.served),
                        "{lang:?} {unit:?}: {} served for {len}",
                        first.1.served
                    );
                    assert_eq!(first.1.root_end_byte as u64, len);
                }
            }
        }
    }

    // ---- F4: one side is at most 1 MiB ----

    /// A side of exactly 1 MiB is parsed; one byte more is not, and nothing is
    /// served or counted for it.
    #[test]
    fn a_side_over_one_mebibyte_is_not_parsed() {
        assert_eq!(MAX_PARSE_SIDE_BYTES, MIB);
        // 8 bytes of valid Python, so the cut at 1 MiB is on a line.
        let mut src = "x  = 1 \n".repeat(MIB / 8).into_bytes();
        assert_eq!(src.len(), MAX_PARSE_SIDE_BYTES);
        let (v, c) = Parsers::new().check_counted(Language::Python, &src);
        assert_eq!(v, Verdict::Clean, "exactly 1 MiB is parsed: {c:?}");
        assert!(c.served >= src.len() as u64);

        src.push(b'\n');
        PARSES.with(|c| c.set(0));
        let (v, c) = Parsers::new().check_counted(Language::Python, &src);
        assert_eq!(v, Verdict::Budget(BudgetKind::SideTooLarge));
        assert_eq!((c.served, c.callbacks, c.root_end_byte), (0, 0, 0));
        assert_eq!(PARSES.with(|c| c.get()), 0, "no parse was made");
    }
    // ---- R62: facts from the same parse ----

    /// Every node of a tree, by a `TreeCursor` (never by recursion).
    fn count_nodes(tree: &Tree) -> u64 {
        let mut cursor = tree.walk();
        let mut n = 1u64;
        'walk: loop {
            if cursor.goto_first_child() {
                n += 1;
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
            }
            n += 1;
        }
        n
    }

    /// R62: `parse_with` gives the verdict and the counters of `check_with` for
    /// valid, error, hostile, invalid and oversize inputs, whether the closure
    /// does nothing or walks the whole tree. It makes one parse and serves no
    /// byte more. The closure runs once, and only on `Clean`, and it sees the tree
    /// of this input.
    ///
    /// A node cannot be kept: `R` cannot borrow the tree, so a closure like
    /// `|t| t.root_node()` does not compile (the node borrows a tree that the
    /// call drops). There is no test for that, as it is a compile error. The tree
    /// itself can be cloned out (`|t| t.clone()` compiles), so "no tree escapes"
    /// rests on review and on the type of `R` at the engine's one caller.
    #[test]
    fn parse_with_gives_the_same_verdict_and_counters_as_check_with() {
        let inputs: Vec<(&str, Language, Vec<u8>)> = vec![
            (
                "py valid",
                Language::Python,
                b"x = 1
"
                .to_vec(),
            ),
            ("py empty", Language::Python, Vec::new()),
            ("rs valid", Language::Rust, b"fn main() {}\n".to_vec()),
            ("py [[[", Language::Python, brackets(1000)),
            (
                "py error",
                Language::Python,
                b"def b(:\n    pass\n".to_vec(),
            ),
            ("rs error", Language::Rust, b"fn a( {".to_vec()),
            ("rs tree error", Language::Rust, repeat("m!{", 24)),
            ("py ~in ", Language::Python, repeat("~in ", 8 * 1024)),
            ("py \\t=~", Language::Python, repeat("\t=~", 4 * 1024)),
            ("rs raw flood", Language::Rust, repeat("r#\"", 64 * 1024)),
            (
                "rs not utf-8",
                Language::Rust,
                b"fn a() {}\n\xe2\x82".to_vec(),
            ),
            ("py over 1 MiB", Language::Python, repeat("x", MIB + 1)),
        ];
        let mut parsers = Parsers::new();
        for (what, lang, src) in inputs {
            let (v, c) = Parsers::new().check_with(lang, &src, Limits::DEFAULT);
            // A side that is not UTF-8 or is over the cap is not parsed at all.
            let parsed =
                usize::from(std::str::from_utf8(&src).is_ok() && src.len() <= MAX_PARSE_SIDE_BYTES);
            // A closure that does nothing, and one that walks the whole tree.
            for walks in [false, true] {
                let ran = Cell::new(0u32);
                let (p0, s0, c0) = (
                    PARSES.with(|p| p.get()),
                    SERVED_TOTAL.with(|p| p.get()),
                    CALLBACKS_TOTAL.with(|p| p.get()),
                );
                let (v2, c2, r) = parsers.parse_with(lang, &src, Limits::DEFAULT, |tree| {
                    ran.set(ran.get() + 1);
                    let nodes = if walks { count_nodes(tree) } else { 0 };
                    (tree.root_node().end_byte(), nodes)
                });
                assert_eq!((v2, c2), (v, c), "{what} walks={walks}");
                assert_eq!(
                    PARSES.with(|p| p.get()) - p0,
                    parsed,
                    "{what}: one parse, and the closure adds none"
                );
                assert_eq!(SERVED_TOTAL.with(|p| p.get()) - s0, c.served, "{what}");
                assert_eq!(
                    CALLBACKS_TOTAL.with(|p| p.get()) - c0,
                    c.callbacks,
                    "{what}"
                );
                if v == Verdict::Clean {
                    assert_eq!(ran.get(), 1, "{what}: the closure runs once");
                    let (end, nodes) = r.expect("a clean parse gives the result");
                    assert_eq!(end, c.root_end_byte, "{what}: the tree of this input");
                    assert_eq!(nodes > 0, walks, "{what}");
                } else {
                    assert_eq!(ran.get(), 0, "{what}: no closure on {v:?}");
                    assert!(r.is_none(), "{what}");
                }
            }
        }
    }

    /// A cancelled parse resets the parser: the closure of the next `parse_with`
    /// sees the tree of the next file, not the old one.
    #[test]
    fn parse_with_after_a_cancelled_parse_sees_the_next_file() {
        let mut parsers = Parsers::new();
        let hostile = repeat("~in ", 64 * 1024);
        let (v, _, r) = parsers.parse_with(Language::Python, &hostile, Limits::DEFAULT, |_| ());
        assert_eq!(v, Verdict::Error(ErrorKind::Recovery));
        assert!(r.is_none());
        let (v, c, r) = parsers.parse_with(Language::Python, b"x = 1\n", Limits::DEFAULT, |t| {
            t.root_node().end_byte()
        });
        assert_eq!(v, Verdict::Clean);
        assert_eq!(r, Some(6));
        assert_eq!(c.root_end_byte, 6);
    }
}
