//! The pure rules of `likely_covers` (R84, R85, ADR 0026): which file names can
//! be the test of a source file, which dotted names a line of Python imports,
//! and when a dotted name reaches a Python file.
//!
//! Nothing here reads a repository. Every path and name is a byte string:
//! non-UTF-8 bytes, control characters and bidi marks are data, compared by
//! exact bytes, and no function panics on any input. Paths are at most
//! `MAX_PATH_BYTES` long (R38), and the work of each function is linear in its
//! input.
//!
//! # The candidate shape (R84)
//!
//! A candidate is `Cand { dir, name }`: a directory, and the exact name of a
//! regular file to look for in it. The stage reads each directory once and
//! asks it, by exact name, whether it holds `name`. `Rel` says which directory,
//! relative to the directory of the source file. The directory components of a
//! path are the segments of the path before its last `/`, split at each `/`
//! (`a/b/c.rs` has `[a, b]`; `c.rs` has none). Three kinds of directory occur:
//!
//! * `Same`: the directory of the source file itself;
//! * `Child(name)`: the directory `name` inside the directory of the source file
//!   (Rust `a.rs` looks for `a/tests.rs`, so the directory is named `a`);
//! * `Under { depth, child }`: the directory `child` (one of `tests`, `test`,
//!   `benches`, `__tests__`) inside the ancestor that keeps the first `depth`
//!   directory components. `depth` 0 is the root of the repository, and the
//!   depth of the file's own directory is the number of its directory
//!   components, so the file's own directory is an ancestor of itself.
//!
//! The list is in a fixed order: the same-directory forms, then the ancestors
//! from the nearest to the root, and within an ancestor `tests`, then `test`,
//! then `benches` or `__tests__`. Names are shared (`Arc<[u8]>`), so a 4,096-byte
//! path with 2,000 ancestors holds each name once and not 6,000 copies.
use std::sync::Arc;

use super::language::{Language, language_for_path};

/// The longest dotted name `python_imports` keeps. A name reaches a file only if
/// it equals the file's components joined by `.`, which is at most as long as a
/// path (`MAX_PATH_BYTES`, R38), so a longer name can never match.
pub(crate) const MAX_IMPORT_NAME_BYTES: usize = 4_096;

/// The most import lines `python_imports` reads in one file (R85).
pub(crate) const MAX_IMPORT_LINES: usize = 4_096;

/// The most names `python_imports` takes from one line (R85).
pub(crate) const MAX_NAMES_PER_LINE: usize = 256;

/// The bytes `python_imports` returns in all, each name charged for its length
/// and for the 24 bytes of its `Vec`. Without it, 4,096 lines that each repeat a
/// 4,096-byte module before 256 names would give 4 GiB.
pub(crate) const MAX_IMPORT_BYTES: usize = 1 << 20;

/// Where the directory of a candidate is (see the module comment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rel {
    Same,
    Child(Arc<[u8]>),
    Under { depth: usize, child: &'static [u8] },
}

/// One name to look for: a regular file `name` in the directory `dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cand {
    pub dir: Rel,
    pub name: Arc<[u8]>,
}

#[cfg(test)]
thread_local! {
    /// The bytes of directory parts that `split_path` has counted `/` in, on this
    /// thread: a test says that a function does not count them (F5).
    pub(crate) static COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The directory part (`None` for a path with no `/`) and the file name of a
/// path. It reads from the end as far as the last `/` and no further: the cost
/// is the length of the name, never the depth of the path.
fn split_last(path: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => (Some(&path[..i]), &path[i + 1..]),
        None => (None, path),
    }
}

/// The directory part and the file name of a path, and how many directory
/// components the path has (see the module comment). It counts every `/` of the
/// directory part, so it is for the list of candidates and the list of
/// components, which are as long as the path; the shortcuts use `split_last`.
fn split_path(path: &[u8]) -> (&[u8], &[u8], usize) {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => {
            let dir = &path[..i];
            #[cfg(test)]
            COUNTED.with(|c| c.set(c.get() + dir.len()));
            let components = dir.iter().filter(|&&b| b == b'/').count() + 1;
            (dir, &path[i + 1..], components)
        }
        None => (&[], path, 0),
    }
}

/// The stem of a file name: the bytes before the last dot. `None` for a name
/// with no dot, and for a name that starts with its only dot.
fn stem_of(name: &[u8]) -> Option<&[u8]> {
    match name.iter().rposition(|&b| b == b'.') {
        Some(dot) if dot > 0 => Some(&name[..dot]),
        _ => None,
    }
}

fn shared(parts: &[&[u8]]) -> Arc<[u8]> {
    Arc::from(parts.concat())
}

/// The candidate test files of a Rust source file (R84). Empty for a path whose
/// file name has no stem (no extension, or only an extension).
pub(crate) fn rust_candidates(path: &[u8]) -> Vec<Cand> {
    let (_, name, components) = split_path(path);
    let mut out = Vec::new();
    // The module directory of the file: only its `tests.rs`. These names are no
    // stem, so there is no name match.
    if matches!(name, b"mod.rs" | b"lib.rs" | b"main.rs") {
        out.push(Cand {
            dir: Rel::Same,
            name: shared(&[b"tests.rs"]),
        });
        return out;
    }
    let Some(stem) = stem_of(name) else {
        return out;
    };
    let plain = shared(&[stem, b".rs"]);
    let prefixed = shared(&[b"test_", stem, b".rs"]);
    out.push(Cand {
        dir: Rel::Same,
        name: shared(&[stem, b"_test.rs"]),
    });
    out.push(Cand {
        dir: Rel::Same,
        name: shared(&[stem, b"_tests.rs"]),
    });
    out.push(Cand {
        dir: Rel::Same,
        name: prefixed.clone(),
    });
    out.push(Cand {
        dir: Rel::Child(Arc::from(stem)),
        name: shared(&[b"tests.rs"]),
    });
    for depth in (0..=components).rev() {
        let under = |child: &'static [u8], name: &Arc<[u8]>| Cand {
            dir: Rel::Under { depth, child },
            name: name.clone(),
        };
        out.push(under(b"tests", &plain));
        out.push(under(b"tests", &prefixed));
        out.push(under(b"benches", &plain));
    }
    out
}

/// The candidate test files of a Python source file (R84). Empty for a path whose
/// file name has no stem, and for an `__init__.py` in the root.
pub(crate) fn python_candidates(path: &[u8]) -> Vec<Cand> {
    let (dir, name, components) = split_path(path);
    let Some(mut stem) = stem_of(name) else {
        return Vec::new();
    };
    // A package has no stem match: the name of its directory makes the forms.
    if stem == b"__init__" {
        if components == 0 {
            return Vec::new();
        }
        stem = dir.rsplit(|&b| b == b'/').next().unwrap_or_default();
    }
    if stem.is_empty() {
        return Vec::new();
    }
    let prefixed = shared(&[b"test_", stem, b".py"]);
    let suffixed = shared(&[stem, b"_test.py"]);
    let mut out = vec![
        Cand {
            dir: Rel::Same,
            name: prefixed.clone(),
        },
        Cand {
            dir: Rel::Same,
            name: suffixed.clone(),
        },
    ];
    for depth in (0..=components).rev() {
        for child in [&b"tests"[..], b"test", b"__tests__"] {
            for name in [&prefixed, &suffixed] {
                out.push(Cand {
                    dir: Rel::Under { depth, child },
                    name: name.clone(),
                });
            }
        }
    }
    out
}

/// A byte that can be part of a Python identifier: ASCII letters, digits and
/// `_`, and any byte of a non-ASCII character (accepted without decoding).
fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// The words of the import statement itself: none of them names a module or an
/// item, so `import import` and `from from import as` give nothing.
fn is_reserved(word: &[u8]) -> bool {
    matches!(word, b"import" | b"from" | b"as")
}

