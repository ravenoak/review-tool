//! The test-links stage: which test files may cover a changed source file, at the
//! head (R82 to R84, ADR 0026).
//!
//! A *test node* is a test file, or the in-file tests of a source file. An edge
//! `likely_covers` runs from a test node to each hunk of the source file it may
//! cover, `approximate`, never `deterministic`: it says a name points at the
//! file, not that the test runs, passes or covers a line. The stage reads the
//! head tree through gix as data. Nothing in it is run (I2).
//!
//! * Files. A file gets `test_links` when its new path is Rust or Python, its
//!   content kind is `code`, and it has no reason in `not_analyzed` (R83). A
//!   deleted file has no new path, and a test file or a file of another
//!   language is not asked: each of these stays in `files`, and `not_analyzed`
//!   or its content kind says why it has no `test_links` (I6).
//! * Directories. The directories are the ancestors of the new path of each
//!   covered file, and their children `tests`, `test`, `benches` and
//!   `__tests__`, and for Rust the child named like the file's stem. They are
//!   the nodes of the `governs` trie, read in one top-down pass, one scan for
//!   each distinct tree object, whatever directories name it (the tree-id
//!   cache), at most `MAX_DIR_ENTRIES` entries each and `MAX_COVER_ENTRIES_TOTAL`
//!   in all. The shallowest directories come first, so the ones a spent budget
//!   leaves unread are the deepest. A tree is never trusted to be sorted. A name
//!   that repeats in a directory is `bad_object`, and one entry is kept (a blob
//!   first). A directory that is missing is empty, which is no error. A scan
//!   keeps only the regular blobs whose names end in `.rs` or `.py`, sorted, so a
//!   candidate is a binary search by exact name, and never a scan or a prefix.
//!   No directory is listed in full.
//! * What a directory says about a file. A directory that failed, was cut or was
//!   not read for lack of budget puts `bad_object` or `dir_entries` into
//!   `test_links.incomplete` of every file whose lookups include it: its ancestors
//!   (the way down to a `tests` directory goes through them), their test
//!   directories and its own stem directory. The flags are summed once for each
//!   directory, from its parent, so a file costs one read of an array. A cut never
//!   blocks the model.
//! * Candidates. The rules (`test_links_rules`) give one candidate for each
//!   ancestor. The stage asks them for the last two components of the path
//!   and applies each `Under` candidate to each ancestor that has the test
//!   directory, which gives the same set (a test pins it) without a list as
//!   long as the path is deep. A candidate counts only if the head entry is a
//!   regular blob (never a symlink, a submodule or a tree) and its object is a
//!   blob (a lying entry is `bad_object`). A file is never its own test. A test
//!   path over `MAX_PATH_BYTES` is no node, in tier 1 as in tier 2: it is left
//!   out and the file says `dir_entries`.
//! * Lookups. At most `MAX_COVER_PROBES` in a model. A file that does not fit
//!   what is left is not looked up, and neither is any later one: each says
//!   `dir_entries`. The cost of a file is worked out from counters before any
//!   lookup.
//! * In-file tests (Rust). When the head side has test ranges, one test node of
//!   kind `in_file` with the source path links each hunk of the file that is NOT
//!   wholly inside a test range. A hunk that straddles the edge of a range has
//!   code outside it and is linked. A hunk with lines is inside when the range
//!   that starts at or before its first byte of code (white space at both ends
//!   does not count) ends at or after its last. A pure deletion has no lines and
//!   is inside when its point, the start of the line that follows it, is strictly
//!   inside a range: a deletion before the attribute of a module, or after its
//!   closing brace, is outside it.
//! * Imports (Python, R85). One more pass over the same directories, once for all
//!   the Python sources: the test files `test_*.py` and `*_test.py` of the
//!   directory of each Python source and of the `tests`, `test` and `__tests__`
//!   of each of its ancestors, in path order (the first `left + 1` of them, `left`
//!   being what the `uses` scan left of `max_graph_read_files`). `test_links_imports`
//!   reads them against what `uses` left of the two read counters, and finds
//!   the sources each one imports. A test file is matched against every Python
//!   source, not only the ones whose directories name it: an import is a sign
//!   wherever the test sits. A bound that stops the stage (`read_files`,
//!   `read_bytes`, a scan cut at its line or name bound, an unreadable blob, a
//!   directory the first pass could not read, a name that is too long for a node)
//!   is said on every Python source, because any of them could have been imported
//!   by what was not seen: `read_files`, `read_bytes`, `imports_truncated`,
//!   `bad_object` and `dir_entries`. Nothing is skipped without one of them.
//!   A test reached by import only is `inferred`; one reached by name too keeps
//!   its name match (`approximate`), whatever the import says. The scan reads
//!   lines, not Python: an import in a docstring or a string links (a known false
//!   link, `inferred`).
//! * Caps (R82). At most 16 test nodes for one source file, kept in the order:
//!   name matches by path bytes, then import matches by path bytes, then the
//!   in-file node; a file that had more says `tests_truncated`. At most
//!   `MAX_TEST_NODES` nodes and `min(16 * hunks, 100,000)` edges in a model; past
//!   either nothing more is made, the edges of an unadmitted node are dropped,
//!   `graph.incomplete` says `test_link_edges`, and a file that lost a test says
//!   `tests_truncated`, so it never reads "no known test". A test node exists
//!   only if an edge uses it.
//! * State of a test node. `added` if a changed file has its path as its new
//!   path and status `added`, `modified` if one has it as its new path and its
//!   blob changed, else `unchanged`. A deleted test file is not at the head, so
//!   it is never found and never a node.
//! * Output. Files are taken in order, test paths in byte order, the trees in the
//!   order of the pass: nothing depends on a hash or on the order of a tree (I5).
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::governs::{FilePaths, MAX_DIR_ENTRIES, NO_PARENT, Row, Trie, one_per_name};
use super::graph::{
    DocState, Edge, EdgeKind, MAX_COVERS_EDGES, MAX_COVERS_PER_HUNK, MAX_TEST_NODES, Node,
    NodeKind, Provenance, TestKind, TestLinks, hex, hunk_span, test_id,
};
use super::language::{Language, language_for_path};
use super::test_links_imports::{Limits, TestFile, collect_work, read_imports};
use super::test_links_rules::{Cand, Rel, python_candidates, rust_candidates};
use super::unchanged::pass_order;
use super::whitespace::line_starts;
use super::{ContentKind, ModelFile, ModelHunk};
use crate::changes::MAX_PATH_BYTES;
use crate::linediff::LineHunk;
use crate::repo::MAX_TREE_BYTES;
use crate::{EntryKind, Options, Repo, escape_text};

/// Most test nodes that cover one source file (R82).
pub(crate) const MAX_TESTS_PER_FILE: usize = MAX_COVERS_PER_HUNK;