/// The names `python_imports` has kept, and the bounds it holds them to.
struct Names {
    names: Vec<Vec<u8>>,
    /// The bytes charged: each name for its length and 24.
    bytes: usize,
    /// The names of the current line.
    line: usize,
    /// The import lines started so far.
    lines: usize,
    /// The total bound is spent: stop reading.
    full: bool,
    /// A bound dropped or stopped something: the caller's second answer.
    cut: bool,
}

impl Names {
    /// Counts an import line. Returns false, and stops the scan, when it is the
    /// 4,097th: a bound cut it.
    fn start_line(&mut self) -> bool {
        self.lines += 1;
        if self.lines > MAX_IMPORT_LINES {
            self.cut = true;
            self.full = true;
            return false;
        }
        true
    }

    /// Keeps `parts` joined as one name. Returns whether the line may go on:
    /// false for a 257th name of the line, and once the total is spent (both are
    /// cuts). A name over `MAX_IMPORT_NAME_BYTES` is dropped, which is a cut, and
    /// the line goes on.
    fn keep(&mut self, parts: &[&[u8]]) -> bool {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        if len > MAX_IMPORT_NAME_BYTES {
            self.cut = true;
            return true;
        }
        if self.line >= MAX_NAMES_PER_LINE {
            self.cut = true;
            return false;
        }
        let charge = len.saturating_add(24);
        if self.bytes.saturating_add(charge) > MAX_IMPORT_BYTES {
            self.full = true;
            self.cut = true;
            return false;
        }
        self.bytes += charge;
        self.names.push(parts.concat());
        self.line += 1;
        true
    }
}

/// A forward cursor over the source. Every method advances it and nothing
/// moves it back, so each byte is read once; `keyword` looks one byte ahead.
struct Cursor<'a> {
    src: &'a [u8],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.src.get(self.i).copied()
    }

    /// Spaces, tabs and form feeds.
    fn skip_blank(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | 0x0c)) {
            self.i += 1;
        }
    }

    /// Past the end of the line: `\n`, `\r` and `\r\n` all end one.
    fn skip_line(&mut self) {
        while let Some(b) = self.peek() {
            self.i += 1;
            if b == b'\n' || b == b'\r' {
                break;
            }
        }
    }

    /// Consumes `word` if it is next and no identifier byte follows it.
    fn keyword(&mut self, word: &[u8]) -> bool {
        let Some(rest) = self.src.get(self.i..) else {
            return false;
        };
        let Some(after) = rest.strip_prefix(word) else {
            return false;
        };
        if after.first().copied().is_some_and(is_ident) {
            return false;
        }
        self.i += word.len();
        true
    }

    /// A run of identifier bytes (possibly empty).
    fn ident(&mut self) -> &'a [u8] {
        let start = self.i;
        while self.peek().is_some_and(is_ident) {
            self.i += 1;
        }
        self.src.get(start..self.i).unwrap_or_default()
    }

    /// A run of identifier bytes and dots, and whether it is a dotted name:
    /// not empty, and no part empty. `.a`, `a.`, `a..b` and a bare `.` are not.
    /// A relative import starts with a dot, so it is not one (R85).
    fn dotted(&mut self) -> (&'a [u8], bool) {
        let start = self.i;
        // True at the start: a leading dot is an empty part.
        let mut after_dot = true;
        let mut valid = true;
        while let Some(b) = self.peek() {
            if b == b'.' {
                valid &= !after_dot;
                after_dot = true;
            } else if is_ident(b) {
                after_dot = false;
            } else {
                break;
            }
            self.i += 1;
        }
        (
            self.src.get(start..self.i).unwrap_or_default(),
            valid && !after_dot,
        )
    }

    /// Past the rest of the statement: up to and including its `;`, or its line
    /// end, or, at a `#`, the rest of the line. A text scan: a `;` or a `#` in a
    /// string counts (the first can start a spurious statement, the second hides
    /// the rest of its line), which is the same known limit as an import in a
    /// docstring.
    fn skip_statement(&mut self) {
        while let Some(b) = self.peek() {
            self.i += 1;
            match b {
                b';' | b'\n' | b'\r' => return,
                b'#' => return self.skip_line(),
                _ => {}
            }
        }
    }

    /// Whether a line end starts at byte `at`.
    fn line_end_at(&self, at: usize) -> bool {
        matches!(self.src.get(at), Some(b'\n' | b'\r'))
    }

    /// Past one line end: `\r\n`, `\n` or `\r`.
    fn skip_eol(&mut self) {
        if self.peek() == Some(b'\r') {
            self.i += 1;
            if self.peek() == Some(b'\n') {
                self.i += 1;
            }
        } else if self.peek() == Some(b'\n') {
            self.i += 1;
        }
    }

    /// Blanks, and the line ends that a statement goes over: a backslash before a
    /// line end always continues the statement, and inside a list in parentheses
    /// (`paren`) so does any line end, a blank line and a `#` comment. Each line
    /// end crossed is a physical line read and counts as an import line, so the
    /// bound of `MAX_IMPORT_LINES` holds across lines. Returns false when that
    /// bound stopped the scan.
    fn gap(&mut self, out: &mut Names, paren: bool) -> bool {
        loop {
            self.skip_blank();
            match self.peek() {
                Some(b'\\') if self.line_end_at(self.i + 1) => self.i += 1,
                Some(b'\n' | b'\r') if paren => {}
                Some(b'#') if paren => {
                    while self.peek().is_some() && !self.line_end_at(self.i) {
                        self.i += 1;
                    }
                    continue;
                }
                _ => return true,
            }
            self.skip_eol();
            if !out.start_line() {
                return false;
            }
        }
    }

    /// An optional `as alias`. Returns false when the line bound stopped the scan.
    fn alias(&mut self, out: &mut Names, paren: bool) -> bool {
        if !self.gap(out, paren) {
            return false;
        }
        if self.keyword(b"as") {
            if !self.gap(out, paren) {
                return false;
            }
            self.ident();
            return self.gap(out, paren);
        }
        true
    }
}

/// One statement after its first word. `import a.b as c, d` keeps `a.b` and `d`.
/// A backslash before a line end goes on to the next line (R85).
fn import_names(cur: &mut Cursor, out: &mut Names) {
    loop {
        if !cur.gap(out, false) {
            return;
        }
        let (name, valid) = cur.dotted();
        if !valid || is_reserved(name) || !out.keep(&[name]) {
            return;
        }
        if !cur.alias(out, false) || cur.peek() != Some(b',') {
            return;
        }
        cur.i += 1;
    }
}

/// The items of a `from` list. With `paren` the list is in parentheses and goes
/// over line ends and comments up to its `)`. Returns whether the `)` was found.
fn from_list(cur: &mut Cursor, out: &mut Names, module: &[u8], paren: bool) -> bool {
    loop {
        if !cur.gap(out, paren) {
            return false;
        }
        let item = cur.ident();
        if item.is_empty() {
            return paren && cur.peek() == Some(b')');
        }
        if is_reserved(item) || !out.keep(&[module, b".", item]) || !cur.alias(out, paren) {
            return false;
        }
        if cur.peek() != Some(b',') {
            return paren && cur.peek() == Some(b')');
        }
        cur.i += 1;
    }
}

/// One statement after `from`: `from p.q import m, n` keeps `p.q`, `p.q.m` and
/// `p.q.n`. A list in parentheses is read over lines until its `)`. A `(` that
/// does not close (the end of the file, a bound, or text that is no list) is a
/// cut: the names read so far are kept and the flag is set.
fn from_names(cur: &mut Cursor, out: &mut Names) {
    if !cur.gap(out, false) {
        return;
    }
    let (module, valid) = cur.dotted();
    if !cur.gap(out, false) {
        return;
    }
    if !valid || is_reserved(module) || !cur.keyword(b"import") {
        return;
    }
    if !out.start_line() || !out.keep(&[module]) || !cur.gap(out, false) {
        return;
    }
    let paren = cur.peek() == Some(b'(');
    if paren {
        cur.i += 1;
    }
    if !from_list(cur, out, module, paren) && paren {
        out.cut = true;
    }
}

/// The dotted names that the import lines of a Python file can mean (R85),
/// in file order. A line is an import line if its first word is `import`, or
/// `from` followed by an absolute module and `import`, and each statement
/// after a `;` starts as a line does. A statement goes on over
/// a backslash before a line end, and a `from` list in parentheses goes on over
/// line ends, blank lines and comments up to its `)`. The scan is one pass
/// over the bytes, reads no string (so an import in a docstring is accepted: a
/// known false link), and stops at 4,096 lines (a line end crossed in a
/// statement counts as one), at 256 names in a statement, and at
/// `MAX_IMPORT_BYTES` of names in all. A relative import is
/// skipped. A name over `MAX_IMPORT_NAME_BYTES` is dropped. The flag is true
/// when any bound cut the scan: a line past the 4,096th, a name past the 256th
/// of a statement, a name over `MAX_IMPORT_NAME_BYTES`, the total bound, or a
/// `(` that does not close before the end of the file or a bound.
pub(crate) fn python_imports(src: &[u8]) -> (Vec<Vec<u8>>, bool) {
    let mut out = Names {
        names: Vec::new(),
        bytes: 0,
        line: 0,
        lines: 0,
        full: false,
        cut: false,
    };
    let mut cur = Cursor { src, i: 0 };
    while cur.i < src.len() && !out.full {
        out.line = 0;
        cur.skip_blank();
        if cur.keyword(b"import") {
            if out.start_line() {
                import_names(&mut cur, &mut out);
            }
        } else if cur.keyword(b"from") {
            from_names(&mut cur, &mut out);
        }
        cur.skip_statement();
    }
    (out.names, out.cut)
}

/// The dotted-path components of a Python source file: `p/q/m.py` is
/// `[p, q, m]`, and `p/q/__init__.py` is `[p, q]`. `None` for a path that is not
/// a Python file by `language_for_path`, for a file with no stem, and for a root
/// `__init__.py`.
pub(crate) fn module_components(path: &[u8]) -> Option<Vec<Vec<u8>>> {
    if language_for_path(path) != Some(Language::Python) {
        return None;
    }
    let (dir, name, directories) = split_path(path);
    let stem = stem_of(name)?;
    let mut out: Vec<Vec<u8>> = if directories == 0 {
        Vec::new()
    } else {
        dir.split(|&b| b == b'/').map(<[u8]>::to_vec).collect()
    };
    if stem != b"__init__" {
        out.push(stem.to_vec());
    }
    (!out.is_empty()).then_some(out)
}

/// Whether the dotted name `import` reaches a file with these components: its
/// parts, each non-empty, equal the last parts of `components` (R85). `p.q`
/// reaches `[p, q]` and `[src, p, q]`, and does not reach `[p, q, m]`.
pub(crate) fn import_reaches(import: &[u8], components: &[Vec<u8>]) -> bool {
    reaches(import, components.iter().rev().map(Vec::as_slice))
}

/// The rule of `import_reaches`, over the components of a file from the last.
fn reaches<'a>(import: &[u8], mut from_end: impl Iterator<Item = &'a [u8]>) -> bool {
    import
        .rsplit(|&b| b == b'.')
        .all(|part| !part.is_empty() && from_end.next().is_some_and(|c| c == part))
}

/// The last component of the module a Python file is: the same answer as
/// `module_components(path)` and its `last`, without building the list or
/// counting the components of the path, so a path 1,024 deep costs no more than
/// its name (R85).
pub(crate) fn module_last(path: &[u8]) -> Option<&[u8]> {
    if language_for_path(path) != Some(Language::Python) {
        return None;
    }
    let (dir, name) = split_last(path);
    let stem = stem_of(name)?;
    if stem != b"__init__" {
        return Some(stem);
    }
    // A package is its directory; the root has none.
    dir.map(|d| d.rsplit(|&b| b == b'/').next().unwrap_or_default())
}

/// The directory components of a path from the last, each found by a scan from
/// the end, so reading one costs its own length. `rest` is what is left.
struct FromEnd<'a> {
    rest: Option<&'a [u8]>,
}

impl<'a> Iterator for FromEnd<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let rest = self.rest?;
        match rest.iter().rposition(|&b| b == b'/') {
            Some(i) => {
                self.rest = Some(&rest[..i]);
                Some(&rest[i + 1..])
            }
            None => {
                self.rest = None;
                Some(rest)
            }
        }
    }
}

/// `import_reaches(import, &module_components(path)?)` without building the
/// list: the same first answer for every input (R85). It reads the path from its end,
/// one component for each part of the name at most, and never counts the
/// components of the whole path.
///
/// The second answer is the bytes of the path it read from the end: the file name
/// and the components it compared. A long component is read whole, so the caller
/// that bounds work (the matcher of R85) charges these bytes and not only the
/// parts of the name.
pub(crate) fn path_reach(import: &[u8], path: &[u8]) -> (bool, usize) {
    if language_for_path(path) != Some(Language::Python) {
        return (false, 0);
    }
    path_reach_python(import, path)
}