/// Most entries of directories the stage lists in one model (R84): 16 directories
/// of the cap of one. The retained names are bounded by it. A round bound, not a
/// measured limit.
pub(crate) const MAX_COVER_ENTRIES_TOTAL: usize = 1_048_576;

/// Most lookups of a name in a directory in one model. A round bound: a lookup is
/// a binary search, and a model with 250,000 files that each find a few directories
/// stays under it.
pub(crate) const MAX_COVER_PROBES: usize = 4_194_304;

#[cfg(test)]
thread_local! {
    /// How many tree objects the stage listed on this thread.
    pub(crate) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The caps a test runs the stage with, on this thread, in place of the real
    /// ones: a test cannot afford 20,000 nodes or 4 million entries each time.
    pub(crate) static TEST_NODES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_TEST_NODES) };
    pub(crate) static COVER_EDGES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COVERS_EDGES) };
    pub(crate) static ENTRIES_TOTAL: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_COVER_ENTRIES_TOTAL) };
    pub(crate) static PROBES_TOTAL: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COVER_PROBES) };
}

fn node_cap() -> usize {
    #[cfg(test)]
    return TEST_NODES.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MAX_TEST_NODES
}

/// The most edges: `min(16 * hunks, 100,000)`.
fn edge_cap(hunks: usize) -> usize {
    let cap = hunks.saturating_mul(MAX_COVERS_PER_HUNK);
    #[cfg(test)]
    return cap.min(COVER_EDGES.with(std::cell::Cell::get));
    #[cfg(not(test))]
    cap.min(MAX_COVERS_EDGES)
}

fn entries_total() -> usize {
    #[cfg(test)]
    return ENTRIES_TOTAL.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MAX_COVER_ENTRIES_TOTAL
}

fn probes_total() -> usize {
    #[cfg(test)]
    return PROBES_TOTAL.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MAX_COVER_PROBES
}

/// What the builder knows about the tests inside one Rust file (R84).
pub(crate) struct TestInfo {
    /// The head side has at least one test range.
    pub ranges: bool,
    /// The head side had more test items than the ranges hold, or its walk failed:
    /// `test_ranges_truncated`.
    pub cut: bool,
    /// For each hunk of the file, in order: it lies wholly in a test range.
    pub inside: Vec<bool>,
}

pub(crate) struct CoverIn<'a> {
    pub repo: &'a Repo,
    pub head: gix::ObjectId,
    /// The old and the new path of each file.
    pub paths: &'a [FilePaths<'a>],
    pub files: &'a [ModelFile],
    pub hunks: &'a [ModelHunk],
    /// For each file: it has a reason in `not_analyzed`.
    pub has_reason: &'a [bool],
    /// For each file: the test facts of its head side (Rust only).
    pub tests: &'a [Option<TestInfo>],
    pub opts: &'a Options,
    /// What the `uses` scan spent of `max_graph_read_files` and
    /// `max_graph_read_bytes` (R79 runs first): the Python import tier reads
    /// from the rest (R85).
    pub reads: (usize, u64),
}

pub(crate) struct CoverOut {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// By file index.
    pub test_links: Vec<Option<TestLinks>>,
    /// `graph.incomplete` codes: `test_link_edges`.
    pub incomplete: Vec<&'static str>,
}

/// The hunks of a file that lie wholly in a test range, one answer for each hunk
/// (see the module comment). `src` is the head side of the file, `ranges` are the
/// byte ranges of its test items, in order and disjoint, and each hunk's new side
/// is the one that is read. No input panics.
pub(crate) fn hunks_in_tests(src: &[u8], ranges: &[(u32, u32)], hunks: &[LineHunk]) -> Vec<bool> {
    if ranges.is_empty() {
        return vec![false; hunks.len()];
    }
    let starts = line_starts(src);
    let at = |line: usize| {
        starts
            .get(line)
            .map_or(src.len(), |&s| usize::try_from(s).unwrap_or(src.len()))
            .min(src.len())
    };
    let end_of = |i: usize| usize::try_from(ranges[i].1).unwrap_or(usize::MAX);
    hunks
        .iter()
        .map(|h| {
            if h.new_len == 0 {
                // A pure deletion: its point must be strictly inside a range.
                let point = at(h.new_start);
                let before = ranges.partition_point(|&(s, _)| (s as usize) < point);
                return before > 0 && point < end_of(before - 1);
            }
            if h.new_start >= starts.len() {
                return false;
            }
            let (first, last) = (at(h.new_start), at(h.new_start.saturating_add(h.new_len)));
            let text = src.get(first..last).unwrap_or_default();
            let lead = text.iter().take_while(|b| b.is_ascii_whitespace()).count();
            // White space at the ends is not code; a hunk of nothing else is
            // taken as it is.
            let (from, to) = if lead == text.len() {
                (first, last)
            } else {
                let trail = text
                    .iter()
                    .rev()
                    .take_while(|b| b.is_ascii_whitespace())
                    .count();
                (first + lead, last - trail)
            };
            let start_before = ranges.partition_point(|&(s, _)| (s as usize) <= from);
            start_before > 0 && to <= end_of(start_before - 1)
        })
        .collect()
}

/// The test directories a source file may have in each ancestor (R84).
const TEST_DIRS: [&[u8]; 4] = [b"tests", b"test", b"benches", b"__tests__"];

/// The place of a test directory name in `TEST_DIRS`.
fn dir_index(child: &[u8]) -> Option<usize> {
    TEST_DIRS.iter().position(|d| *d == child)
}

/// The last two components of a path (the whole path when it has fewer).
fn last_two(path: &[u8]) -> &[u8] {
    let Some(last) = path.iter().rposition(|&b| b == b'/') else {
        return path;
    };
    match path[..last].iter().rposition(|&b| b == b'/') {
        Some(before) => &path[before + 1..],
        None => path,
    }
}

/// The candidates of a file with the ancestors left open: the rules' list for
/// the last two components, with the `Under` candidates of depth 0 only. Each
/// of them applies to every ancestor that has the directory (the rules repeat
/// the same names at each depth), and the others are as the rules give them.
fn templates(lang: Language, path: &[u8]) -> Vec<Cand> {
    let short = last_two(path);
    let all = match lang {
        Language::Rust => rust_candidates(short),
        Language::Python => python_candidates(short),
    };
    all.into_iter()
        .filter(|c| !matches!(c.dir, Rel::Under { depth, .. } if depth > 0))
        .collect()
}

/// What a directory read gave: the child trees that some directory of the trie
/// names, and the blobs that can be a candidate.
struct DirScan {
    /// What the scan costs the budget: the entries it visited, at least 1, and the
    /// size of the tree over 64 bytes.
    charge: usize,
    /// The tree was not a tree, did not decode or could not be read (R34).
    failed: bool,
    /// The tree failed, or a name occurs twice in it: `bad_object`.
    bad: bool,
    /// The tree has more entries than the scan could take: `dir_entries`.
    cut: bool,
    kids: BTreeMap<Vec<u8>, gix::ObjectId>,
    /// The regular files named `*.rs` or `*.py`, sorted by name, a name once.
    blobs: Vec<(Box<[u8]>, gix::ObjectId)>,
    /// The places in `blobs` of the Python test files: `test_*.py` and
    /// `*_test.py` (R85).
    tests: Vec<usize>,
}

/// Scans tree `id` for at most `max` entries. It keeps the child trees that
/// `child_names` names and the candidate blobs.
fn scan_dir(repo: &Repo, id: gix::ObjectId, max: usize, child_names: &BTreeSet<&[u8]>) -> DirScan {
    #[cfg(test)]
    LISTINGS.with(|c| c.set(c.get() + 1));
    let mut scan = DirScan {
        charge: 1,
        failed: false,
        bad: false,
        cut: false,
        kids: BTreeMap::new(),
        blobs: Vec::new(),
        tests: Vec::new(),
    };
    // The size is read from the header, before the tree is loaded.
    let Some(size) = repo.tree_size(id) else {
        scan.failed = true;
        scan.bad = true;
        return scan;
    };
    if size > MAX_TREE_BYTES {
        // Too big to load: a cut directory, with no entries.
        scan.failed = true;
        scan.cut = true;
        return scan;
    }
    let by_size = usize::try_from(size.div_ceil(64)).unwrap_or(usize::MAX);
    let mut visited = 0usize;
    // Every entry is kept for the length of the scan: a repeated name is found
    // only by comparing all of them, whatever their kind.
    let mut rows: Vec<Row> = Vec::new();
    let scanned = repo.scan_tree(id, max, |name, kind, oid| {
        visited += 1;
        rows.push((name.to_vec(), kind, oid));
    });
    scan.charge = visited.max(by_size).max(1);
    match scanned {
        Ok(Some(more)) => scan.cut = more,
        // A directory mode that names no tree, a tree that does not decode, or an
        // object that cannot be read: no entries, and the model says so (R34).
        Ok(None) | Err(_) => {
            scan.failed = true;
            scan.bad = true;
            return scan;
        }
    }
    let (rows, repeated) = one_per_name(rows);
    scan.bad |= repeated;
    for (name, kind, oid) in rows {
        match kind {
            EntryKind::Tree => {
                if child_names.contains(name.as_slice()) {
                    scan.kids.insert(name, oid);
                }
            }
            // A symlink is never read and a submodule's commit is not in the
            // object store: neither is a candidate.
            EntryKind::Blob => {
                if name.ends_with(b".rs") || name.ends_with(b".py") {
                    if is_python_test(&name) {
                        scan.tests.push(scan.blobs.len());
                    }
                    scan.blobs.push((name.into_boxed_slice(), oid));
                }
            }
            EntryKind::Link | EntryKind::Commit => {}
        }
    }
    scan
}

/// A Python test file by name (R85): `test_*.py` or `*_test.py`.
fn is_python_test(name: &[u8]) -> bool {
    name.ends_with(b".py") && (name.starts_with(b"test_") || name.ends_with(b"_test.py"))
}

/// The blob of `name` in a scan, by exact bytes.
fn find(scan: &DirScan, name: &[u8]) -> Option<gix::ObjectId> {
    scan.blobs
        .binary_search_by(|(n, _)| n.as_ref().cmp(name))
        .ok()
        .map(|i| scan.blobs[i].1)
}

/// What the read of a directory said, as bits.
const BAD: u8 = 1;
const CUT: u8 = 2;

/// A source file that is asked for tests.
struct Source<'a> {
    file: usize,
    lang: Language,
    path: &'a [u8],
    /// The directory of the file, and, for Rust, the directory named like its stem.
    dir: usize,
    stem_dir: Option<usize>,
}

/// The state of a test node whose path is the new path of `file` (R82).
fn state_of(file: &ModelFile) -> DocState {
    if file.status == "added" {
        DocState::Added
    } else if file.old_oid != file.new_oid {
        DocState::Modified
    } else {
        DocState::Unchanged
    }
}