/// `path_reach` for a path that is known to be a Python file: it does not check
/// the extension again. The check of an extension that a filesystem folds scans
/// and copies the whole path, and no unit of match work pays for that, so the
/// matcher calls this for a source that `module_last` has already checked (G1).
pub(crate) fn path_reach_python(import: &[u8], path: &[u8]) -> (bool, usize) {
    let (dir, name) = split_last(path);
    let Some(stem) = stem_of(name) else {
        return (false, name.len());
    };
    let package = stem == b"__init__";
    if package && dir.is_none() {
        return (false, name.len());
    }
    let own = (!package).then_some(stem);
    let mut above = FromEnd { rest: dir };
    let reached = reaches(import, own.into_iter().chain(&mut above));
    // What the walk left of the directory part was not read.
    let left = above.rest.map_or(0, <[u8]>::len);
    (reached, path.len().saturating_sub(left))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// The candidates as `dir|name` text, for a path that is UTF-8.
    fn shown(c: &[Cand]) -> Vec<String> {
        c.iter()
            .map(|c| {
                let dir = match &c.dir {
                    Rel::Same => "same".to_owned(),
                    Rel::Child(n) => format!("child({})", String::from_utf8_lossy(n)),
                    Rel::Under { depth, child } => {
                        format!("{depth}/{}", String::from_utf8_lossy(child))
                    }
                };
                format!("{dir}|{}", String::from_utf8_lossy(&c.name))
            })
            .collect()
    }

    fn rust(path: &str) -> Vec<String> {
        shown(&rust_candidates(path.as_bytes()))
    }

    fn python(path: &str) -> Vec<String> {
        shown(&python_candidates(path.as_bytes()))
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        review_testkit::with_timeout(Duration::from_secs(60), what, f)
    }

    #[test]
    fn rust_candidates_table() {
        let table: &[(&str, &[&str])] = &[
            (
                "a.rs",
                &[
                    "same|a_test.rs",
                    "same|a_tests.rs",
                    "same|test_a.rs",
                    "child(a)|tests.rs",
                    "0/tests|a.rs",
                    "0/tests|test_a.rs",
                    "0/benches|a.rs",
                ],
            ),
            (
                "src/a.rs",
                &[
                    "same|a_test.rs",
                    "same|a_tests.rs",
                    "same|test_a.rs",
                    "child(a)|tests.rs",
                    "1/tests|a.rs",
                    "1/tests|test_a.rs",
                    "1/benches|a.rs",
                    "0/tests|a.rs",
                    "0/tests|test_a.rs",
                    "0/benches|a.rs",
                ],
            ),
            (
                "a/b.rs",
                &[
                    "same|b_test.rs",
                    "same|b_tests.rs",
                    "same|test_b.rs",
                    "child(b)|tests.rs",
                    "1/tests|b.rs",
                    "1/tests|test_b.rs",
                    "1/benches|b.rs",
                    "0/tests|b.rs",
                    "0/tests|test_b.rs",
                    "0/benches|b.rs",
                ],
            ),
            // A module directory: only `tests.rs` beside the file. The file name
            // is no stem, so no `tests/mod.rs`, `mod_test.rs` or `test_mod.rs`.
            ("src/a/mod.rs", &["same|tests.rs"]),
            ("mod.rs", &["same|tests.rs"]),
            ("src/lib.rs", &["same|tests.rs"]),
            ("crates/x/src/main.rs", &["same|tests.rs"]),
            // A stem is the name up to its last dot.
            (
                "a.b.rs",
                &[
                    "same|a.b_test.rs",
                    "same|a.b_tests.rs",
                    "same|test_a.b.rs",
                    "child(a.b)|tests.rs",
                    "0/tests|a.b.rs",
                    "0/tests|test_a.b.rs",
                    "0/benches|a.b.rs",
                ],
            ),
            // `lib.py` and `Mod.rs` are not the file names of R84.
            (
                "lib.rs.rs",
                &[
                    "same|lib.rs_test.rs",
                    "same|lib.rs_tests.rs",
                    "same|test_lib.rs.rs",
                    "child(lib.rs)|tests.rs",
                    "0/tests|lib.rs.rs",
                    "0/tests|test_lib.rs.rs",
                    "0/benches|lib.rs.rs",
                ],
            ),
            // No extension, only an extension, a trailing slash, an empty path:
            // no stem, so no candidate.
            ("src/Makefile", &[]),
            ("src/.rs", &[]),
            (".rs", &[]),
            ("src/", &[]),
            ("", &[]),
            (".", &[]),
        ];
        for (path, want) in table {
            assert_eq!(rust(path), strs(want), "{path:?}");
        }
    }

    #[test]
    fn rust_candidates_keep_exact_bytes() {
        // Non-UTF-8 in the file name and in a directory, control characters and a
        // bidi mark: names are the bytes, never a lossy copy.
        let path: &[u8] = b"d\xff/\x01a\xe2\x80\xaeb\xfe.rs";
        let got = rust_candidates(path);
        // 4 same-directory forms, and 3 forms in each of 2 ancestors.
        assert_eq!(got.len(), 4 + 3 * 2);
        let stem: &[u8] = b"\x01a\xe2\x80\xaeb\xfe";
        let want = |suffix: &[u8], prefix: &[u8]| [prefix, stem, suffix].concat();
        let names: Vec<&[u8]> = got.iter().map(|c| &*c.name).collect();
        assert_eq!(names[0], want(b"_test.rs", b"").as_slice());
        assert_eq!(names[1], want(b"_tests.rs", b"").as_slice());
        assert_eq!(names[2], want(b".rs", b"test_").as_slice());
        assert_eq!(names[3], b"tests.rs");
        assert_eq!(got[3].dir, Rel::Child(Arc::from(stem)));
        assert_eq!(
            got[4].dir,
            Rel::Under {
                depth: 1,
                child: b"tests"
            }
        );
        assert_eq!(names[4], want(b".rs", b"").as_slice());
    }

    #[test]
    fn python_candidates_table() {
        let table: &[(&str, &[&str])] = &[
            (
                "m.py",
                &[
                    "same|test_m.py",
                    "same|m_test.py",
                    "0/tests|test_m.py",
                    "0/tests|m_test.py",
                    "0/test|test_m.py",
                    "0/test|m_test.py",
                    "0/__tests__|test_m.py",
                    "0/__tests__|m_test.py",
                ],
            ),
            (
                "src/p/m.py",
                &[
                    "same|test_m.py",
                    "same|m_test.py",
                    "2/tests|test_m.py",
                    "2/tests|m_test.py",
                    "2/test|test_m.py",
                    "2/test|m_test.py",
                    "2/__tests__|test_m.py",
                    "2/__tests__|m_test.py",
                    "1/tests|test_m.py",
                    "1/tests|m_test.py",
                    "1/test|test_m.py",
                    "1/test|m_test.py",
                    "1/__tests__|test_m.py",
                    "1/__tests__|m_test.py",
                    "0/tests|test_m.py",
                    "0/tests|m_test.py",
                    "0/test|test_m.py",
                    "0/test|m_test.py",
                    "0/__tests__|test_m.py",
                    "0/__tests__|m_test.py",
                ],
            ),
            // `__init__.py` has no stem match; the directory name makes the forms.
            (
                "pkg/__init__.py",
                &[
                    "same|test_pkg.py",
                    "same|pkg_test.py",
                    "1/tests|test_pkg.py",
                    "1/tests|pkg_test.py",
                    "1/test|test_pkg.py",
                    "1/test|pkg_test.py",
                    "1/__tests__|test_pkg.py",
                    "1/__tests__|pkg_test.py",
                    "0/tests|test_pkg.py",
                    "0/tests|pkg_test.py",
                    "0/test|test_pkg.py",
                    "0/test|pkg_test.py",
                    "0/__tests__|test_pkg.py",
                    "0/__tests__|pkg_test.py",
                ],
            ),
            // The stub of a module keeps the stem.
            (
                "m.pyi",
                &[
                    "same|test_m.py",
                    "same|m_test.py",
                    "0/tests|test_m.py",
                    "0/tests|m_test.py",
                    "0/test|test_m.py",
                    "0/test|m_test.py",
                    "0/__tests__|test_m.py",
                    "0/__tests__|m_test.py",
                ],
            ),
            // No extension, only an extension, a root `__init__.py`: no stem.
            ("src/Makefile", &[]),
            ("src/.py", &[]),
            ("__init__.py", &[]),
            ("", &[]),
        ];
        for (path, want) in table {
            assert_eq!(python(path), strs(want), "{path:?}");
        }
    }

    #[test]
    fn python_candidates_of_a_nested_package_walk_every_ancestor() {
        let got = python("a/b/c/d.py");
        assert_eq!(got.len(), 2 + 4 * 6);
        let depths: Vec<&str> = got.iter().skip(2).step_by(6).map(String::as_str).collect();
        assert_eq!(
            depths,
            [
                "3/tests|test_d.py",
                "2/tests|test_d.py",
                "1/tests|test_d.py",
                "0/tests|test_d.py"
            ]
        );
    }

    #[test]
    fn a_4096_byte_path_gives_candidates_that_share_their_names() {
        // 2,044 directories of one byte each and a 8-byte name: 4,096 bytes, 2,045
        // ancestors, 3 forms each.
        let mut path = "a/".repeat(2_044).into_bytes();
        path.extend_from_slice(b"mmmmm.rs");
        assert_eq!(path.len(), 4_096);
        let got = rust_candidates(&path);
        assert_eq!(got.len(), 4 + 3 * 2_045);
        // The same bytes are one allocation, not one for each ancestor.
        assert!(Arc::ptr_eq(&got[4].name, &got[7].name));
        // A path with no extension or only a dot never panics.
        for p in [&b"a/b/."[..], b"/", b"//", b".", b"..", b"a/.."] {
            let _ = (
                rust_candidates(p),
                python_candidates(p),
                module_components(p),
            );
        }
    }

    /// The names of `python_imports`, without its flag.
    fn scan(src: &[u8]) -> Vec<Vec<u8>> {
        python_imports(src).0
    }

    /// Whether `python_imports` says a bound cut the scan.
    fn cut(src: &str) -> bool {
        python_imports(src.as_bytes()).1
    }

    /// The names of `python_imports` as lossy strings.
    fn imports(src: &str) -> Vec<String> {
        scan(src.as_bytes())
            .into_iter()
            .map(|n| String::from_utf8_lossy(&n).into_owned())
            .collect()
    }

    #[test]
    fn python_imports_table() {
        let table: &[(&str, &[&str])] = &[
            ("import a.b\n", &["a.b"]),
            ("import a\n", &["a"]),
            ("import a.b as c, d\n", &["a.b", "d"]),
            ("import a, b.c as d, e as f\n", &["a", "b.c", "e"]),
            ("from a.b import c, d\n", &["a.b", "a.b.c", "a.b.d"]),
            ("from a import b as c, d\n", &["a", "a.b", "a.d"]),
            ("from a import *\n", &["a"]),
            // A list in parentheses is read across lines up to its `)`, and a
            // backslash before a line end goes on to the next line (R85).
            ("from a.b import (c,\n    d)\n", &["a.b", "a.b.c", "a.b.d"]),
            (
                "from a.b import (\n    c,\n    d,\n)\n",
                &["a.b", "a.b.c", "a.b.d"],
            ),
            ("from a.b import c, \\\n    d\n", &["a.b", "a.b.c", "a.b.d"]),
            ("from a.b import (c, d)\n", &["a.b", "a.b.c", "a.b.d"]),
            ("from a import(b)\n", &["a", "a.b"]),
            // Relative imports are skipped.
            ("from . import x\n", &[]),
            ("from .a import b\n", &[]),
            ("from .. import y\n", &[]),
            ("from ..a.b import c\n", &[]),
            ("from.a import b\n", &[]),
            // An import inside a function or a class.
            (
                "def f():\n    import a\n    from b import c\n",
                &["a", "b", "b.c"],
            ),
            // Tabs, form feeds and CRLF.
            ("\timport a\n", &["a"]),
            ("import\ta.b\tas\tc\n", &["a.b"]),
            ("from\ta\timport\tb,\tc\n", &["a", "a.b", "a.c"]),
            ("import a\r\nfrom b import c\r\n", &["a", "b", "b.c"]),
            ("import a\rimport b\r", &["a", "b"]),
            ("\x0cimport a\n", &["a"]),
            // A comment after the names, and a second statement after `;`.
            ("import a  # b\n", &["a"]),
            ("import a; import b\n", &["a", "b"]),
            // A word that only starts like a keyword.
            ("importlib.import_module('x')\n", &[]),
            ("fromage = 1\n", &[]),
            ("import_x = 1\n", &[]),
            ("from_x = 1\n", &[]),
            ("x = 1  # import y\n", &[]),
            ("# import y\n", &[]),
            // Not an import: no names, a bad name.
            ("import\n", &[]),
            ("from a\n", &[]),
            ("from a import\n", &["a"]),
            ("import a.\n", &[]),
            ("import .a\n", &[]),
            ("import a..b\n", &[]),
            ("import (a)\n", &[]),
            ("import a,\n", &["a"]),
            ("import a, , b\n", &["a"]),
            ("", &[]),
        ];
        for (src, want) in table {
            assert_eq!(imports(src), strs(want), "{src:?}");
            // No case of the table reaches a bound.
            assert!(!cut(src), "{src:?}");
        }
    }

    /// R85: a list in parentheses is read across lines until its `)`, with
    /// comments, blank lines, a trailing comma and aliases, and a backslash
    /// before a line end goes on to the next line.
    #[test]
    fn a_parenthesized_list_is_read_across_lines() {
        let table: &[(&str, &[&str])] = &[
            (
                "from a import (  # lead\n    b,  # one\n    # whole line\n    c as d,  # two\n)\nimport z\n",
                &["a", "a.b", "a.c", "z"],
            ),
            (
                "from a import (\n\n    b,\n\n    c\n\n)\n",
                &["a", "a.b", "a.c"],
            ),
            ("from a import (b, c,)\n", &["a", "a.b", "a.c"]),
            (
                "from a import (\r\n    b,\r\n    c,\r\n)\r\nimport z\r\n",
                &["a", "a.b", "a.c", "z"],
            ),
            (
                "from a import (\r    b,\r    c,\r)\rimport z\r",
                &["a", "a.b", "a.c", "z"],
            ),
            (
                "from a import (b as\n    x,\n    c)\n",
                &["a", "a.b", "a.c"],
            ),
            ("from a import (b)\nimport z\n", &["a", "a.b", "z"]),
            // The list ends at its `)`: what follows is another statement.
            ("from a import (b)\nc\nimport z\n", &["a", "a.b", "z"]),
            // A backslash before a line end continues the statement.
            ("import a, \\\n    b\n", &["a", "b"]),
            ("import \\\n    a\n", &["a"]),
            (
                "from a import b, \\\n    c, \\\n    d\n",
                &["a", "a.b", "a.c", "a.d"],
            ),
            ("from \\\n    a import b\n", &["a", "a.b"]),
            ("from a import \\\r\n    b\r\n", &["a", "a.b"]),
            // A backslash that is not before a line end is no continuation.
            ("import a \\ b\nimport z\n", &["a", "z"]),
            ("import a, \\", &["a"]),
        ];
        for (src, want) in table {
            assert_eq!(imports(src), strs(want), "{src:?}");
            assert!(!cut(src), "{src:?}");
        }
    }

    /// A `(` that does not close before the end of the file says so: the flag is
    /// the caller's `imports_truncated`. The names read so far are kept.
    #[test]
    fn a_parenthesis_that_never_closes_is_a_cut() {
        let table: &[(&str, &[&str])] = &[
            ("from a import (b,\n", &["a", "a.b"]),
            ("from a import (\n", &["a"]),
            ("from a import (", &["a"]),
            ("from a import (b,\n    c  # no end\n", &["a", "a.b", "a.c"]),
            ("from a import (b c)\n", &["a", "a.b"]),
        ];
        for (src, want) in table {
            assert_eq!(imports(src), strs(want), "{src:?}");
            assert!(cut(src), "{src:?}");
        }
        // The same lists, closed, are not a cut.
        assert!(!cut("from a import (b,\n)\n"));
        assert!(!cut("from a import (b,\n    c)\n"));
    }

    /// The bounds hold across lines: 4,096 physical lines for a file (each line
    /// of a list or of a backslash continuation counts), and 256 names for a
    /// statement.
    #[test]
    fn the_line_and_name_bounds_hold_across_lines() {
        // The first line of the statement is one, and each line end crossed is
        // one more: `K` blank lines are 1 + K.
        let blank = |k: usize| format!("from a import ({}b)\n", "\n".repeat(k));
        assert_eq!(imports(&blank(MAX_IMPORT_LINES - 1)), strs(&["a", "a.b"]));
        assert!(!cut(&blank(MAX_IMPORT_LINES - 1)));
        assert_eq!(imports(&blank(MAX_IMPORT_LINES)), strs(&["a"]));
        assert!(cut(&blank(MAX_IMPORT_LINES)));
        let slashes = |k: usize| format!("import a,{}b\n", "\\\n".repeat(k));
        assert_eq!(imports(&slashes(MAX_IMPORT_LINES - 1)), strs(&["a", "b"]));
        assert!(!cut(&slashes(MAX_IMPORT_LINES - 1)));
        assert_eq!(imports(&slashes(MAX_IMPORT_LINES)), strs(&["a"]));
        assert!(cut(&slashes(MAX_IMPORT_LINES)));
        // Lines of an earlier statement count too.
        let both = format!("{}{}", "import a\n".repeat(4_000), blank(100));
        // 4,000 names, and the module of the `from` line; the list is cut.
        assert_eq!(imports(&both).len(), 4_001);
        assert!(cut(&both));
        // 300 names over 300 lines: the module and 255 items.
        let list: String = (0..300).map(|i| format!("    a{i},\n")).collect();
        let src = format!("from m import (\n{list})\n");
        let got = imports(&src);
        assert_eq!(got.len(), MAX_NAMES_PER_LINE);
        assert_eq!(got[255], "m.a254");
        assert!(cut(&src));
        // The count is per statement: the next one starts again.
        let two = format!("{src}import b\n");
        assert_eq!(imports(&two).len(), MAX_NAMES_PER_LINE + 1);
        // 1 MiB of nothing but line ends inside an open list: bounded.
        let src = format!("from a import ({}", "\n".repeat(1 << 20));
        let got = within("1 MiB of line ends", move || python_imports(src.as_bytes()));
        assert_eq!(got.0, vec![b"a".to_vec()]);
        assert!(got.1);
    }

    /// R85: a line is split at each `;` into statements, and each statement is
    /// read from its first word. A `#` ends the rest of the line, so a `;` in a
    /// comment starts nothing.
    #[test]
    fn a_semicolon_starts_a_new_statement() {
        let table: &[(&str, &[&str])] = &[
            ("import os; import pkg.m\n", &["os", "pkg.m"]),
            ("x = 1; import a\n", &["a"]),
            (
                "import a; from b import c; import d\n",
                &["a", "b", "b.c", "d"],
            ),
            ("import a;import b;\n", &["a", "b"]),
            ("import a ; import b\n", &["a", "b"]),
            ("import a;\n", &["a"]),
            (
                "from a import b; from c import d\n",
                &["a", "a.b", "c", "c.d"],
            ),
            // A statement that is no import is skipped up to its `;`.
            ("f(x); import a\n", &["a"]),
            ("importlib.import_module('x'); import a\n", &["a"]),
            ("import a; x = 1; import b\n", &["a", "b"]),
            // A `;` in a comment starts nothing.
            ("import a  # x; import b\n", &["a"]),
            ("# x; import b\n", &[]),
            ("x = 1  # y; import b\nimport a\n", &["a"]),
            // A statement after a list in parentheses, and a continuation.
            (
                "from a import (b,\n    c); import d\n",
                &["a", "a.b", "a.c", "d"],
            ),
            ("import a, \\\n    b; import c\n", &["a", "b", "c"]),
            // The line end still ends a statement, with `\r` and `\r\n` too.
            ("import a\r\nimport b; import c\r\n", &["a", "b", "c"]),
            ("import a;\rimport b\r", &["a", "b"]),
        ];
        for (src, want) in table {
            assert_eq!(imports(src), strs(want), "{src:?}");
            assert!(!cut(src), "{src:?}");
        }
        // A `;` inside a string starts a statement too: the scan reads no string
        // (a known false link, as for a docstring), and a `#` in a string hides
        // the rest of its line (a miss).
        assert_eq!(imports("s = 'a; import b'\n"), strs(&["b"]));
        assert_eq!(imports("s = '#'; import a\n"), Vec::<String>::new());
    }

    /// The bounds hold when many statements share a line: each statement counts
    /// as a line, and the names of one statement are counted apart from the next.
    #[test]
    fn the_bounds_hold_for_statements_on_one_line() {
        let one_line = "import a;".repeat(MAX_IMPORT_LINES + 1);
        let got = imports(&one_line);
        assert_eq!(got.len(), MAX_IMPORT_LINES);
        assert!(cut(&one_line));
        assert!(!cut(&"import a;".repeat(MAX_IMPORT_LINES)));
        // The names of a statement are 256 at most, and the next one starts again.
        let list = (0..300)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let src = format!("import {list}; import b\n");
        assert_eq!(imports(&src).len(), MAX_NAMES_PER_LINE + 1);
        assert!(cut(&src));
        // 1 MiB of `;` is no statement, and 1 MiB of `;` and `import` words is
        // bounded.
        within("1 MiB of semicolons", || {
            assert!(scan(&b";".repeat(1 << 20)).is_empty());
            assert!(!cut(&";".repeat(1 << 20)));
            let words = "import;".repeat((1 << 20) / 7);
            assert!(scan(words.as_bytes()).is_empty());
            let many = "import a;".repeat((1 << 20) / 9);
            let got = python_imports(many.as_bytes());
            assert_eq!(got.0.len(), MAX_IMPORT_LINES);
            assert!(got.1);
        });
    }

    /// An import that sits in a docstring is accepted: the scan reads lines and
    /// does not parse strings. This is a known false link (R85, ADR 0026). An
    /// edge from it is `inferred`, and a file has at most 16 tests.
    #[test]
    fn an_import_in_a_docstring_is_a_known_false_link() {
        let src = "def f():\n    \"\"\"Example:\n\n    import not_really.here\n    \"\"\"\n";
        assert_eq!(imports(src), strs(&["not_really.here"]));
        // A comment is skipped: its first token is `#`.
        assert_eq!(imports("# import in_a_comment\n"), Vec::<String>::new());
    }

    #[test]
    fn python_imports_keep_exact_bytes() {
        // Non-UTF-8, a bidi override and a control character. The control
        // character ends the name; it is never inside one.
        let got = scan(b"import caf\xe9.\xff, a\xe2\x80\xaeb\nimport c\x01d\n");
        // `caf\xe9.\xff` is a dotted name of two parts, kept whole.
        let want: Vec<&[u8]> = vec![b"caf\xe9.\xff", b"a\xe2\x80\xaeb", b"c"];
        assert_eq!(got, want);
    }

    #[test]
    fn python_imports_stop_at_4096_lines() {
        let src = "import a.b\n".repeat(100_000);
        let got = within("100,000 import lines", move || scan(src.as_bytes()));
        assert_eq!(got.len(), MAX_IMPORT_LINES);
        // Exactly at the bound, and one past it.
        let at = "import a\n".repeat(MAX_IMPORT_LINES);
        assert_eq!(imports(&at).len(), MAX_IMPORT_LINES);
        let over = "import a\n".repeat(MAX_IMPORT_LINES + 1);
        assert_eq!(imports(&over).len(), MAX_IMPORT_LINES);
        // A line that is no import does not count.
        let mixed = "x = 1\nimport a\n".repeat(MAX_IMPORT_LINES + 1);
        assert_eq!(imports(&mixed).len(), MAX_IMPORT_LINES);
    }

    #[test]
    fn python_imports_stop_at_256_names_per_line() {
        let list = (0..300)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let got = imports(&format!("import {list}\n"));
        assert_eq!(got.len(), MAX_NAMES_PER_LINE);
        assert_eq!(got[255], "a255");
        let got = imports(&format!("from m import {list}\n"));
        assert_eq!(got.len(), MAX_NAMES_PER_LINE);
        assert_eq!(got[0], "m");
        assert_eq!(got[255], "m.a254");
        // The count is per line: the next line starts again.
        let two = imports(&format!("import {list}\nimport b\n"));
        assert_eq!(two.len(), MAX_NAMES_PER_LINE + 1);
    }

    #[test]
    fn a_1_mib_single_line_is_bounded() {
        const MIB: usize = 1 << 20;
        within("1 MiB import lines", || {
            // One name of 1 MiB: longer than any path, so no name.
            let one = format!("import {}\n", "a".repeat(MIB));
            assert!(scan(one.as_bytes()).is_empty());
            // A module of 1 MiB before the list: nothing.
            let from = format!("from {} import x, y\n", "a".repeat(MIB));
            assert!(scan(from.as_bytes()).is_empty());
            // A 1 MiB list of short names: 256 names.
            let many = format!("import {}\n", "a,".repeat(MIB / 2));
            assert_eq!(scan(many.as_bytes()).len(), MAX_NAMES_PER_LINE);
            // A 1 MiB line with no newline and no closing: no panic, bounded.
            let open = format!("from a import ({}", "b, ".repeat(MIB / 3));
            assert_eq!(scan(open.as_bytes()).len(), MAX_NAMES_PER_LINE);
            // A 1 MiB line that is spaces, then a keyword.
            let spaces = format!("{}import a\n", " ".repeat(MIB));
            assert_eq!(scan(spaces.as_bytes()), vec![b"a".to_vec()]);
            // 1 MiB of nothing but `import`.
            let words = "import ".repeat(MIB / 7);
            assert!(scan(words.as_bytes()).is_empty());
        });
    }

    #[test]
    fn python_imports_charge_every_name_against_the_total() {
        // 4,096 lines, each a 4,000-byte module and 255 items: without a total
        // bound, 4 GiB of names.
        let module = "m".repeat(4_000);
        let items = (0..255)
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let src = format!("from {module} import {items}\n").repeat(MAX_IMPORT_LINES);
        let got = within("repeated long modules", move || scan(src.as_bytes()));
        let bytes: usize = got.iter().map(|n| n.len() + 24).sum();
        assert!(bytes <= MAX_IMPORT_BYTES, "{bytes}");
        assert!(!got.is_empty());
        // A name over the bound is dropped, one at the bound is kept.
        let at = "a".repeat(MAX_IMPORT_NAME_BYTES);
        assert_eq!(imports(&format!("import {at}\n")), vec![at]);
        let over = "a".repeat(MAX_IMPORT_NAME_BYTES + 1);
        assert!(imports(&format!("import {over}\n")).is_empty());
    }

    #[test]
    fn the_flag_says_when_the_line_bound_cut_the_scan() {
        // Exactly 4,096 import lines is not a cut, one more is.
        assert!(!cut(&"import a\n".repeat(MAX_IMPORT_LINES)));
        assert!(cut(&"import a\n".repeat(MAX_IMPORT_LINES + 1)));
        assert!(!cut(&"from a import b\n".repeat(MAX_IMPORT_LINES)));
        assert!(cut(&"from a import b\n".repeat(MAX_IMPORT_LINES + 1)));
        // Lines that are no import do not count, before or after.
        assert!(!cut(&format!(
            "{}x = 1\n{}",
            "import a\n".repeat(MAX_IMPORT_LINES),
            "y = 2\n".repeat(10_000)
        )));
        assert!(cut(&"x = 1\nimport a\n".repeat(MAX_IMPORT_LINES + 1)));
        // A relative import is not an import line.
        assert!(!cut(&format!(
            "{}from . import x\n",
            "import a\n".repeat(MAX_IMPORT_LINES)
        )));
        // The names kept are the same as before the flag: 4,096 lines.
        let over = "import a\n".repeat(MAX_IMPORT_LINES + 1);
        assert_eq!(imports(&over).len(), MAX_IMPORT_LINES);
    }

    #[test]
    fn the_flag_says_when_the_names_per_line_bound_cut_the_scan() {
        let list = |n: usize| {
            (0..n)
                .map(|i| format!("a{i}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        // 256 names in a line is not a cut, 257 is.
        assert!(!cut(&format!("import {}\n", list(MAX_NAMES_PER_LINE))));
        assert!(cut(&format!("import {}\n", list(MAX_NAMES_PER_LINE + 1))));
        // `from`: the module is the first name, so 255 items fit.
        assert!(!cut(&format!(
            "from m import {}\n",
            list(MAX_NAMES_PER_LINE - 1)
        )));
        assert!(cut(&format!(
            "from m import {}\n",
            list(MAX_NAMES_PER_LINE)
        )));
        // The count is per line: two full lines are no cut.
        let full = format!("import {}\n", list(MAX_NAMES_PER_LINE));
        assert!(!cut(&format!("{full}{full}")));
        // A trailing comma after the 256th name names nothing more.
        assert!(!cut(&format!("import {},\n", list(MAX_NAMES_PER_LINE))));
        // The names kept are the same as before the flag.
        assert_eq!(imports(&format!("import {}\n", list(300))).len(), 256);
    }

    #[test]
    fn the_flag_says_when_a_name_over_the_length_bound_was_dropped() {
        let at = "a".repeat(MAX_IMPORT_NAME_BYTES);
        let over = "a".repeat(MAX_IMPORT_NAME_BYTES + 1);
        assert!(!cut(&format!("import {at}\n")));
        assert!(cut(&format!("import {over}\n")));
        // The dropped name does not stop the line: the next one is kept.
        assert_eq!(imports(&format!("import {over}, b\n")), strs(&["b"]));
        assert!(cut(&format!("import {over}, b\n")));
        // A module over the bound drops the whole `from` line, and says so.
        assert!(cut(&format!("from {over} import x\n")));
        assert!(!cut(&format!("from {at} import *\n")));
        // An item that makes the joined name too long.
        let module = "m".repeat(MAX_IMPORT_NAME_BYTES - 2);
        assert!(!cut(&format!("from {module} import x\n")));
        assert!(cut(&format!("from {module} import xy\n")));
    }

    #[test]
    fn the_flag_says_when_the_total_bound_cut_the_scan() {
        let module = "m".repeat(4_000);
        let items = (0..255)
            .map(|i| format!("x{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let src = format!("from {module} import {items}\n").repeat(MAX_IMPORT_LINES);
        let got = within("repeated long modules", move || {
            python_imports(src.as_bytes())
        });
        assert!(got.1);
        // A name is charged its length and 24: 4,000 bytes cost 4,024, so 260
        // names fit in 1 MiB (1,046,240) and the 261st does not (1,050,264).
        let line = format!("import {}\n", "n".repeat(4_000));
        assert!(!cut(&line.repeat(260)));
        assert!(cut(&line.repeat(261)));
        assert_eq!(scan(line.repeat(261).as_bytes()).len(), 260);
    }

    #[test]
    fn the_flag_is_set_on_the_hostile_one_mib_inputs_that_a_bound_cut() {
        const MIB: usize = 1 << 20;
        within("1 MiB import lines", || {
            // One name of 1 MiB: dropped, a cut.
            assert!(cut(&format!("import {}\n", "a".repeat(MIB))));
            assert!(cut(&format!("from {} import x, y\n", "a".repeat(MIB))));
            // A 1 MiB list of short names: cut at 256.
            assert!(cut(&format!("import {}\n", "a,".repeat(MIB / 2))));
            assert!(cut(&format!("from a import ({}", "b, ".repeat(MIB / 3))));
            // Spaces and `import` words give no name and no cut.
            assert!(!cut(&format!("{}import a\n", " ".repeat(MIB))));
            assert!(!cut(&"import ".repeat(MIB / 7)));
        });
    }

    fn comps(path: &str) -> Vec<Vec<u8>> {
        module_components(path.as_bytes()).expect("a module")
    }

    #[test]
    fn module_components_table() {
        let table: &[(&str, Option<&[&str]>)] = &[
            ("m.py", Some(&["m"])),
            ("p/q/m.py", Some(&["p", "q", "m"])),
            ("src/p/q/m.py", Some(&["src", "p", "q", "m"])),
            ("p/q/__init__.py", Some(&["p", "q"])),
            ("p/__init__.pyi", Some(&["p"])),
            ("p/m.pyi", Some(&["p", "m"])),
            ("p/M.PY", Some(&["p", "M"])),
            ("a.b/c.py", Some(&["a.b", "c"])),
            ("__init__.py", None),
            ("a.rs", None),
            ("Makefile", None),
            ("p/m.py.orig", None),
            (".py", None),
            ("p/.py", None),
            ("p/", None),
            ("", None),
        ];
        for (path, want) in table {
            let want = want.map(|w| w.iter().map(|c| c.as_bytes().to_vec()).collect::<Vec<_>>());
            assert_eq!(module_components(path.as_bytes()), want, "{path:?}");
        }
        assert_eq!(
            module_components(b"d\xff/m\xfe.py"),
            Some(vec![b"d\xff".to_vec(), b"m\xfe".to_vec()])
        );
    }

    #[test]
    fn import_reaches_table() {
        let reaches = |import: &str, path: &str| import_reaches(import.as_bytes(), &comps(path));
        let table: &[(&str, &str, bool)] = &[
            // The whole name, and a suffix of it.
            ("p.q.m", "p/q/m.py", true),
            ("q.m", "p/q/m.py", true),
            ("m", "p/q/m.py", true),
            // A source root above the package.
            ("p.q.m", "src/p/q/m.py", true),
            ("p.q.m", "lib/python/p/q/m.py", true),
            // A package: `__init__` is dropped.
            ("p.q", "p/q/__init__.py", true),
            ("q", "p/q/__init__.py", true),
            ("p.q", "src/p/q/__init__.py", true),
            // A prefix is not a suffix.
            ("p", "p/q/m.py", false),
            ("p.q", "p/q/m.py", false),
            ("p.q", "p/q/r/__init__.py", false),
            // An item name matches nothing: the file is `m`, the item is `f`.
            ("p.q.m.f", "p/q/m.py", false),
            ("m.f", "m.py", false),
            ("p.q.f", "p/q/m.py", false),
            // A longer name than the file has.
            ("x.p.q.m", "p/q/m.py", false),
            ("p.q.m", "q/m.py", false),
            // Names are exact bytes.
            ("P.Q.M", "p/q/m.py", false),
            ("p.q.m ", "p/q/m.py", false),
            // Empty parts are never a match.
            ("", "p/q/m.py", false),
            (".", "p/q/m.py", false),
            ("m.", "p/q/m.py", false),
            (".m", "p/q/m.py", false),
            ("q..m", "p/q/m.py", false),
            // A single component.
            ("m", "m.py", true),
            ("n", "m.py", false),
        ];
        for (import, path, want) in table {
            assert_eq!(reaches(import, path), *want, "{import:?} -> {path:?}");
        }
        // Components that are not dotted-name parts match nothing but themselves.
        assert!(!import_reaches(b"a.b.c", &comps("a.b/c.py")));
        assert!(import_reaches(b"a.b.c", &comps("a/b/c.py")));
        // A path with an empty component: an empty part is never equal to it.
        let odd = vec![b"a".to_vec(), Vec::new(), b"b".to_vec()];
        assert!(!import_reaches(b"a..b", &odd));
        assert!(import_reaches(b"b", &odd));
        // Non-UTF-8 equals only the same bytes.
        let bytes = vec![b"caf\xe9".to_vec()];
        assert!(import_reaches(b"caf\xe9", &bytes));
        assert!(!import_reaches(b"caf\xc3\xa9", &bytes));
        // No components: nothing is reached.
        assert!(!import_reaches(b"a", &[]));
    }

    /// The two shortcuts that the stage uses agree with the lists on every path
    /// and import of a corpus (R85).
    #[test]
    fn module_last_and_path_reached_by_agree_with_the_vectors() {
        let paths: &[&[u8]] = &[
            b"m.py",
            b"p/q/m.py",
            b"src/p/q/m.py",
            b"p/q/__init__.py",
            b"p/__init__.pyi",
            b"p/m.pyi",
            b"p/M.PY",
            b"a.b/c.py",
            b"__init__.py",
            b"a.rs",
            b"Makefile",
            b"p/m.py.orig",
            b".py",
            b"p/.py",
            b"p/",
            b"",
            b"a//__init__.py",
            b"a//b.py",
            b"d\xff/m\xfe.py",
            b"caf\xe9/__init__.py",
        ];
        let imports: &[&[u8]] = &[
            b"m",
            b"q.m",
            b"p.q.m",
            b"p.q",
            b"q",
            b"p",
            b"a.b.c",
            b"a",
            b"b",
            b"a..b",
            b"x.p.q.m",
            b"P.Q.M",
            b"",
            b".",
            b"m.",
            b"caf\xe9",
            b"d\xff.m\xfe",
            b"m\xfe",
        ];
        // Paths up to 4,096 bytes with up to 2,000 directories, and names of many
        // parts: the shortcuts read the same as the lists.
        let deep = |dirs: usize, tail: &str| format!("{}{tail}", "d/".repeat(dirs)).into_bytes();
        let long: Vec<Vec<u8>> = vec![
            deep(2_000, "m.py"),
            deep(2_000, "__init__.py"),
            deep(1_000, "pkg/__init__.py"),
            deep(1_000, "pkg/m.py"),
            [b"/".as_slice(), &deep(1_500, "m.py")].concat(),
        ];
        let long_imports: Vec<Vec<u8>> = [
            "m".to_owned(),
            "d.m".to_owned(),
            format!("{}m", "d.".repeat(5)),
            format!("{}m", "d.".repeat(1_999)),
            format!("{}m", "d.".repeat(2_000)),
            format!("{}d", "d.".repeat(1_998)),
            format!("{}d", "d.".repeat(1_999)),
            "pkg".to_owned(),
            format!("{}pkg", "d.".repeat(1_000)),
            format!("{}pkg.m", "d.".repeat(1_000)),
            format!("x.{}m", "d.".repeat(1_000)),
        ]
        .into_iter()
        .map(String::into_bytes)
        .collect();
        let all_paths: Vec<&[u8]> = paths
            .iter()
            .copied()
            .chain(long.iter().map(Vec::as_slice))
            .collect();
        let all_imports: Vec<&[u8]> = imports
            .iter()
            .copied()
            .chain(long_imports.iter().map(Vec::as_slice))
            .collect();
        for path in all_paths {
            let comps = module_components(path);
            assert_eq!(
                module_last(path),
                comps.as_ref().and_then(|c| c.last()).map(Vec::as_slice),
                "{path:?}"
            );
            for import in &all_imports {
                let want = comps.as_ref().is_some_and(|c| import_reaches(import, c));
                assert_eq!(path_reach(import, path).0, want, "{import:?} {path:?}");
            }
        }
    }

    /// F5: the shortcuts the stage calls for each source it tries read from the end
    /// of the path as far as the name has parts. They do not count the `/` of
    /// the whole path, so their cost does not follow the length of the path. The
    /// count is `COUNTED`, a deterministic counter, not a clock.
    /// G1: the version without the language check gives the same answer as
    /// `path_reach` on every Python path, a folded extension included.
    #[test]
    fn path_reach_python_agrees_with_path_reach_on_a_python_path() {
        let paths: [&[u8]; 8] = [
            b"m.py",
            b"p/q/m.py",
            b"p/q/__init__.py",
            b"p/m.pyi",
            b"__init__.py",
            b"p/m.py\xc4\xb1",
            b"a//b.py",
            b"p/.py",
        ];
        let imports: [&[u8]; 7] = [b"m", b"q.m", b"p.q.m", b"p.q", b"p", b"", b"b"];
        for path in paths {
            if language_for_path(path) != Some(Language::Python) {
                continue;
            }
            for import in imports {
                assert_eq!(
                    path_reach_python(import, path),
                    path_reach(import, path),
                    "{import:?} {path:?}"
                );
            }
        }
    }

    #[test]
    fn module_last_and_path_reached_by_do_not_count_the_components_of_the_path() {
        let long = [b"d/".repeat(2_000), b"m.py".to_vec()].concat();
        assert_eq!(long.len(), 4_004);
        let deep_package = [b"d/".repeat(2_000), b"__init__.py".to_vec()].concat();
        let imports: [&[u8]; 5] = [b"m", b"d.m", b"d.d.m", b"x.m", b"d"];
        let start = COUNTED.with(std::cell::Cell::get);
        for path in [&long, &deep_package] {
            let _ = module_last(path);
            for import in imports {
                let _ = path_reach(import, path);
            }
        }
        assert_eq!(
            COUNTED.with(std::cell::Cell::get),
            start,
            "they counted the components of a 4,004-byte path"
        );
        // The counter works: the list of components does count them.
        let _ = module_components(&long);
        assert_eq!(COUNTED.with(std::cell::Cell::get), start + 3_999);
        // And the answers are the right ones for these paths.
        assert_eq!(module_last(&long), Some(&b"m"[..]));
        assert_eq!(module_last(&deep_package), Some(&b"d"[..]));
        assert!(path_reach(b"d.d.m", &long).0);
        assert!(!path_reach(b"x.m", &long).0);
        assert!(path_reach(b"d.d", &deep_package).0);
    }
}