pub(crate) fn cover(input: &CoverIn<'_>) -> CoverOut {
    let n = input.files.len();
    let mut out = CoverOut {
        nodes: Vec::new(),
        edges: Vec::new(),
        test_links: vec![None; n],
        incomplete: Vec::new(),
    };

    // The hunks of each file: the first and the last index (a file's hunks are
    // together; the loop below still checks each one's file).
    let mut span: Vec<Option<(usize, usize)>> = vec![None; n];
    for (i, h) in input.hunks.iter().enumerate() {
        if let Some(slot) = span.get_mut(h.file) {
            *slot = Some(slot.map_or((i, i), |(first, _)| (first, i)));
        }
    }

    // The files that are asked for tests (R83). Every `continue` here is a file
    // that has no `test_links` by rule: it is still in `files`, and `not_analyzed`,
    // its content kind or its language says why.
    let mut trie = Trie::new();
    let mut sources: Vec<Source<'_>> = Vec::new();
    for (file, &lines) in span.iter().enumerate() {
        // A deleted file has no new path, and is not at the head.
        let Some(path) = input.paths.get(file).and_then(|p| p.1) else {
            continue;
        };
        // Go, TypeScript, prose, config: no grammar, so no tier.
        let Some(lang) = language_for_path(path) else {
            continue;
        };
        // A file with a reason in `not_analyzed` says why it was not analyzed.
        if input.has_reason.get(file).copied().unwrap_or(true) {
            continue;
        }
        // A test file, a generated file and so on: its hunks have no
        // `likely_covers`.
        let Some((first, _)) = lines else {
            continue;
        };
        if input.hunks[first].content_kind != ContentKind::Code {
            continue;
        }
        let (dir, _) = trie.dir_of(path);
        sources.push(Source {
            file,
            lang,
            path,
            dir,
            stem_dir: None,
        });
    }
    if sources.is_empty() {
        return out;
    }

    // The test directories of every ancestor, and the stem directory of a Rust
    // file. Every directory that matters is a node of the trie.
    let dirs = trie.parent.len();
    let none = usize::MAX;
    let mut kids4: Vec<[usize; 4]> = vec![[none; 4]; dirs];
    for (dir, kids) in kids4.iter_mut().enumerate() {
        for (kid, name) in kids.iter_mut().zip(TEST_DIRS) {
            *kid = trie.child(dir, name);
        }
    }
    for s in &mut sources {
        if s.lang != Language::Rust {
            continue;
        }
        // The last component of the path, which `dir_of` has already walked.
        let last = s.path.rsplit(|&b| b == b'/').next().unwrap_or_default();
        // The rules name the directory by its stem, a prefix of the file name.
        let stem = templates(s.lang, s.path)
            .into_iter()
            .find_map(|c| match c.dir {
                Rel::Child(name) => Some(name),
                _ => None,
            });
        if let Some(name) = stem
            && last.get(..name.len()) == Some(&name[..])
        {
            s.stem_dir = Some(trie.child(s.dir, &last[..name.len()]));
        }
    }

    // One top-down pass, one scan for each distinct tree object.
    let count = trie.parent.len();
    let child_names: BTreeSet<&[u8]> = trie.name.iter().skip(1).copied().collect();
    let mut tree: Vec<Option<gix::ObjectId>> = vec![None; count];
    let mut own: Vec<u8> = vec![0; count];
    match input.repo.tree_id_of(input.head) {
        Ok(root) => tree[0] = Some(root),
        // The head has no tree we can read: every file says so.
        Err(_) => own[0] |= BAD,
    }
    let mut scan_of: Vec<Option<Rc<DirScan>>> = vec![None; count];
    let mut scans: BTreeMap<gix::ObjectId, Rc<DirScan>> = BTreeMap::new();
    let mut budget = entries_total();
    for dir in pass_order(&trie) {
        // A directory that is not there (or that the read of its parent did not
        // find) is empty. That is no error and nothing is said.
        let Some(id) = tree[dir] else { continue };
        let scan = if let Some(done) = scans.get(&id) {
            Rc::clone(done)
        } else {
            // The budget is spent: this directory is not read, and neither are
            // the ones under it, whose trees only a read of it would name. Every
            // file that needs it says `dir_entries`.
            if budget == 0 {
                own[dir] |= CUT;
                continue;
            }
            let scan = Rc::new(scan_dir(
                input.repo,
                id,
                MAX_DIR_ENTRIES.min(budget),
                &child_names,
            ));
            // What the scan visited is spent, whether or not it succeeded.
            budget = budget.saturating_sub(scan.charge);
            scans.insert(id, Rc::clone(&scan));
            scan
        };
        if scan.bad {
            own[dir] |= BAD;
        }
        if scan.cut {
            own[dir] |= CUT;
        }
        if !scan.failed {
            for (&(_, name), &child) in trie.index.range((dir, &[][..])..(dir + 1, &[][..])) {
                if let Some(&oid) = scan.kids.get(name) {
                    tree[child] = Some(oid);
                }
            }
        }
        scan_of[dir] = Some(scan);
    }
    drop(scans);
    let usable = |d: usize| {
        scan_of
            .get(d)
            .and_then(Option::as_ref)
            .filter(|s| !s.failed)
    };

    // The sums over the way down from the root, taken from the parent (a parent
    // has the smaller index): the flags of the directories a file reads, the
    // flags of their test directories, how many ancestors have each test
    // directory, and the nearest ancestor that has one.
    let mut chain = vec![0u8; count];
    let mut tests_chain = vec![0u8; count];
    let mut have: [Vec<u32>; 4] = std::array::from_fn(|_| vec![0u32; count]);
    let mut near = vec![none; count];
    for d in 0..count {
        let p = trie.parent[d];
        let up = |v: &[u8]| if p == NO_PARENT { 0 } else { v[p] };
        chain[d] = up(&chain) | own[d];
        tests_chain[d] = up(&tests_chain);
        near[d] = if p == NO_PARENT { none } else { near[p] };
        for per_level in &mut have {
            per_level[d] = if p == NO_PARENT { 0 } else { per_level[p] };
        }
        if let Some(kids) = kids4.get(d) {
            for (k, &c) in kids.iter().enumerate() {
                if c == none {
                    continue;
                }
                tests_chain[d] |= own[c];
                if usable(c).is_some() {
                    have[k][d] += 1;
                    near[d] = d;
                }
            }
        }
    }

    // The files of the model by new path, for the state of a test node. Built
    // when the first test is found.
    let mut by_new: Option<BTreeMap<&[u8], usize>> = None;
    // The path of a directory, once.
    let mut dir_paths: Vec<Option<Rc<[u8]>>> = vec![None; count];
    let (node_cap, edge_cap) = (node_cap(), edge_cap(input.hunks.len()));
    let (mut probes_used, probes_cap) = (0usize, probes_total());
    let mut probes_spent = false;
    let mut admitted: BTreeSet<String> = BTreeSet::new();
    let mut capped = false;

    // Tier 2 (Python): the test files of the directories tier 1 read, and what
    // they import. It runs once for all the Python sources, so that a test file
    // is read once, whichever sources it imports (R85).
    let py: Vec<usize> = (0..sources.len())
        .filter(|&i| sources[i].lang == Language::Python)
        .collect();
    let mut place: Vec<Option<usize>> = vec![None; sources.len()];
    for (at, &i) in py.iter().enumerate() {
        place[i] = Some(at);
    }
    let mut dirs_read = 0u8;
    let mut collected: Vec<TestFile> = Vec::new();
    let mut tier2: Option<super::test_links_imports::Tier2> = None;
    if !py.is_empty() {
        let (left_files, left_bytes) = (
            input
                .opts
                .max_graph_read_files
                .saturating_sub(input.reads.0),
            input
                .opts
                .max_graph_read_bytes
                .saturating_sub(input.reads.1),
        );
        // The directories: the one of each Python source, and the `tests`, `test`
        // and `__tests__` of each of its ancestors. A flag of any of them goes to
        // every Python source: a test file that was not seen there could import
        // any of them.
        let mut offered = vec![false; count];
        let mut walked = vec![false; count];
        let mut dirs: Vec<usize> = Vec::new();
        for &i in &py {
            let dir = sources[i].dir;
            if !std::mem::replace(&mut offered[dir], true) {
                dirs.push(dir);
            }
            let mut d = dir;
            while d != NO_PARENT && !std::mem::replace(&mut walked[d], true) {
                dirs_read |= own[d];
                for k in [0, 1, 3] {
                    let kid = kids4.get(d).map_or(none, |kids| kids[k]);
                    if kid != none {
                        dirs_read |= own[kid];
                        if !std::mem::replace(&mut offered[kid], true) {
                            dirs.push(kid);
                        }
                    }
                }
                d = trie.parent[d];
            }
        }
        // The first `left_files + 1` test files in path order, one more than are
        // read, so that a further file is known. The names of a directory
        // ascend, and so do its paths: once one is past the last kept path, so
        // are the rest.
        let limit = left_files.saturating_add(1);
        let mut top: BTreeMap<Vec<u8>, gix::ObjectId> = BTreeMap::new();
        let (mut work, work_cap) = (0usize, collect_work());
        'dirs: for node in dirs {
            let Some(scan) = usable(node).filter(|scan| !scan.tests.is_empty()) else {
                continue;
            };
            work = work.saturating_add(1);
            let dir = dir_paths[node]
                .get_or_insert_with(|| Rc::from(trie.path_of(node)))
                .clone();
            for &at in &scan.tests {
                work = work.saturating_add(1);
                if work > work_cap {
                    dirs_read |= CUT;
                    break 'dirs;
                }
                let (name, oid) = &scan.blobs[at];
                let sep = usize::from(!dir.is_empty());
                // A path longer than a changed path may be cannot be a node (the
                // verifier bounds it, R38): it is not read, and the file says
                // that an entry of a directory was left out.
                if dir.len().saturating_add(sep).saturating_add(name.len()) > MAX_PATH_BYTES {
                    dirs_read |= CUT;
                    continue;
                }
                let mut path = Vec::with_capacity(dir.len() + sep + name.len());
                path.extend_from_slice(&dir);
                if sep == 1 {
                    path.push(b'/');
                }
                path.extend_from_slice(name);
                if top.len() >= limit && top.last_key_value().is_some_and(|(last, _)| path >= *last)
                {
                    break;
                }
                top.insert(path, *oid);
                if top.len() > limit {
                    top.pop_last();
                }
            }
        }
        collected = top
            .into_iter()
            .map(|(path, oid)| TestFile { path, oid })
            .collect();
        let found = read_imports(
            input.repo,
            &Limits {
                max_blob_bytes: input.opts.max_blob_bytes,
                files_left: left_files,
                bytes_left: left_bytes,
            },
            &collected,
            &py.iter().map(|&i| sources[i].path).collect::<Vec<_>>(),
        );
        tier2 = Some(found);
    }

    for (index, s) in sources.iter().enumerate() {
        let mut flags = chain[s.dir] | tests_chain[s.dir];
        if let Some(c) = s.stem_dir {
            flags |= own[c];
        }
        let info = input.tests.get(s.file).and_then(Option::as_ref);
        let mut hits: BTreeSet<Vec<u8>> = BTreeSet::new();

        // The lookups of the file, counted before any is made.
        let tmpl = templates(s.lang, s.path);
        let mut needed = 0usize;
        let mut under: Vec<(usize, &Cand)> = Vec::new();
        for c in &tmpl {
            match &c.dir {
                Rel::Same => needed += usize::from(usable(s.dir).is_some()),
                Rel::Child(_) => {
                    needed += usize::from(s.stem_dir.is_some_and(|d| usable(d).is_some()));
                }
                Rel::Under { child, .. } => {
                    if let Some(k) = dir_index(child) {
                        needed = needed.saturating_add(have[k][s.dir] as usize);
                        under.push((k, c));
                    }
                }
            }
        }
        if probes_spent || probes_used.saturating_add(needed) > probes_cap {
            // Past the budget: no lookup for this file or a later one.
            probes_spent = true;
            flags |= CUT;
        } else {
            probes_used += needed;
            let (mut lying, mut too_long) = (false, false);
            let mut look = |node: usize, name: &[u8]| {
                let Some(blob) = usable(node).and_then(|scan| find(scan, name)) else {
                    return;
                };
                // A path longer than a changed path may be cannot be a node (the
                // verifier bounds it, R38), the same bound as in tier 2: it is
                // left out, and the file says an entry of a directory was.
                let dir_len = dir_paths[node]
                    .get_or_insert_with(|| Rc::from(trie.path_of(node)))
                    .len();
                let sep = usize::from(dir_len > 0);
                if dir_len.saturating_add(sep).saturating_add(name.len()) > MAX_PATH_BYTES {
                    too_long = true;
                    return;
                }
                // An entry with a file mode must name a blob (R34).
                if !input.repo.is_blob(blob) {
                    lying = true;
                    return;
                }
                let dir = dir_paths[node].get_or_insert_with(|| Rc::from(trie.path_of(node)));
                let mut path = Vec::with_capacity(dir.len() + 1 + name.len());
                path.extend_from_slice(dir);
                if !path.is_empty() {
                    path.push(b'/');
                }
                path.extend_from_slice(name);
                // A file is not its own test. Only the first 17 paths are kept.
                if path != s.path {
                    hits.insert(path);
                    if hits.len() > MAX_TESTS_PER_FILE + 1 {
                        hits.pop_last();
                    }
                }
            };
            for c in &tmpl {
                match &c.dir {
                    Rel::Same => look(s.dir, &c.name),
                    Rel::Child(_) => {
                        if let Some(d) = s.stem_dir {
                            look(d, &c.name);
                        }
                    }
                    Rel::Under { .. } => {}
                }
            }
            // The ancestors that have a test directory, nearest first.
            let mut d = near[s.dir];
            while d != none {
                for &(k, c) in &under {
                    if let Some(&kid) = kids4.get(d).map(|kids| &kids[k]) {
                        look(kid, &c.name);
                    }
                }
                d = if d == 0 || trie.parent[d] == NO_PARENT {
                    none
                } else {
                    near[trie.parent[d]]
                };
            }
            if lying {
                flags |= BAD;
            }
            if too_long {
                flags |= CUT;
            }
        }

        // The tests in order: name matches by path, then the in-file node.
        let mut tests: Vec<(TestKind, Vec<u8>, Vec<usize>, Provenance)> = Vec::new();
        let (first, last) = span[s.file].unwrap_or((0, 0));
        let of_file: Vec<usize> = (first..=last)
            .filter(|&i| input.hunks.get(i).is_some_and(|h| h.file == s.file))
            .collect();
        for path in &hits {
            tests.push((
                TestKind::File,
                path.clone(),
                of_file.clone(),
                Provenance::Approximate,
            ));
        }
        // Python: the test files that import the module and are not a name match,
        // in path order. A test reached both ways keeps the name match.
        let mut extra: BTreeSet<&str> = BTreeSet::new();
        if let (Some(t2), Some(at)) = (tier2.as_ref(), place[index]) {
            flags |= dirs_read;
            flags |= if t2.bad_object { BAD } else { 0 };
            for (reason, on) in [
                ("read_files", t2.read_files),
                ("read_bytes", t2.read_bytes),
                ("imports_truncated", t2.imports_truncated),
            ] {
                if on {
                    extra.insert(reason);
                }
            }
            for &file in &t2.found[at] {
                let path = &collected[file].path;
                if !hits.contains(path) {
                    tests.push((
                        TestKind::File,
                        path.clone(),
                        of_file.clone(),
                        Provenance::Inferred,
                    ));
                }
            }
        }
        let mut ranges_cut = false;
        if let Some(info) = info {
            ranges_cut = info.cut;
            if info.ranges {
                let outside: Vec<usize> = of_file
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| !info.inside.get(j).copied().unwrap_or(false))
                    .map(|(_, &i)| i)
                    .collect();
                if !outside.is_empty() {
                    tests.push((
                        TestKind::InFile,
                        s.path.to_vec(),
                        outside,
                        Provenance::Approximate,
                    ));
                }
            }
        }
        let mut truncated = tests.len() > MAX_TESTS_PER_FILE;
        tests.truncate(MAX_TESTS_PER_FILE);

        let mut links = 0usize;
        'tests: for (kind, path, hunk_ids, provenance) in tests {
            let id = test_id(kind, &path);
            let mut linked = false;
            for i in hunk_ids {
                let h = &input.hunks[i];
                // Past the edge cap, or the node cap for a node that is new: no
                // more, and the edges of a node that is not admitted are dropped.
                if out.edges.len() >= edge_cap
                    || (!admitted.contains(&id) && admitted.len() >= node_cap)
                {
                    capped = true;
                    truncated = true;
                    if linked {
                        links += 1;
                    }
                    continue 'tests;
                }
                if admitted.insert(id.clone()) {
                    let owner = match kind {
                        TestKind::InFile => Some(s.file),
                        TestKind::File => by_new
                            .get_or_insert_with(|| {
                                input
                                    .paths
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(f, p)| Some((p.1?, f)))
                                    .collect()
                            })
                            .get(path.as_slice())
                            .copied(),
                    };
                    out.nodes.push(Node {
                        kind: NodeKind::Test,
                        id: id.clone(),
                        path: escape_text(&path),
                        path_bytes_hex: hex(&path),
                        state: owner
                            .and_then(|f| input.files.get(f))
                            .map_or(DocState::Unchanged, state_of),
                        symbol: None,
                        clause: None,
                    });
                }
                out.edges.extend(Edge::new(
                    EdgeKind::LikelyCovers,
                    id.clone(),
                    h.id.clone(),
                    provenance,
                    vec![hunk_span(h, input.files)],
                    1,
                    None,
                ));
                linked = true;
            }
            if linked {
                links += 1;
            }
        }

        let mut incomplete: BTreeSet<&str> = extra;
        // Rust imports are never read (R83).
        if s.lang == Language::Rust {
            incomplete.insert("import_unsupported");
        }
        if flags & BAD != 0 {
            incomplete.insert("bad_object");
        }
        if flags & CUT != 0 {
            incomplete.insert("dir_entries");
        }
        if ranges_cut {
            incomplete.insert("test_ranges_truncated");
        }
        if truncated {
            incomplete.insert("tests_truncated");
        }
        let checked: &[&str] = match s.lang {
            Language::Rust => &["in_file", "name"],
            Language::Python => &["import", "name"],
        };
        out.test_links[s.file] = Some(TestLinks {
            checked: checked.iter().map(|c| (*c).to_owned()).collect(),
            incomplete: incomplete.into_iter().map(str::to_owned).collect(),
            links,
        });
    }
    if capped {
        out.incomplete.push("test_link_edges");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use review_testkit::{Scenario, TreeEnt, test_links_shared_dirs, tree_scenario, with_timeout};

    use super::super::graph::{EdgeKind, NodeKind};
    use super::super::test_links_rules::{Rel, python_candidates, rust_candidates};
    use super::*;
    use crate::{Model, Options, build_model};

    const OLD: &str = "pub fn one() -> u8 {\n    1\n}\n\n\n\n\npub fn two() -> u8 {\n    2\n}\n";
    const NEW: &str = "pub fn one() -> u8 {\n    10\n}\n\n\n\n\npub fn two() -> u8 {\n    20\n}\n";
    const TEST: &str = "// a test\n";

    fn f(s: &str) -> TreeEnt<'_> {
        TreeEnt::File(s.as_bytes())
    }

    fn scenario(base: &[(&str, TreeEnt)], head: &[(&str, Option<TreeEnt>)]) -> Scenario {
        let b: Vec<(&[u8], TreeEnt)> = base.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        let h: Vec<(&[u8], Option<TreeEnt>)> =
            head.iter().map(|(p, e)| (p.as_bytes(), *e)).collect();
        tree_scenario(&b, &h)
    }

    fn model_of(s: &Scenario) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    fn incomplete<'a>(m: &'a Model, path: &str) -> Vec<&'a str> {
        let f = m
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no file {path}"));
        f.test_links
            .as_ref()
            .unwrap_or_else(|| panic!("{path} has no test_links"))
            .incomplete
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn links(m: &Model, path: &str) -> usize {
        m.files
            .iter()
            .find(|f| f.new_path.as_deref() == Some(path))
            .and_then(|f| f.test_links.as_ref())
            .map_or(usize::MAX, |c| c.links)
    }

    fn line_hunk(new_start: usize, new_len: usize) -> LineHunk {
        LineHunk {
            old_start: 0,
            old_len: 0,
            new_start,
            new_len,
        }
    }

    /// R84: the hunks of a file that lie wholly in a test range. A hunk that
    /// straddles an edge of a range is not inside (it has code outside), a pure
    /// deletion is inside only when its point is strictly inside a range, and
    /// white space never counts as code.
    #[test]
    fn hunks_in_tests_table() {
        let lf =
            "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\nfn b() {}\n";
        // Lines: 0 `fn a`, 1 blank, 2 attribute, 3 `mod tests {`, 4 `#[test]`,
        // 5 `fn t`, 6 `}`, 7 blank, 8 `fn b`.
        for src in [lf.to_owned(), lf.replace('\n', "\r\n")] {
            let at = src.find("#[cfg(test)]").expect("the attribute");
            let end = src
                .find("}\r\n\r\nfn b")
                .or(src.find("}\n\nfn b"))
                .expect("the end")
                + 1;
            let ranges = [(at as u32, end as u32)];
            // (new_start, new_len, inside)
            let table: &[(usize, usize, bool, &str)] = &[
                (0, 1, false, "code before the module"),
                (2, 1, true, "the attribute line of the module"),
                (3, 1, true, "the module header"),
                (4, 1, true, "an indented test attribute"),
                (5, 2, true, "the end of the module"),
                (6, 1, true, "the closing brace"),
                (2, 5, true, "the whole module"),
                (
                    1,
                    2,
                    true,
                    "a blank line and the attribute: white space is not code",
                ),
                (0, 3, false, "straddles the start"),
                (6, 3, false, "straddles the end"),
                (7, 1, false, "a blank line after the module"),
                (8, 1, false, "code after the module"),
                (1, 1, false, "a blank line before the attribute"),
                // A pure deletion: strictly inside a range.
                (0, 0, false, "a deletion at the top"),
                (2, 0, false, "a deletion before the attribute is outside"),
                (3, 0, true, "a deletion inside the module"),
                (4, 0, true, "a deletion before the test attribute"),
                (6, 0, true, "a deletion before the closing brace"),
                (7, 0, false, "a deletion after the module"),
                (9, 0, false, "a deletion at the end of the file"),
                // Out of range: no panic.
                (100, 3, false, "past the file"),
                (100, 0, false, "a deletion past the file"),
            ];
            for (start, len, want, what) in table {
                let got = hunks_in_tests(src.as_bytes(), &ranges, &[line_hunk(*start, *len)]);
                assert_eq!(
                    got,
                    [*want],
                    "{what} ({start}, {len}) crlf={}",
                    src.contains('\r')
                );
            }
            // No ranges: nothing is inside. Several hunks answer in order.
            assert_eq!(
                hunks_in_tests(src.as_bytes(), &[], &[line_hunk(3, 1), line_hunk(4, 0)]),
                [false, false]
            );
            assert_eq!(
                hunks_in_tests(
                    src.as_bytes(),
                    &ranges,
                    &[line_hunk(0, 1), line_hunk(4, 1), line_hunk(8, 1)]
                ),
                [false, true, false]
            );
        }
        // An empty file and an empty list.
        assert_eq!(hunks_in_tests(b"", &[(0, 0)], &[line_hunk(0, 0)]), [false]);
        assert!(hunks_in_tests(b"a\n", &[(0, 1)], &[]).is_empty());
    }

    /// The stage asks the rules about the last two components of a path and
    /// opens the ancestors itself (so the cost of a file is not the depth of its
    /// path). That is the same list as the rules give for the whole path.
    #[test]
    fn a_template_expands_to_the_candidates_of_the_full_path() {
        let paths: &[&[u8]] = &[
            b"a.rs",
            b"src/a.rs",
            b"a/b/c/d.rs",
            b"src/lib.rs",
            b"src/x/mod.rs",
            b"main.rs",
            b"a/b.rs",
            b"Makefile",
            b"\xff/\x07.rs",
            b"pkg/m.py",
            b"pkg/__init__.py",
            b"__init__.py",
            b"a/b/c/__init__.py",
            b"x/y/z/m_test.py",
            b"noext",
            b"a/.rs",
        ];
        for path in paths {
            for lang in [Language::Rust, Language::Python] {
                let full = match lang {
                    Language::Rust => rust_candidates(path),
                    Language::Python => python_candidates(path),
                };
                let components = path.iter().filter(|&&b| b == b'/').count();
                let mut got: Vec<Cand> = Vec::new();
                for t in templates(lang, path) {
                    match t.dir {
                        Rel::Under { child, .. } => {
                            for depth in 0..=components {
                                got.push(Cand {
                                    dir: Rel::Under { depth, child },
                                    name: t.name.clone(),
                                });
                            }
                        }
                        _ => got.push(t),
                    }
                }
                let key = |c: &Cand| format!("{:?}", (&c.dir, &c.name));
                let (mut a, mut b): (Vec<_>, Vec<_>) = (
                    got.iter().map(key).collect(),
                    full.iter().map(key).collect(),
                );
                a.sort();
                b.sort();
                assert_eq!(a, b, "{lang:?} {}", String::from_utf8_lossy(path));
            }
        }
    }

    fn three_tests() -> Scenario {
        scenario(
            &[
                ("src/a.rs", f(OLD)),
                ("tests/a.rs", f(TEST)),
                ("benches/a.rs", f(TEST)),
                ("src/a_test.rs", f(TEST)),
            ],
            &[("src/a.rs", Some(f(NEW)))],
        )
    }

    #[test]
    fn the_node_cap_sets_test_link_edges() {
        let s = three_tests();
        let free = model_of(&s);
        assert_eq!(
            free.nodes
                .iter()
                .filter(|n| n.kind == NodeKind::Test)
                .count(),
            3
        );
        assert!(free.graph.incomplete.is_empty(), "{:?}", free.graph);
        TEST_NODES.with(|c| c.set(2));
        let m = model_of(&s);
        let nodes: Vec<&str> = m
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Test)
            .map(|n| n.path.as_str())
            .collect();
        // The first two in the order of the paths; the third has no node, and so
        // none of its edges.
        assert_eq!(nodes.len(), 2, "{nodes:?}");
        assert_eq!(m.graph.incomplete, ["test_link_edges"]);
        let covers: Vec<_> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers)
            .collect();
        assert_eq!(covers.len(), 4);
        assert!(
            covers
                .iter()
                .all(|e| m.nodes.iter().any(|n| n.id == e.from))
        );
        // The file says it has fewer links than tests, so it never reads
        // "no known test".
        assert_eq!(links(&m, "src/a.rs"), 2);
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["import_unsupported", "tests_truncated"]
        );
    }

    #[test]
    fn the_edge_cap_sets_test_link_edges() {
        let s = three_tests();
        COVER_EDGES.with(|c| c.set(3));
        let m = model_of(&s);
        // 2 hunks: the first test takes 2 edges, the second 1, and the third none
        // and has no node.
        let covers = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::LikelyCovers)
            .count();
        assert_eq!(covers, 3);
        assert_eq!(
            m.nodes.iter().filter(|n| n.kind == NodeKind::Test).count(),
            2
        );
        assert_eq!(m.graph.incomplete, ["test_link_edges"]);
        assert_eq!(links(&m, "src/a.rs"), 2);
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["import_unsupported", "tests_truncated"]
        );
    }

    /// One tree object is named by 1,000 directories and holds `tests`, which is
    /// one tree object too: three trees are listed in all, however many
    /// directories name them.
    #[test]
    fn a_1000_directory_tree_shared_is_read_once() {
        let s = test_links_shared_dirs(1000, OLD.as_bytes(), NEW.as_bytes(), TEST.as_bytes());
        // Measured: under a minute in a debug build; the limit is far above.
        let (m, listed) = with_timeout(Duration::from_secs(600), "1,000 directories", move || {
            LISTINGS.with(|c| c.set(0));
            let m = model_of(&s);
            (m, LISTINGS.with(std::cell::Cell::get))
        });
        assert_eq!(listed, 3, "the root, the shared directory and its tests");
        assert_eq!(m.files.len(), 1000);
        assert!(
            m.files
                .iter()
                .all(|f| f.test_links.as_ref().is_some_and(|c| c.links == 1))
        );
        assert_eq!(
            m.nodes.iter().filter(|n| n.kind == NodeKind::Test).count(),
            1000
        );
    }

    /// A path 1,024 directories deep, with a `tests` directory at every level:
    /// each directory is listed once, and so is each `tests`.
    #[test]
    fn a_1024_deep_path_with_a_tests_dir_at_every_level() {
        let dirs = |k: usize| "d/".repeat(k);
        let mut paths = vec![format!("{}a.rs", dirs(1024))];
        for k in 0..=1024 {
            paths.push(format!("{}tests/a.rs", dirs(k)));
        }
        // Each test file has its own bytes, so no two `tests` directories are one
        // tree object (the cache would read them once).
        let texts: Vec<String> = (0..paths.len()).map(|i| format!("// test {i}\n")).collect();
        let base: Vec<(&str, TreeEnt)> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), if i == 0 { f(OLD) } else { f(&texts[i]) }))
            .collect();
        let s = scenario(&base, &[(paths[0].as_str(), Some(f(NEW)))]);
        let (m, listed) = with_timeout(Duration::from_secs(600), "1,024 deep", move || {
            LISTINGS.with(|c| c.set(0));
            let m = model_of(&s);
            (m, LISTINGS.with(std::cell::Cell::get))
        });
        // 1,025 directories (the root and 1,024) and 1,025 `tests` of them.
        assert_eq!(listed, 2 * 1025);
        let path = format!("{}a.rs", dirs(1024));
        assert_eq!(links(&m, &path), 16);
        assert_eq!(
            incomplete(&m, &path),
            ["import_unsupported", "tests_truncated"]
        );
    }

    /// A source path of `MAX_PATH_BYTES` has the tests beside it in a directory:
    /// a test path is a test node only if it fits the bound too, as in tier 2. A
    /// longer one is not a node, and the file says `dir_entries`. A path at the
    /// bound is a node.
    #[test]
    fn a_tier_1_test_path_over_the_path_limit_is_no_node_and_says_dir_entries() {
        // `tests/test_a.rs` is 15 bytes past the directory: with 4,081 bytes of
        // directories the test path is exactly 4,096, with 4,082 it is 4,097.
        // The source path is `<dirs>a.rs`, 4 bytes past them.
        // 1,001 directories (the limit is 1,024), one of them with a longer name.
        let dirs = |n: usize| format!("{}{}/", "ddd/".repeat(1_000), "e".repeat(n - 4_001));
        for (len, node) in [(4_081, true), (4_082, false)] {
            let d = dirs(len);
            assert_eq!(d.len(), len);
            let (src, test) = (format!("{d}a.rs"), format!("{d}tests/test_a.rs"));
            assert_eq!(test.len(), len + 15);
            let s = scenario(
                &[(src.as_str(), f(OLD)), (test.as_str(), f(TEST))],
                &[(src.as_str(), Some(f(NEW)))],
            );
            let m = with_timeout(Duration::from_secs(600), "a deep path", move || {
                model_of(&s)
            });
            let nodes = m.nodes.iter().filter(|n| n.kind == NodeKind::Test).count();
            if node {
                assert_eq!(nodes, 1, "a test path of 4,096 bytes is a node");
                assert_eq!(links(&m, &src), 1);
                assert_eq!(incomplete(&m, &src), ["import_unsupported"]);
            } else {
                assert_eq!(nodes, 0, "a test path of 4,097 bytes is no node");
                assert_eq!(links(&m, &src), 0);
                assert_eq!(incomplete(&m, &src), ["dir_entries", "import_unsupported"]);
            }
        }
    }

    /// A Rust side with more test items than `MAX_TEST_RANGES` says
    /// `test_ranges_truncated` on its file: later test code may get in-file
    /// edges. Exactly at the bound it does not.
    #[test]
    fn more_than_1024_test_items_say_test_ranges_truncated() {
        let tests = |n: usize| -> String {
            (0..n)
                .map(|i| format!("#[test]\nfn t{i}() {{}}\n"))
                .collect()
        };
        let model_with = |n: usize| {
            let old = format!("pub fn one() -> u8 {{\n    1\n}}\n\n{}", tests(n));
            let new = format!("pub fn one() -> u8 {{\n    10\n}}\n\n{}", tests(n));
            let s = scenario(&[("src/a.rs", f(&old))], &[("src/a.rs", Some(f(&new)))]);
            with_timeout(Duration::from_secs(600), "1,025 tests", move || {
                model_of(&s)
            })
        };
        let at = model_with(1_024);
        assert_eq!(incomplete(&at, "src/a.rs"), ["import_unsupported"]);
        let over = model_with(1_025);
        assert_eq!(
            incomplete(&over, "src/a.rs"),
            ["import_unsupported", "test_ranges_truncated"]
        );
        // The hunk is outside every test item, so the in-file node still links it.
        assert_eq!(links(&over, "src/a.rs"), 1);
    }

    /// A file is never its own test: `benches/a.rs` is a changed Rust source
    /// (`benches` is not a test directory for the content kind), and the root
    /// candidate `benches/a.rs` is itself. No node is made for it.
    #[test]
    fn a_changed_bench_is_never_its_own_test() {
        let s = scenario(
            &[("benches/a.rs", f(OLD))],
            &[("benches/a.rs", Some(f(NEW)))],
        );
        let m = model_of(&s);
        assert!(m.nodes.iter().all(|n| n.kind != NodeKind::Test));
        assert_eq!(links(&m, "benches/a.rs"), 0);
        assert_eq!(incomplete(&m, "benches/a.rs"), ["import_unsupported"]);
        // A real test of the bench is still found: only the file itself is out.
        let s = scenario(
            &[("benches/a.rs", f(OLD)), ("tests/a.rs", f(TEST))],
            &[("benches/a.rs", Some(f(NEW)))],
        );
        let m = model_of(&s);
        let nodes: Vec<&str> = m
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Test)
            .map(|n| n.path.as_str())
            .collect();
        assert_eq!(nodes, ["tests/a.rs"]);
        assert_eq!(links(&m, "benches/a.rs"), 1);
    }

    /// The entries the stage may list in all: past them a directory is not read,
    /// and every file that needed it says `dir_entries`.
    #[test]
    fn the_entry_budget_stops_the_directories_after_it() {
        let s = three_tests();
        ENTRIES_TOTAL.with(|c| c.set(2));
        let m = model_of(&s);
        // The root has 3 entries: two are listed (a cut), the budget is then spent
        // and no other directory is read.
        assert_eq!(
            incomplete(&m, "src/a.rs"),
            ["dir_entries", "import_unsupported"]
        );
        assert_eq!(links(&m, "src/a.rs"), 0);
        assert!(m.nodes.iter().all(|n| n.kind != NodeKind::Test));
    }

    /// The lookups of names the stage may make in all: a file that does not fit
    /// is not looked up at all, and neither is a later one.
    #[test]
    fn the_lookup_budget_stops_the_files_after_it() {
        // Each file looks up its 3 same-directory names and 2 in `tests/`.
        let s = scenario(
            &[
                ("src/a.rs", f(OLD)),
                ("src/b.rs", f(OLD)),
                ("src/c.rs", f(OLD)),
                ("tests/a.rs", f(TEST)),
                ("tests/b.rs", f(TEST)),
                ("tests/c.rs", f(TEST)),
            ],
            &[
                ("src/a.rs", Some(f(NEW))),
                ("src/b.rs", Some(f(NEW))),
                ("src/c.rs", Some(f(NEW))),
            ],
        );
        let free = model_of(&s);
        for p in ["src/a.rs", "src/b.rs", "src/c.rs"] {
            assert_eq!(links(&free, p), 1, "{p}");
            assert_eq!(incomplete(&free, p), ["import_unsupported"], "{p}");
        }
        PROBES_TOTAL.with(|c| c.set(7));
        let m = model_of(&s);
        assert_eq!(links(&m, "src/a.rs"), 1);
        assert_eq!(incomplete(&m, "src/a.rs"), ["import_unsupported"]);
        for p in ["src/b.rs", "src/c.rs"] {
            assert_eq!(links(&m, p), 0, "{p}");
            assert_eq!(
                incomplete(&m, p),
                ["dir_entries", "import_unsupported"],
                "{p}"
            );
        }
    }
}
