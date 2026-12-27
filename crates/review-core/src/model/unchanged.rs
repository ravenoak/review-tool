//! The scan of unchanged files for `uses` (R79, ADR 0025).
//!
//! A change to a function can break a caller that the diff does not touch. The
//! scan reads the unchanged Rust and Python files in the directories of the
//! changed files, at the head, and hands the ones that mention a changed name to
//! the `uses` stage (R78) as files with no evidence span: no `files` entry names
//! them. The stage then finds the uses, and the definitions of the changed names
//! in them count for the `approximate` test.
//!
//! The scan only reads. It reads the head tree through gix: never the work tree,
//! never a shell, never the network. The files are data that gets parsed, never
//! run (I2).
//!
//! * Directories. The parent directories, in the head tree, of the new path of
//!   each changed file that has one, and of the old path of each file that was
//!   deleted or renamed (a caller of a symbol that left with its file sits there;
//!   a directory that is gone at the head is empty). The pass is the one of
//!   `governs`: a trie of the directories, one top-down walk, one scan for each
//!   tree object whatever directories name it, the shallowest first, and a total
//!   of entries (`MAX_SCAN_ENTRIES_TOTAL`) that the deepest directories go
//!   without when it runs out. A directory is scanned for at most
//!   `MAX_DIR_ENTRIES` entries. A tree is never trusted to be sorted, and a lying
//!   or corrupt one gives no entries and `bad_object`. A name that repeats in a
//!   directory, whatever the kinds of the entries, also says `bad_object`. One
//!   entry is kept: a blob before a tree before a symlink before a submodule,
//!   and the smallest object id among equal kinds. The model is built either
//!   way.
//! * Candidates. A regular blob (never a symlink, a submodule or a tree) whose
//!   name has the extension of Rust or Python and whose path is at most
//!   `MAX_PATH_BYTES` long, as a changed path is (a longer one is not scanned and
//!   `uses_paths` says so), and which is not the path of a changed file. A
//!   changed path whose blob is the one it had (a mode change, an exact rename,
//!   with no not-analyzed reason) is a candidate, for nothing else reads it. A
//!   file with no hunks because it is binary or over a cap did change, and is not. Only
//!   the first `max_graph_read_files + 1` in path order are kept while the
//!   directories are scanned, so the memory is bounded by that and not by the
//!   directories.
//! * Reads. For each candidate in path order: count it against
//!   `max_graph_read_files`, read its header size and skip a blob over
//!   `max_blob_bytes` without reading it, count the bytes against
//!   `max_graph_read_bytes`, read it and run the prefilter. A file with no hit
//!   is dropped. A blob that sits at many paths is read, prefiltered and parsed
//!   once; the file count is per path.
//! * Parses. The files with a hit, the densest first (hits per byte, compared
//!   exactly with integers, then by path), each parsed with the policy of the
//!   changed files and charged to the model's parse budget. The output is in
//!   path order. The output is a pure function of the head tree, N and the
//!   options (I5): nothing here depends on the order of the entries of a tree,
//!   and no clock is read.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::facts::walk_cap;
use super::governs::{FilePaths, MAX_DIR_ENTRIES, Row, Trie, one_per_name};
use super::language::{Language, language_for_path};
use super::symbols::{Class, NO_ENCLOSING, Symbols, collect};
use super::uses::Names;
use crate::Options;
use crate::changes::{FileChange, MAX_PATH_BYTES, Status};
use crate::parse::{Limits, MAX_PARSE_SIDE_BYTES, Parsers, Verdict};
use crate::repo::{EntryKind, MAX_TREE_BYTES, Repo};

#[cfg(test)]
thread_local! {
    /// How many directories (tree objects) the scan listed on this thread.
    pub(crate) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many blobs the scan read on this thread (a header read is not one).
    pub(crate) static BLOB_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many parses the scan made on this thread.
    pub(crate) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many prefilters the scan ran on this thread.
    pub(crate) static PREFILTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The directory-entry total a test runs the scan with, in place of
    /// `MAX_SCAN_ENTRIES_TOTAL`.
    pub(crate) static SCAN_ENTRIES_TOTAL: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_SCAN_ENTRIES_TOTAL) };
}

/// The most directory entries the scan lists in one model (R79): 16 directories
/// of the cap of one. The retained names of the candidates are bounded by it
/// (about 70 bytes an entry, 70 MB). A round bound, not a measured limit.
pub(crate) const MAX_SCAN_ENTRIES_TOTAL: usize = 1_048_576;

fn entries_total() -> usize {
    #[cfg(test)]
    return SCAN_ENTRIES_TOTAL.with(|c| c.get());
    #[cfg(not(test))]
    MAX_SCAN_ENTRIES_TOTAL
}

/// Steps of the descent that a search for non-ASCII names may take, for each
/// byte of the file and in all. Past it the prefilter says "a hit": a file kept
/// for nothing costs a parse that the budget bounds, and a file dropped for
/// nothing loses an edge (R79).
const WIDE_STEPS_PER_BYTE: u64 = 4;
const WIDE_STEPS_BASE: u64 = 1_024;

/// The counters of the model the scan spends from: the parse parsers and the
/// charge against `max_total_parse_bytes`, and the identifier records against
/// `max_index_records` (R56, R75).
pub(crate) struct Meters<'a> {
    pub parsers: &'a mut Parsers,
    pub parse_used: &'a mut u64,
    pub parse_spent: &'a mut bool,
    pub idents_used: &'a mut usize,
}

/// An unchanged file that was read, had a name of N in it and parsed clean. Its
/// `symbols` keep only the identifiers that name something in N, and every
/// definition (the enclosing definitions and the catalog need them).
pub(crate) struct ScanFile {
    pub path: Vec<u8>,
    pub lang: Language,
    pub symbols: Rc<Symbols>,
    pub src: Rc<Vec<u8>>,
}

/// What the scan found: the files, in path order, and the `graph.incomplete`
/// codes of the scan.
#[derive(Default)]
pub(crate) struct ScanOut {
    pub files: Vec<ScanFile>,
    pub incomplete: Vec<&'static str>,
    /// What the scan spent of the model-wide read counters: the candidate paths
    /// it counted and the bytes it counted (R79). The test-links stage gets the
    /// rest (R85).
    pub reads: (usize, u64),
}

/// Whether `b` can be part of an ASCII identifier.
fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The result of the search of one position for a name with a non-ASCII byte.
enum Wide {
    Hit,
    Miss,
    Spent,
}

/// Whether a name of `wide` (sorted) is a prefix of `tail`. It narrows the range
/// of names byte by byte, so a miss ends where the bytes stop agreeing, and it
/// spends one of `steps` for each byte that agrees.
fn wide_match(wide: &[Box<[u8]>], tail: &[u8], steps: &mut u64) -> Wide {
    let (mut lo, mut hi) = (0usize, wide.len());
    let mut d = 0usize;
    loop {
        let range = wide.get(lo..hi).unwrap_or_default();
        let Some(first) = range.first() else {
            return Wide::Miss;
        };
        // In a range of names that share `d` bytes the shortest comes first: if
        // it has `d` bytes it is the prefix of `tail` itself.
        if first.len() == d {
            return Wide::Hit;
        }
        let Some(&b) = tail.get(d) else {
            return Wide::Miss;
        };
        if *steps == 0 {
            return Wide::Spent;
        }
        *steps -= 1;
        let from = range.partition_point(|n| n.get(d).is_none_or(|&x| x < b));
        let to = range.partition_point(|n| n.get(d).is_none_or(|&x| x <= b));
        hi = lo.saturating_add(to);
        lo = lo.saturating_add(from);
        d += 1;
    }
}

/// The number of tokens of `src` that name something in N (R79). A token is a
/// maximal run of ASCII letters, digits and `_`, compared with N by binary
/// search; a non-ASCII byte ends it. A name with a non-ASCII byte is searched
/// as bytes, from a position that is not inside an ASCII identifier or in the
/// middle of a character. Exact bytes: no normalization. A name in a comment or
/// a string is a hit too, and costs only time. The count is 0 only when no
/// occurrence of any name can exist in the file, so a file with 0 is dropped
/// without a parse.
pub(crate) fn prefilter(src: &[u8], names: &Names) -> u32 {
    if names.is_empty() {
        return 0;
    }
    let mut hits = 0u32;
    for run in src.split(|&b| !is_ident(b)) {
        if !run.is_empty() && names.lookup(run).is_some() {
            hits = hits.saturating_add(1);
        }
    }
    if names.wide().is_empty() {
        return hits;
    }
    let mut steps = u64::try_from(src.len())
        .unwrap_or(u64::MAX)
        .saturating_mul(WIDE_STEPS_PER_BYTE)
        .saturating_add(WIDE_STEPS_BASE);
    let mut after_ident = false;
    for (at, &b) in src.iter().enumerate() {
        // A name starts at a character, and not inside an ASCII identifier.
        let can_start = !after_ident && !(0x80..0xC0).contains(&b);
        after_ident = is_ident(b);
        if !can_start || !names.wide_starts_with(b) {
            continue;
        }
        match wide_match(names.wide(), src.get(at..).unwrap_or_default(), &mut steps) {
            Wide::Hit => hits = hits.saturating_add(1),
            Wide::Miss => {}
            // The bound ran out: a file is never dropped for it.
            Wide::Spent => return hits.max(1),
        }
    }
    hits
}

/// A candidate: an entry of a directory, with the directory's path shared.
struct Cand {
    dir: Rc<[u8]>,
    name: Vec<u8>,
    oid: gix::ObjectId,
    lang: Language,
}

/// The parts of the path `dir/name` (just `name` for the root), so that two
/// paths are compared without building either.
fn pieces<'a>(dir: &'a [u8], name: &'a [u8]) -> [&'a [u8]; 3] {
    if dir.is_empty() {
        [&[], &[], name]
    } else {
        [dir, b"/", name]
    }
}

/// The order of the paths `a.0/a.1` and `b.0/b.1` as byte strings.
fn cmp_paths(a: (&[u8], &[u8]), b: (&[u8], &[u8])) -> Ordering {
    let (pa, pb) = (pieces(a.0, a.1), pieces(b.0, b.1));
    let (mut i, mut j, mut x, mut y) = (0usize, 0usize, 0usize, 0usize);
    loop {
        while pa.get(i).is_some_and(|p| x >= p.len()) {
            i += 1;
            x = 0;
        }
        while pb.get(j).is_some_and(|p| y >= p.len()) {
            j += 1;
            y = 0;
        }
        let (Some(ra), Some(rb)) = (pa.get(i), pb.get(j)) else {
            return pa.get(i).is_some().cmp(&pb.get(j).is_some());
        };
        let (ra, rb) = (
            ra.get(x..).unwrap_or_default(),
            rb.get(y..).unwrap_or_default(),
        );
        let n = ra.len().min(rb.len());
        match ra
            .get(..n)
            .unwrap_or_default()
            .cmp(rb.get(..n).unwrap_or_default())
        {
            Ordering::Equal => {
                x += n;
                y += n;
            }
            other => return other,
        }
    }
}

impl Cand {
    fn path(&self) -> Vec<u8> {
        pieces(&self.dir, &self.name).concat()
    }
}

impl PartialEq for Cand {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Cand {}

impl PartialOrd for Cand {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Cand {
    fn cmp(&self, other: &Self) -> Ordering {
        cmp_paths((&self.dir, &self.name), (&other.dir, &other.name))
            .then_with(|| self.oid.cmp(&other.oid))
    }
}

/// What one scan of a tree object kept. Nothing here depends on the directory
/// that named the tree, so every directory that names it reuses it.
struct TreeScan {
    /// What the scan costs the budget: the entries it visited, at least 1, and
    /// the size of the tree over 64 bytes (a tree that decodes nothing is not
    /// free).
    charge: usize,
    /// The tree was not a tree, did not decode or could not be read.
    failed: bool,
    /// The tree failed, an entry's object cannot be a tree, or a name occurs
    /// twice in it, of any kind: `bad_object`.
    bad: bool,
    /// The tree has more entries than the scan could take: `dir_entries`.
    cut: bool,
    /// The candidates were collected.
    has_files: bool,
    /// The child trees whose names some directory of the trie has. A name that
    /// occurs twice keeps one entry: a blob before a tree before a symlink
    /// before a submodule, and the smallest object id among equal kinds, so the
    /// answer does not depend on the order of the entries.
    kids: BTreeMap<Vec<u8>, gix::ObjectId>,
    /// The regular blobs of a Rust or Python name, in name order, a name once.
    cands: Vec<(Vec<u8>, gix::ObjectId, Language)>,
}

/// Scans tree `id` for at most `max` entries. It keeps the child trees that
/// `child_names` names and, if `want_files`, the candidate blobs.
fn scan_tree_once(
    repo: &Repo,
    id: gix::ObjectId,
    max: usize,
    child_names: &BTreeSet<&[u8]>,
    want_files: bool,
) -> TreeScan {
    #[cfg(test)]
    LISTINGS.with(|c| c.set(c.get() + 1));
    let mut scan = TreeScan {
        charge: 1,
        failed: false,
        bad: false,
        cut: false,
        has_files: want_files,
        kids: BTreeMap::new(),
        cands: Vec::new(),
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
    // only by comparing all of them, whatever their kind (G1).
    let mut rows: Vec<Row> = Vec::new();
    let scanned = repo.scan_tree(id, max, |name, kind, oid| {
        visited += 1;
        rows.push((name.to_vec(), kind, oid));
    });
    scan.charge = visited.max(by_size).max(1);
    match scanned {
        Ok(Some(more)) => scan.cut = more,
        // A directory mode that names no tree, or a tree that does not decode:
        // no entries, and the model says so (R34).
        Ok(None) | Err(_) => {
            scan.failed = true;
            scan.bad = true;
            return scan;
        }
    }
    // One entry for each name, in name order and the same one whatever the order
    // of the tree's (I5). A name that repeats is a malformed tree: the model says
    // so (`bad_object`).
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
                if want_files && let Some(lang) = language_for_path(&name) {
                    scan.cands.push((name, oid, lang));
                }
            }
            EntryKind::Link | EntryKind::Commit => {}
        }
    }
    scan
}

/// The directories in the order of the pass: shallowest first, and inside a
/// depth by the order of the parent and then by name, so the order depends only
/// on the paths, never on the order of the changed files or of a tree.
pub(super) fn pass_order(trie: &Trie<'_>) -> Vec<usize> {
    let count = trie.parent.len();
    let mut depth = vec![0usize; count];
    let mut levels: Vec<Vec<usize>> = Vec::new();
    for dir in 0..count {
        let d = if dir == 0 {
            0
        } else {
            trie.parent
                .get(dir)
                .and_then(|&p| depth.get(p))
                .map_or(0, |&p| p + 1)
        };
        if let Some(slot) = depth.get_mut(dir) {
            *slot = d;
        }
        if levels.len() <= d {
            levels.resize_with(d + 1, Vec::new);
        }
        if let Some(level) = levels.get_mut(d) {
            level.push(dir);
        }
    }
    let mut rank = vec![0usize; count];
    let mut order = Vec::with_capacity(count);
    for mut level in levels {
        level.sort_by(|&a, &b| {
            let key = |x: usize| {
                (
                    trie.parent
                        .get(x)
                        .and_then(|&p| rank.get(p))
                        .copied()
                        .unwrap_or(0),
                    trie.name.get(x).copied().unwrap_or_default(),
                )
            };
            key(a).cmp(&key(b))
        });
        for &dir in &level {
            if let Some(r) = rank.get_mut(dir) {
                *r = order.len();
            }
            order.push(dir);
        }
    }
    order
}

/// What the read of one blob gave, by blob id.
enum Probe {
    /// Not read, unreadable, or no name in it.
    Skip,
    /// Read, and a name of N occurs.
    Hit { src: Rc<Vec<u8>>, hits: u32 },
}

/// A candidate that hit, for the order of the parses.
struct Kept<'a> {
    cand: &'a Cand,
    src: Rc<Vec<u8>>,
    hits: u32,
}

/// What the changed files add to the directories of the scan beyond the new
/// path of each (R79).
#[derive(Default)]
pub(crate) struct ScanScope<'a> {
    /// The old path of each deleted or renamed file: its directory is scanned,
    /// for a caller of a symbol that left with the file. A copy keeps its source
    /// where it was, so it is not here.
    pub gone: Vec<&'a [u8]>,
    /// The new path of each changed file whose content is what it was (a mode
    /// change or an exact rename: equal blobs, and no not-analyzed reason). No
    /// other stage reads it, so the scan treats it as an unchanged candidate
    /// (F2). A file with no hunks for another reason (binary, over a cap)
    /// changed, and is not here.
    pub same_content: BTreeSet<&'a [u8]>,
}

impl<'a> ScanScope<'a> {
    /// `same_content[i]` says whether `changes[i]` has the content it had.
    pub(crate) fn of(changes: &'a [FileChange], same_content: &[bool]) -> Self {
        ScanScope {
            same_content: changes
                .iter()
                .zip(same_content)
                .filter(|&(_, &none)| none)
                .filter_map(|(c, _)| c.new_path.as_deref())
                .collect(),
            gone: changes
                .iter()
                .filter(|c| matches!(c.status, Status::Deleted | Status::Renamed))
                .filter_map(|c| c.old_path.as_deref())
                .collect(),
        }
    }
}

/// The unchanged files of the directories of the changed files, at the head
/// (R79). With no name in N nothing is listed or read.
pub(crate) fn scan_unchanged(
    repo: &Repo,
    head: gix::ObjectId,
    paths: &[FilePaths<'_>],
    scope: &ScanScope<'_>,
    names: &Names,
    opts: &Options,
    meters: &mut Meters<'_>,
) -> ScanOut {
    let mut out = ScanOut::default();
    if names.is_empty() {
        return out;
    }
    let mut flags: BTreeSet<&'static str> = BTreeSet::new();

    // The trie of the directories, from the new path of each file that has one,
    // and the names of the changed files in each (they are not candidates). The
    // old directory of a file that left is scanned too; its old name is no
    // candidate to skip, for nothing of that name need be there.
    let mut trie = Trie::new();
    let mut changed: BTreeMap<usize, BTreeSet<&[u8]>> = BTreeMap::new();
    for new in paths.iter().filter_map(|(_, new)| *new) {
        let (dir, last) = trie.dir_of(new);
        let skip = changed.entry(dir).or_default();
        // A path whose content is what it was is read here, like an unchanged one.
        if !scope.same_content.contains(new) {
            skip.insert(last);
        }
    }
    for old in &scope.gone {
        let (dir, _) = trie.dir_of(old);
        changed.entry(dir).or_default();
    }
    if changed.is_empty() {
        return out;
    }
    let count = trie.parent.len();
    let child_names: BTreeSet<&[u8]> = trie.name.iter().skip(1).copied().collect();
    let Ok(root) = repo.tree_id_of(head) else {
        out.incomplete.push("bad_object");
        return out;
    };

    // One top-down pass. A tree object that was scanned before, at any depth, is
    // not read or charged again.
    let mut tree: Vec<Option<gix::ObjectId>> = vec![None; count];
    if let Some(slot) = tree.first_mut() {
        *slot = Some(root);
    }
    let mut budget = entries_total();
    let mut scans: BTreeMap<gix::ObjectId, TreeScan> = BTreeMap::new();
    // The first `max_graph_read_files + 1` paths of all the candidates, in path
    // order: one more than is read, so that a further file is known.
    let limit = opts.max_graph_read_files.saturating_add(1);
    let mut top: BTreeSet<Cand> = BTreeSet::new();
    for dir in pass_order(&trie) {
        let Some(id) = tree.get(dir).copied().flatten() else {
            continue;
        };
        let want = changed.contains_key(&dir);
        let usable = scans.get(&id).is_some_and(|s| !want || s.has_files);
        if !usable {
            // The budget is spent: this directory is not read, and neither are
            // the ones under it, whose trees only a read of it would name.
            if budget == 0 {
                flags.insert("dir_entries");
                continue;
            }
            let scan = scan_tree_once(repo, id, MAX_DIR_ENTRIES.min(budget), &child_names, want);
            // What the scan visited is spent, whether or not it succeeded.
            budget = budget.saturating_sub(scan.charge);
            if scan.bad {
                flags.insert("bad_object");
            }
            if scan.cut {
                flags.insert("dir_entries");
            }
            scans.insert(id, scan);
        }
        let Some(scan) = scans.get(&id) else { continue };
        if scan.failed {
            continue;
        }
        for (&(_, name), &child) in trie.index.range((dir, &[][..])..(dir + 1, &[][..])) {
            if let (Some(&oid), Some(slot)) = (scan.kids.get(name), tree.get_mut(child)) {
                *slot = Some(oid);
            }
        }
        if !want || scan.cands.is_empty() {
            continue;
        }
        let dir_path: Rc<[u8]> = Rc::from(trie.path_of(dir));
        let skip = changed.get(&dir);
        for (name, oid, lang) in &scan.cands {
            if skip.is_some_and(|s| s.contains(name.as_slice())) {
                continue;
            }
            // No path is longer than a changed one may be (R38): a node holds the
            // path, and the verifier bounds its hex before it decodes it (R80).
            if pieces(&dir_path, name)
                .iter()
                .map(|p| p.len())
                .sum::<usize>()
                > MAX_PATH_BYTES
            {
                flags.insert("uses_paths");
                continue;
            }
            // The names of a directory ascend, and so do its paths: once one is
            // past the last kept path, so are the rest.
            if top.len() >= limit
                && top.last().is_some_and(|last| {
                    cmp_paths((&dir_path, name), (&last.dir, &last.name)) != Ordering::Less
                })
            {
                break;
            }
            top.insert(Cand {
                dir: Rc::clone(&dir_path),
                name: name.clone(),
                oid: *oid,
                lang: *lang,
            });
            if top.len() > limit {
                top.pop_last();
            }
        }
    }
    drop(scans);

    // Each candidate in path order: count it, size it, read it, prefilter it.
    let mut probes: BTreeMap<gix::ObjectId, Probe> = BTreeMap::new();
    let (mut files_used, mut bytes_used) = (0usize, 0u64);
    let mut kept: Vec<Kept<'_>> = Vec::new();
    for cand in &top {
        if files_used >= opts.max_graph_read_files {
            flags.insert("uses_files");
            break;
        }
        files_used += 1;
        if !probes.contains_key(&cand.oid) {
            // The size comes from the header: a blob over the cap is never read.
            let size = match repo.blob_size(cand.oid) {
                Ok(size) => size,
                Err(_) => {
                    flags.insert("bad_object");
                    probes.insert(cand.oid, Probe::Skip);
                    continue;
                }
            };
            if size > opts.max_blob_bytes {
                flags.insert("uses_bytes");
                probes.insert(cand.oid, Probe::Skip);
                continue;
            }
            if bytes_used.saturating_add(size) > opts.max_graph_read_bytes {
                flags.insert("uses_bytes");
                break;
            }
            bytes_used = bytes_used.saturating_add(size);
            let src = match repo.read_blob(cand.oid) {
                Ok(src) => src,
                Err(_) => {
                    flags.insert("bad_object");
                    probes.insert(cand.oid, Probe::Skip);
                    continue;
                }
            };
            #[cfg(test)]
            BLOB_READS.with(|c| c.set(c.get() + 1));
            // A header that lied about the size: the bytes are not trusted.
            let len = u64::try_from(src.len()).unwrap_or(u64::MAX);
            if len > opts.max_blob_bytes {
                flags.insert("bad_object");
                probes.insert(cand.oid, Probe::Skip);
                continue;
            }
            bytes_used = bytes_used.saturating_add(len.saturating_sub(size));
            #[cfg(test)]
            PREFILTERS.with(|c| c.set(c.get() + 1));
            let hits = prefilter(&src, names);
            probes.insert(
                cand.oid,
                if hits == 0 {
                    Probe::Skip
                } else {
                    Probe::Hit {
                        src: Rc::new(src),
                        hits,
                    }
                },
            );
        }
        if let Some(Probe::Hit { src, hits }) = probes.get(&cand.oid) {
            kept.push(Kept {
                cand,
                src: Rc::clone(src),
                hits: *hits,
            });
        }
    }
    drop(probes);

    // The densest first: hits per byte, compared exactly (a hit file is not
    // empty), then by path. A path with a blob that was parsed before reuses it.
    kept.sort_by(|a, b| {
        let (la, lb) = (a.src.len() as u128, b.src.len() as u128);
        (u128::from(b.hits) * la)
            .cmp(&(u128::from(a.hits) * lb))
            .then_with(|| a.cand.cmp(b.cand))
    });
    let mut parsed: BTreeMap<(gix::ObjectId, Language), Option<Rc<Symbols>>> = BTreeMap::new();
    for k in kept {
        let key = (k.cand.oid, k.cand.lang);
        let symbols = match parsed.get(&key) {
            Some(done) => done.clone(),
            None => {
                let got = parse_one(k.cand.lang, &k.src, names, opts, meters, &mut flags);
                parsed.insert(key, got.clone());
                got
            }
        };
        if let Some(symbols) = symbols {
            out.files.push(ScanFile {
                path: k.cand.path(),
                lang: k.cand.lang,
                symbols,
                src: k.src,
            });
        }
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out.incomplete = flags.into_iter().collect();
    out.reads = (files_used, bytes_used);
    out
}

/// Parses one hit file with the policy of the changed files (R56) and returns
/// its symbols, or `None` and the code that says why not.
fn parse_one(
    lang: Language,
    src: &[u8],
    names: &Names,
    opts: &Options,
    meters: &mut Meters<'_>,
    flags: &mut BTreeSet<&'static str>,
) -> Option<Rc<Symbols>> {
    let len = u64::try_from(src.len()).unwrap_or(u64::MAX);
    // A side over the parse cap is never parsed and costs no charge.
    if src.len() > MAX_PARSE_SIDE_BYTES {
        flags.insert("uses_parse_budget");
        return None;
    }
    // The parser takes UTF-8 only, and a file that is not is not parsed.
    if std::str::from_utf8(src).is_err() {
        flags.insert("uses_unparsed");
        return None;
    }
    if *meters.parse_spent || meters.parse_used.saturating_add(len) > opts.max_total_parse_bytes {
        *meters.parse_spent = true;
        flags.insert("uses_parse_budget");
        return None;
    }
    // The length now, and the bytes the lexer served beyond it after the parse.
    *meters.parse_used = meters.parse_used.saturating_add(len);
    let room = opts.max_index_records.saturating_sub(*meters.idents_used);
    #[cfg(test)]
    PARSES.with(|c| c.set(c.get() + 1));
    let (verdict, counters, got) = meters
        .parsers
        .parse_with(lang, src, Limits::DEFAULT, |tree| {
            collect(lang, tree, src, walk_cap(src.len()), room)
        });
    *meters.parse_used = meters
        .parse_used
        .saturating_add(counters.served.saturating_sub(len));
    if *meters.parse_used > opts.max_total_parse_bytes {
        *meters.parse_spent = true;
    }
    match verdict {
        Verdict::Clean => {}
        Verdict::Budget(_) => {
            flags.insert("uses_parse_budget");
            return None;
        }
        Verdict::Error(_) => {
            flags.insert("uses_unparsed");
            return None;
        }
    }
    let Some((mut symbols, cut)) = got.flatten() else {
        flags.insert("symbols_walk");
        return None;
    };
    *meters.idents_used = meters.idents_used.saturating_add(symbols.idents.len());
    if cut {
        flags.insert("uses_records");
    }
    // Keep the records that name something in N: the stage reads no other.
    symbols.idents.retain(|i| {
        let end = (i.start as usize).saturating_add(usize::from(i.len));
        i.class != Class::NoEdge
            && i.enclosing != NO_ENCLOSING
            && src
                .get(i.start as usize..end)
                .is_some_and(|b| names.lookup(b).is_some())
    });
    symbols.idents.shrink_to_fit();
    Some(Rc::new(symbols))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use review_testkit::{
        Ent, Repeat, RepoBuilder, SIBLINGS_CHANGED, Scenario, TreeEnt, duplicate_names,
        duplicate_siblings, lying_siblings, ordered_root, shared_sibling_dirs, siblings_in_order,
        tree_scenario, wide_siblings, with_timeout,
    };

    use super::*;
    use crate::model::Model;
    use crate::model::facts::walk_cap;
    use crate::model::graph::{DocState, Edge, EdgeKind, Node, NodeKind, Provenance, SpanSide};
    use crate::model::symbols::{SymKind, collect};
    use crate::parse::{Limits, Verdict};
    use crate::{build_model, check_conservation, escape_text};

    const OLD: &str = "pub fn tgt() -> u8 {\n    1\n}\n";
    const NEW: &str = "pub fn tgt() -> u8 {\n    2\n}\n";
    const CALLER: &str = "pub fn user() {\n    let _ = tgt();\n}\n";

    fn names_of(list: &[&str]) -> Names {
        Names::new(list.iter().map(|s| s.as_bytes()))
    }

    fn hits(src: &str, names: &[&str]) -> u32 {
        prefilter(src.as_bytes(), &names_of(names))
    }

    // ---- the prefilter ----

    #[test]
    fn prefilter_table() {
        // A call, a definition and a mention are each a hit.
        assert_eq!(hits("fn a() { tgt(); }\n", &["tgt"]), 1);
        assert_eq!(hits("fn tgt() {}\n", &["tgt"]), 1);
        // Every token counts, and the count is the number of tokens.
        assert_eq!(hits("tgt tgt\ntgt", &["tgt"]), 3);
        assert_eq!(hits("a b a", &["a", "b"]), 3);
        // At the first and the last byte of the file, with no delimiter.
        assert_eq!(hits("tgt", &["tgt"]), 1);
        // A name inside a longer identifier is not a hit.
        for src in ["mytgt()", "tgt_x()", "tgt2()", "_tgt()", "Tgt()", "tgtx"] {
            assert_eq!(hits(src, &["tgt"]), 0, "{src}");
        }
        // A raw identifier: the name is what follows `r#`.
        assert_eq!(hits("fn r#match() {}\n", &["match"]), 1);
        // A comment, a string and an f-string are hits too: they cost time only.
        assert_eq!(hits("// tgt\n", &["tgt"]), 1);
        assert_eq!(hits("S = \"tgt\"\n", &["tgt"]), 1);
        assert_eq!(hits("x = f\"{tgt}\"\n", &["tgt"]), 1);
        assert_eq!(hits("__all__ = ['tgt']\n", &["tgt"]), 1);
        // A non-ASCII name is searched as bytes, and is exact: not inside an
        // ASCII identifier, but next to a character that is no identifier.
        assert_eq!(hits("fn caf\u{e9}() {}\n", &["caf\u{e9}"]), 1);
        assert_eq!(hits("\u{540d}\u{524d}()", &["\u{540d}\u{524d}"]), 1);
        assert_eq!(hits("caf\u{2192}x \u{2192}caf\u{e9}", &["caf\u{e9}"]), 1);
        assert_eq!(hits("fn cafe() {}\n", &["caf\u{e9}"]), 0);
        assert_eq!(hits("fn xcaf\u{e9}() {}\n", &["caf\u{e9}"]), 0);
        // NFC against NFD is a miss both ways.
        let (nfc, nfd) = ("caf\u{e9}", "cafe\u{301}");
        assert_eq!(hits(&format!("fn {nfd}() {{}}\n"), &[nfc]), 0);
        assert_eq!(hits(&format!("fn {nfc}() {{}}\n"), &[nfd]), 0);
        assert_eq!(hits(&format!("fn {nfc}() {{}}\n"), &[nfc]), 1);
        // ASCII and non-ASCII names together.
        assert_eq!(hits("a caf\u{e9} a", &["a", "caf\u{e9}"]), 3);
        // An empty N and an empty file have no hit.
        assert_eq!(hits("fn tgt() {}\n", &[]), 0);
        assert_eq!(hits("", &["tgt"]), 0);
        // The longest name, 256 bytes, and a run one byte longer.
        let long = "n".repeat(256);
        assert_eq!(hits(&format!("{long}()"), &[&long]), 1);
        assert_eq!(hits(&format!("{long}n()"), &[&long]), 0);
        // Bytes that are not UTF-8 never panic.
        assert_eq!(
            prefilter(b"\xff\xfe tgt \xc3", &names_of(&["tgt", "caf\u{e9}"])),
            1
        );
    }

    /// The work of the non-ASCII search has a bound that does not depend on the
    /// bytes: a file that is a long run of one character and names that share
    /// its prefix finishes at once and still answers `1` or more.
    #[test]
    fn a_hostile_run_of_non_ascii_bytes_is_bounded_and_never_a_miss() {
        let unit = "\u{e9}";
        let names: Vec<String> = (1..=120).map(|k| unit.repeat(k) + "x").collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let n = names_of(&refs);
        let src = unit.repeat(500_000);
        let got = with_timeout(Duration::from_secs(60), "hostile prefilter", move || {
            prefilter(src.as_bytes(), &n)
        });
        // No name occurs, but the bound ran out: a hit is the safe answer.
        assert!(got >= 1);
    }

    /// A small deterministic generator: no clock and no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).unwrap_or(0)
        }
    }

    const RUST_FRAGMENTS: [&str; 16] = [
        "fn {n}() {}\n",
        "fn user() { {n}(); }\n",
        "fn user() { let _ = {n}; }\n",
        "struct {n};\n",
        "fn user(x: {n}) {}\n",
        "// {n}\n",
        "const S: &str = \"{n}\";\n",
        "fn user() { m::{n}(); }\n",
        "fn user() { x.{n}(); }\n",
        "use m::{n};\n",
        "macro_rules! {n} { () => {} }\n",
        "fn user() { {n}!(); }\n",
        "fn user() { println!(\"{{n}}\"); }\n",
        "impl {n} { fn m(&self) {} }\n",
        "fn user<'a>(x: &'a {n}) -> Vec<{n}> { Vec::new() }\n",
        "fn user() { let {n} = 1; let _ = {n}; }\n",
    ];

    const PYTHON_FRAGMENTS: [&str; 14] = [
        "def {n}():\n    pass\n",
        "def user():\n    {n}()\n",
        "def user():\n    return x.{n}\n",
        "class {n}:\n    pass\n",
        "from m import {n}\n",
        "# {n}\n",
        "S = \"{n}\"\n",
        "@{n}\ndef user():\n    pass\n",
        "def user():\n    return f\"{{n}}\"\n",
        "def user({n}=1):\n    return {n}\n",
        "class C({n}):\n    def m(self):\n        {n}.x = 1\n",
        "__all__ = ['{n}']\n",
        "def user():\n    {n} = 1\n    return {n}\n",
        "import {n}\n",
    ];

    /// Every identifier the walk records in a generated file is a hit of the
    /// prefilter run with that name alone, so a file the prefilter drops has no
    /// occurrence of any name (R79).
    #[test]
    fn prefilter_never_loses_a_walk_hit() {
        let pool = [
            "tgt",
            "a",
            "_x",
            "Tgt9",
            "caf\u{e9}",
            "\u{540d}\u{524d}",
            "r#match",
            "\u{f1}and\u{fa}",
            "user",
            "m",
        ];
        let mut rng = Xorshift(0x9e37_79b9_7f4a_7c15);
        let (mut checked_files, mut checked_names) = (0usize, 0usize);
        for round in 0..400 {
            let lang = if round % 2 == 0 {
                Language::Rust
            } else {
                Language::Python
            };
            let table: &[&str] = match lang {
                Language::Rust => &RUST_FRAGMENTS,
                Language::Python => &PYTHON_FRAGMENTS,
            };
            let mut src = String::new();
            for _ in 0..1 + rng.below(6) {
                let name = pool[rng.below(pool.len())];
                // A raw identifier is Rust only.
                let name = if lang == Language::Python && name == "r#match" {
                    "match_"
                } else {
                    name
                };
                src.push_str(&table[rng.below(table.len())].replace("{n}", name));
            }
            let mut parsers = Parsers::new();
            let (verdict, _, got) =
                parsers.parse_with(lang, src.as_bytes(), Limits::DEFAULT, |t| {
                    collect(lang, t, src.as_bytes(), walk_cap(src.len()), usize::MAX)
                });
            if verdict != Verdict::Clean {
                continue;
            }
            let Some((symbols, _)) = got.flatten() else {
                continue;
            };
            checked_files += 1;
            let mut seen: Vec<&[u8]> = Vec::new();
            for i in &symbols.idents {
                let end = i.start as usize + usize::from(i.len);
                seen.push(&src.as_bytes()[i.start as usize..end]);
            }
            for d in &symbols.defs {
                seen.push(&src.as_bytes()[d.name.start as usize..d.name.end as usize]);
            }
            seen.sort_unstable();
            seen.dedup();
            for name in seen {
                checked_names += 1;
                let n = Names::new([name]);
                assert!(
                    prefilter(src.as_bytes(), &n) >= 1,
                    "{lang:?}: the walk found {:?} in\n{src}",
                    String::from_utf8_lossy(name)
                );
            }
        }
        assert!(checked_files > 250, "{checked_files} clean files");
        assert!(checked_names > 1_000, "{checked_names} names");
    }

    // ---- fixtures ----

    /// `src/lib.rs` changes from `OLD` to `NEW`; the other files are the same in
    /// both commits.
    fn repo_of(unchanged: &[(&str, &str)]) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", OLD.as_bytes());
        for (path, text) in unchanged {
            repo.write(path, text.as_bytes());
        }
        let base = repo.commit("base");
        repo.write("src/lib.rs", NEW.as_bytes());
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    fn reset() {
        LISTINGS.with(|c| c.set(0));
        BLOB_READS.with(|c| c.set(0));
        PARSES.with(|c| c.set(0));
        PREFILTERS.with(|c| c.set(0));
    }

    fn counts() -> (usize, usize, usize, usize) {
        (
            LISTINGS.with(|c| c.get()),
            BLOB_READS.with(|c| c.get()),
            PARSES.with(|c| c.get()),
            PREFILTERS.with(|c| c.get()),
        )
    }

    fn build(s: &Scenario, opts: &Options) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, opts)
            .unwrap_or_else(|e| panic!("build_model: {e}"))
    }

    /// The model passes `check`: the independent checks and the recompute.
    fn checked(s: &Scenario, opts: &Options) -> Model {
        let m = build(s, opts);
        check_conservation(s.repo.path(), &m, opts)
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
        m
    }

    /// Builds the model, reads the counters of that build, and then checks it
    /// (`check` builds a second time, which counts again).
    fn counted(s: &Scenario, opts: &Options) -> (Model, (usize, usize, usize, usize)) {
        reset();
        let m = build(s, opts);
        let seen = counts();
        check_conservation(s.repo.path(), &m, opts)
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
        (m, seen)
    }

    fn affected(m: &Model) -> Vec<&Node> {
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::AffectedSymbol)
            .collect()
    }

    fn uses(m: &Model) -> Vec<&Edge> {
        m.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Uses)
            .collect()
    }

    fn incomplete(m: &Model, code: &str) -> bool {
        m.graph.incomplete.iter().any(|c| c == code)
    }

    /// The paths of the affected nodes, sorted.
    fn affected_paths(m: &Model) -> Vec<&str> {
        let mut v: Vec<&str> = affected(m).iter().map(|n| n.path.as_str()).collect();
        v.sort_unstable();
        v
    }

    // ---- the engine ----

    #[test]
    fn an_unchanged_file_that_uses_a_changed_name_gets_an_affected_node_and_a_uses_edge() {
        // `notes.txt` and `main.go` hold the name and are never read: the
        // language is by path.
        let s = repo_of(&[
            ("src/caller.rs", CALLER),
            ("src/notes.txt", "tgt\n"),
            ("src/main.go", "func tgt() {}\n"),
        ]);
        let (m, seen) = counted(&s, &Options::default());
        let nodes = affected(&m);
        assert_eq!(nodes.len(), 1, "{nodes:?}");
        let n = nodes[0];
        assert_eq!(n.path, "src/caller.rs");
        assert_eq!(n.path_bytes_hex, "7372632f63616c6c65722e7273");
        assert_eq!(n.state, DocState::Unchanged);
        let sym = n.symbol.as_ref().expect("fields");
        assert_eq!(sym.name, "user");
        assert_eq!(sym.symbol_kind, SymKind::Function);
        assert_eq!(sym.side, SpanSide::New);
        assert_eq!((sym.start, sym.len), (0, 3));
        let edges = uses(&m);
        assert_eq!(edges.len(), 1);
        let e = edges[0];
        assert_eq!(e.from, n.id);
        assert_eq!(e.provenance, Provenance::Approximate);
        let target = m
            .nodes
            .iter()
            .find(|x| x.id == e.to)
            .and_then(|x| x.symbol.as_ref())
            .expect("the target is a changed symbol");
        assert_eq!(target.name, "tgt");
        // The changed file is not an unchanged candidate: one blob was read.
        let (listings, reads, parses, _) = seen;
        assert_eq!((reads, parses), (1, 1));
        assert!(listings >= 1);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn an_unchanged_file_has_no_evidence_span_and_a_larger_total() {
        let many = "pub fn user() {\n    tgt();\n    tgt();\n    tgt();\n}\n";
        let s = repo_of(&[("src/caller.rs", many)]);
        let m = checked(&s, &Options::default());
        let edges = uses(&m);
        assert_eq!(edges.len(), 1);
        assert!(edges[0].evidence.is_empty());
        assert_eq!(edges[0].evidence_total, 3);
        // 40 sites: the total stays exact and there is still no span.
        let body: String = (0..40).map(|_| "    tgt();\n").collect();
        let s = repo_of(&[("src/caller.rs", &format!("pub fn user() {{\n{body}}}\n"))]);
        let m = checked(&s, &Options::default());
        assert_eq!(uses(&m)[0].evidence_total, 40);
        assert!(uses(&m)[0].evidence.is_empty());
    }

    #[test]
    fn a_file_over_max_blob_bytes_is_never_read() {
        let big = format!("// {}\n{CALLER}", "x".repeat(400));
        let s = repo_of(&[("src/big.rs", &big), ("src/caller.rs", CALLER)]);
        let opts = Options {
            max_blob_bytes: 300,
            ..Options::default()
        };
        let (m, (_, reads, parses, _)) = counted(&s, &opts);
        // Only the small caller was read: the header of `big.rs` said no.
        assert_eq!((reads, parses), (1, 1));
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert!(incomplete(&m, "uses_bytes"));
        // With a roomy cap both are read.
        let (m, seen) = counted(&s, &Options::default());
        assert_eq!(seen.1, 2);
        assert_eq!(affected_paths(&m), ["src/big.rs", "src/caller.rs"]);
        assert!(!incomplete(&m, "uses_bytes"));
    }

    #[test]
    fn a_symlink_and_a_submodule_named_x_rs_are_skipped() {
        let s = tree_scenario(
            &[
                (b"src/lib.rs", TreeEnt::File(OLD.as_bytes())),
                (b"src/caller.rs", TreeEnt::File(CALLER.as_bytes())),
                (b"src/x.rs", TreeEnt::Symlink("caller.rs")),
                (b"src/y.rs", TreeEnt::Gitlink),
                (b"src/z.py", TreeEnt::Symlink("tgt")),
            ],
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let (m, (_, reads, parses, _)) = counted(&s, &Options::default());
        assert_eq!((reads, parses), (1, 1), "only caller.rs is a regular blob");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_file_without_a_name_is_read_but_never_parsed() {
        let s = repo_of(&[
            ("src/quiet.rs", "pub fn quiet() {}\n"),
            ("src/quieter.py", "def quieter():\n    pass\n"),
            ("src/caller.rs", CALLER),
        ]);
        let (m, (_, reads, parses, prefilters)) = counted(&s, &Options::default());
        assert_eq!(reads, 3);
        assert_eq!(prefilters, 3);
        assert_eq!(parses, 1, "the two files with no hit are not parsed");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn an_empty_n_lists_and_reads_nothing() {
        // A comment edit changes no symbol: N is empty.
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", b"pub fn user() {\n    tgt();\n}\n// one\n");
        repo.write("src/caller.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("src/lib.rs", b"pub fn user() {\n    tgt();\n}\n// two\n");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let (m, seen) = counted(&s, &Options::default());
        assert!(m.nodes.is_empty());
        assert_eq!(seen, (0, 0, 0, 0));
    }

    #[test]
    fn a_second_definition_in_an_unchanged_file_makes_the_edge_inferred() {
        // `other.rs` defines `tgt` too, so the name is not unique (R78).
        let s = repo_of(&[
            ("src/caller.rs", CALLER),
            ("src/other.rs", "pub fn tgt() -> u8 {\n    9\n}\n"),
        ]);
        let m = checked(&s, &Options::default());
        let e = uses(&m);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].provenance, Provenance::Inferred);
        // The definition is no use: `other.rs` has no edge and no node.
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        // Without it the edge is approximate.
        let m = checked(&repo_of(&[("src/caller.rs", CALLER)]), &Options::default());
        assert_eq!(uses(&m)[0].provenance, Provenance::Approximate);
    }

    #[test]
    fn a_name_defined_in_30_unchanged_files_is_inferred() {
        let defs: Vec<(String, String)> = (0..30)
            .map(|i| (format!("src/d{i:02}.rs"), "pub fn tgt() {}\n".to_owned()))
            .collect();
        let mut files: Vec<(&str, &str)> =
            defs.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        files.push(("src/caller.rs", CALLER));
        let m = checked(&repo_of(&files), &Options::default());
        let e = uses(&m);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].provenance, Provenance::Inferred);
    }

    #[test]
    fn a_blob_at_three_paths_is_read_once_and_makes_a_node_for_each_path() {
        let s = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
        ]);
        let (m, (_, reads, parses, prefilters)) = counted(&s, &Options::default());
        assert_eq!((reads, parses, prefilters), (1, 1, 1));
        assert_eq!(affected_paths(&m), ["src/a.rs", "src/b.rs", "src/c.rs"]);
        assert_eq!(uses(&m).len(), 3);
        let ids: std::collections::BTreeSet<&str> =
            affected(&m).iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids.len(), 3, "the path is in the id");
    }

    #[test]
    fn the_same_blob_at_5000_paths_is_parsed_once() {
        let s = wide_siblings(5_000, OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        let opts = Options {
            max_graph_read_files: 6_000,
            ..Options::default()
        };
        let (reads, parses, prefilters, kept, flagged) =
            with_timeout(Duration::from_secs(120), "5,000 paths", move || {
                reset();
                let m = build(&s, &opts);
                let (_, reads, parses, prefilters) = counts();
                (
                    reads,
                    parses,
                    prefilters,
                    affected(&m).len(),
                    incomplete(&m, "uses_edges_per_node"),
                )
            });
        assert_eq!((reads, parses, prefilters), (1, 1, 1));
        // 5,000 callers of one target: 64 edges can enter a node.
        assert_eq!(kept, 64);
        assert!(flagged);
    }

    #[test]
    fn a_directory_of_100000_hits_stops_at_the_caps() {
        // 100,000 entries of one blob that hits: the directory is cut at
        // 65,536 entries, the files at 1,024.
        let s = wide_siblings(100_000, OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        // Measured: a few seconds in a debug build; the limit is 5 times that.
        let (m, counts) = with_timeout(Duration::from_secs(300), "100,000 hits", move || {
            reset();
            let m = build(&s, &Options::default());
            (m, counts())
        });
        assert!(incomplete(&m, "dir_entries"));
        assert!(incomplete(&m, "uses_files"));
        let (_, reads, parses, _) = counts;
        assert_eq!((reads, parses), (1, 1), "one blob: read and parsed once");
        // The first 1,024 paths in order: f000000 to f001023.
        let kept = affected_paths(&m);
        assert!(kept.len() <= 64 && !kept.is_empty());
        assert!(kept.iter().all(|p| *p < "src/f001024.rs"), "{kept:?}");
    }

    #[test]
    fn the_same_directory_is_listed_once_for_many_changed_files() {
        let mut repo = RepoBuilder::new();
        for i in 0..1_000 {
            repo.write(
                format!("src/c{i:04}.rs"),
                format!("pub fn t{i}() -> u8 {{\n    1\n}}\n").as_bytes(),
            );
        }
        repo.write("src/caller.rs", b"pub fn user() {\n    t7();\n}\n");
        let base = repo.commit("base");
        for i in 0..1_000 {
            repo.write(
                format!("src/c{i:04}.rs"),
                format!("pub fn t{i}() -> u8 {{\n    2\n}}\n").as_bytes(),
            );
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let (m, (listings, reads, _, _)) = counted(&s, &Options::default());
        // The root, to find `src`, and `src` itself, once for 1,000 files.
        assert_eq!(listings, 2);
        assert_eq!(reads, 1, "the 1,000 changed files are not candidates");
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn output_is_identical_across_two_runs_and_two_orders_of_tree_entries() {
        let files: [(&str, &[u8]); 5] = [
            ("caller.rs", CALLER.as_bytes()),
            ("also.py", b"def user():\n    tgt()\n"),
            ("other.rs", b"pub fn tgt() {}\n"),
            ("quiet.rs", b"pub fn quiet() {}\n"),
            ("a_user.rs", b"pub fn a_user() { tgt(); }\n"),
        ];
        let json = |as_given: bool| {
            let s = siblings_in_order(&files, OLD.as_bytes(), NEW.as_bytes(), as_given);
            let m = checked(&s, &Options::default());
            serde_json::to_string(&(&m.nodes, &m.edges, &m.graph)).expect("serializes")
        };
        let (sorted, again, unsorted) = (json(false), json(false), json(true));
        assert_eq!(sorted, again, "two runs");
        assert_eq!(sorted, unsorted, "two orders of the entries of one tree");
        assert!(sorted.contains("affected_symbol"));
    }

    /// 500 directories of 498 files each (249,000 entries) name one tree object.
    /// The tree is listed once, its candidates are the first paths, and the
    /// directories after the kept ones cost one comparison each.
    #[test]
    fn a_tree_that_500_directories_name_is_listed_once() {
        let s = shared_sibling_dirs(500, 498, OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        // Measured: a few seconds in a debug build; the limit is 5 times that.
        let (m, seen) = with_timeout(Duration::from_secs(300), "249,000 entries", move || {
            counted(&s, &Options::default())
        });
        let (listings, reads, parses, _) = seen;
        // The root, and the one tree of the 500 directories (twice over: the
        // first directory needs its candidates, the others reuse the scan).
        assert_eq!(listings, 2);
        assert_eq!((reads, parses), (1, 1), "one blob at 249,000 paths");
        assert!(incomplete(&m, "uses_files"));
        // The first 1,024 paths: all of d000 and d001, and 28 of d002.
        let kept = affected_paths(&m);
        assert!(
            !kept.is_empty() && kept.iter().all(|p| *p < "d002/f00028.rs"),
            "{kept:?}"
        );
        assert!(!incomplete(&m, "dir_entries"));
    }

    #[test]
    fn a_one_mebibyte_identifier_is_dropped_and_a_one_mebibyte_definition_is_harmless() {
        let ident = "a".repeat(1_048_576);
        // A file that is one identifier holds no name of N: read, dropped.
        let s = repo_of(&[("src/ident.rs", &ident), ("src/caller.rs", CALLER)]);
        let (m, (_, reads, parses, _)) = counted(&s, &Options::default());
        assert_eq!((reads, parses), (2, 1));
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        // A function whose name is that identifier, and a use of `tgt` in it: the
        // file hits and parses, its definition has no name to keep, so no node.
        let name = "b".repeat(1_048_000);
        let big = format!("pub fn {name}() {{ tgt(); }}\n");
        let s = repo_of(&[("src/big.rs", &big), ("src/caller.rs", CALLER)]);
        let m = with_timeout(Duration::from_secs(120), "1 MiB name", move || {
            checked(&s, &Options::default())
        });
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    /// With fewer reads than candidates the first paths decide, and an unsorted
    /// tree must give the same first paths as a sorted one (I5).
    #[test]
    fn an_unsorted_tree_keeps_the_same_first_paths_under_a_low_cap() {
        // In this order in the tree: after the kept three, `f` ends the merge of
        // a directory early, and `a` comes after it.
        let all: Vec<(String, String)> = ['b', 'c', 'd', 'f', 'a', 'e']
            .iter()
            .map(|&c| (format!("{c}.rs"), caller(c)))
            .collect();
        let files: Vec<(&str, &[u8])> = all
            .iter()
            .map(|(n, t)| (n.as_str(), t.as_bytes()))
            .collect();
        let opts = Options {
            max_graph_read_files: 2,
            ..Options::default()
        };
        let run = |as_given: bool| {
            let s = siblings_in_order(&files, OLD.as_bytes(), NEW.as_bytes(), as_given);
            let m = checked(&s, &opts);
            let paths: Vec<String> = affected_paths(&m).iter().map(|p| (*p).to_owned()).collect();
            (
                paths,
                serde_json::to_string(&(&m.nodes, &m.edges, &m.graph)).expect("json"),
            )
        };
        let (sorted, unsorted) = (run(false), run(true));
        assert_eq!(sorted.0, ["src/a.rs", "src/b.rs"]);
        assert_eq!(sorted, unsorted);
    }

    #[test]
    fn non_utf8_and_control_character_paths_are_escaped_in_the_affected_node() {
        let names: [&[u8]; 3] = [
            b"src/caf\xe9\xff.rs",
            b"src/c\x1b[31m\n\x07.rs",
            "src/bidi\u{202e}x.rs".as_bytes(),
        ];
        let base: Vec<(&[u8], TreeEnt)> =
            std::iter::once((&b"src/lib.rs"[..], TreeEnt::File(OLD.as_bytes())))
                .chain(names.iter().map(|n| (*n, TreeEnt::File(CALLER.as_bytes()))))
                .collect();
        let s = tree_scenario(
            &base,
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = checked(&s, &Options::default());
        let nodes = affected(&m);
        assert_eq!(nodes.len(), 3);
        for raw in names {
            let n = nodes
                .iter()
                .find(|n| n.path_bytes_hex == super::super::graph::hex(raw))
                .unwrap_or_else(|| panic!("no node for {raw:?}"));
            assert_eq!(n.path, escape_text(raw));
            assert!(
                n.path.chars().all(|c| !c.is_control() && c != '\u{202e}'),
                "{:?}",
                n.path
            );
        }
        let json = serde_json::to_string(&m).expect("serializes");
        assert!(!json.contains('\u{1b}') && !json.contains('\u{202e}'));
    }

    /// A path of a changed file is at most `MAX_PATH_BYTES` (R38), and a node holds
    /// a path, so the verifier can bound the hex of a node's path before it decodes
    /// it (R80). An unchanged file with a longer path is not a candidate.
    #[test]
    fn an_unchanged_path_over_the_changed_path_limit_is_not_scanned() {
        use crate::changes::MAX_PATH_BYTES;
        // `src/` and the name make the whole path.
        let name = |total: usize| {
            let mut n = vec![b'x'; total - "src/".len() - ".rs".len()];
            n.extend_from_slice(b".rs");
            [b"src/".as_slice(), &n].concat()
        };
        let (at_limit, over) = (name(MAX_PATH_BYTES), name(MAX_PATH_BYTES + 1));
        assert_eq!((at_limit.len(), over.len()), (4096, 4097));
        let base: Vec<(&[u8], TreeEnt)> = vec![
            (&b"src/lib.rs"[..], TreeEnt::File(OLD.as_bytes())),
            (&b"src/caller.rs"[..], TreeEnt::File(CALLER.as_bytes())),
            (&at_limit[..], TreeEnt::File(CALLER.as_bytes())),
            (&over[..], TreeEnt::File(CALLER.as_bytes())),
        ];
        let s = tree_scenario(
            &base,
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = checked(&s, &Options::default());
        let hexes: Vec<&str> = affected(&m)
            .iter()
            .map(|n| n.path_bytes_hex.as_str())
            .collect();
        let hex = super::super::graph::hex;
        assert_eq!(hexes.len(), 2, "{} affected nodes", hexes.len());
        assert!(hexes.contains(&hex(b"src/caller.rs").as_str()));
        assert!(hexes.contains(&hex(&at_limit).as_str()));
        assert!(!hexes.contains(&hex(&over).as_str()));
    }

    /// A path as long as `total` bytes: `src/`, a run of `x` and `.rs`.
    fn path_of_len(total: usize) -> Vec<u8> {
        let mut n = vec![b'x'; total - "src/".len() - ".rs".len()];
        n.extend_from_slice(b".rs");
        [b"src/".as_slice(), &n].concat()
    }

    /// The scan skips a candidate over the path limit. That is a cut, so it must
    /// be said: an empty list of edges is "none exist" only when `incomplete` is
    /// empty (R73).
    #[test]
    fn a_candidate_over_the_path_limit_is_not_scanned_and_says_uses_paths() {
        let over = path_of_len(crate::changes::MAX_PATH_BYTES + 1);
        assert_eq!(over.len(), 4097);
        let base: Vec<(&[u8], TreeEnt)> = vec![
            (&b"src/lib.rs"[..], TreeEnt::File(OLD.as_bytes())),
            (&over[..], TreeEnt::File(CALLER.as_bytes())),
        ];
        let s = tree_scenario(
            &base,
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = checked(&s, &Options::default());
        assert!(affected(&m).is_empty(), "the long path was scanned");
        assert!(incomplete(&m, "uses_paths"), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_candidate_at_the_path_limit_is_scanned_and_says_nothing() {
        let at_limit = path_of_len(crate::changes::MAX_PATH_BYTES);
        assert_eq!(at_limit.len(), 4096);
        let base: Vec<(&[u8], TreeEnt)> = vec![
            (&b"src/lib.rs"[..], TreeEnt::File(OLD.as_bytes())),
            (&at_limit[..], TreeEnt::File(CALLER.as_bytes())),
        ];
        let s = tree_scenario(
            &base,
            &[(b"src/lib.rs", Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = checked(&s, &Options::default());
        assert_eq!(affected(&m).len(), 1, "the 4,096-byte path was not scanned");
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_lying_or_corrupt_entry_degrades_with_bad_object_and_never_blocks() {
        let s = lying_siblings(OLD.as_bytes(), NEW.as_bytes(), CALLER.as_bytes());
        let m = checked(&s, &Options::default());
        assert!(incomplete(&m, "bad_object"), "{:?}", m.graph.incomplete);
        // The good caller still has its edge.
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
        assert_eq!(uses(&m).len(), 1);
    }

    /// A name that repeats in a directory is a malformed tree. The scan keeps one
    /// of them, the same one whatever the order of the entries, and says
    /// `bad_object` (R34).
    #[test]
    fn a_file_name_that_repeats_in_a_directory_says_bad_object_and_keeps_one() {
        let copies: [&[u8]; 3] = [
            CALLER.as_bytes(),
            b"pub fn user_b() {\n    tgt();\n}\n",
            b"pub fn user_c() {\n    tgt();\n}\n",
        ];
        let run = |order: [usize; 3]| {
            let pick: Vec<&[u8]> = order.iter().map(|&i| copies[i]).collect();
            let s = duplicate_siblings(&pick, OLD.as_bytes(), NEW.as_bytes());
            let m = checked(&s, &Options::default());
            assert!(incomplete(&m, "bad_object"), "{:?}", m.graph.incomplete);
            assert_eq!(affected_paths(&m), ["src/m.rs"], "one of the three");
            serde_json::to_string(&(&m.nodes, &m.edges, &m.graph)).expect("serializes")
        };
        assert_eq!(run([0, 1, 2]), run([2, 0, 1]), "two orders of the entries");
    }

    /// A directory name that repeats: one tree is followed, and the scan says so.
    #[test]
    fn a_directory_name_that_repeats_says_bad_object() {
        let s = duplicate_names(Repeat::Dir);
        let r = scan(&s, &["src/code.rs"], &["tgt"], &Options::default(), FRESH);
        assert_eq!(r.out.incomplete, ["bad_object"]);
    }

    /// Two directories of one name, with different ids: the scan follows the one
    /// with the smaller object id, whichever comes first in the tree. `with` has
    /// a caller and `without` has none, and the id of `without` is the smaller
    /// (an id is a hash of bytes that the test fixes, so it is the same on every
    /// run).
    #[test]
    fn a_directory_name_that_repeats_keeps_the_smaller_id_in_either_order() {
        let (caller, edited) = (("caller.rs", Ent::File(CALLER.as_bytes())), Ent::Edited);
        let with: &[(&str, Ent)] = &[caller, ("lib.rs", edited)];
        let without: &[(&str, Ent)] = &[("other.rs", Ent::File(b"// nothing\n"))];
        let run = |order: [&[(&str, Ent)]; 2]| {
            let root = [("src", Ent::Dir(order[0])), ("src", Ent::Dir(order[1]))];
            let s = ordered_root(&root, OLD.as_bytes(), NEW.as_bytes());
            let m = checked(&s, &Options::default());
            assert!(incomplete(&m, "bad_object"), "{:?}", m.graph.incomplete);
            (affected_paths(&m).join(","), format!("{:?}", m.edges))
        };
        let (first, other) = (run([with, without]), run([without, with]));
        assert_eq!(first, other, "the entry order decided");
        assert_eq!(first.0, "", "the larger id was kept");
    }

    // ---- a name used by entries of more than one kind (review G1) ----

    const CALLER_B: &str = "pub fn user_b() {\n    let _ = tgt();\n}\n";

    /// What the scan found in a root tree written as given and in the reverse
    /// order: the paths of the files it kept and its `graph.incomplete` codes.
    /// `changed` is the path of `lib.rs`. The scan is called on its own, so the
    /// `governs` pass, which reads the same names, cannot give its codes. The two
    /// orders must give the same answer.
    fn across_orders(root: &[(&str, Ent)], changed: &str) -> (Vec<String>, Vec<&'static str>) {
        let run = |root: &[(&str, Ent)]| {
            let s = ordered_root(root, OLD.as_bytes(), NEW.as_bytes());
            let r = scan(&s, &[changed], &["tgt"], &Options::default(), FRESH);
            (paths_of(&r), r.out.incomplete)
        };
        let mut reversed = root.to_vec();
        reversed.reverse();
        let found = run(root);
        assert_eq!(found, run(&reversed), "the order of the entries decided");
        found
    }

    /// A blob and an entry of another kind with one name: the blob is kept (a
    /// file is what the scan reads), and the scan says `bad_object`.
    fn caller_and(other: Ent) {
        let (paths, incomplete) = across_orders(
            &[
                ("c.rs", Ent::File(CALLER.as_bytes())),
                ("c.rs", other),
                ("lib.rs", Ent::Edited),
            ],
            "lib.rs",
        );
        assert_eq!(incomplete, ["bad_object"]);
        assert_eq!(paths, ["c.rs"], "the blob was not kept");
    }

    #[test]
    fn a_file_name_used_by_a_blob_and_a_tree_says_bad_object_and_keeps_the_blob() {
        caller_and(Ent::Dir(&[("z.rs", Ent::File(CALLER_B.as_bytes()))]));
    }

    #[test]
    fn a_file_name_used_by_a_blob_and_a_symlink_says_bad_object_and_keeps_the_blob() {
        caller_and(Ent::Symlink("elsewhere.rs"));
    }

    #[test]
    fn a_file_name_used_by_a_blob_and_a_submodule_says_bad_object_and_keeps_the_blob() {
        caller_and(Ent::Submodule);
    }

    #[test]
    fn a_directory_name_used_by_a_tree_and_a_submodule_says_bad_object_and_follows_the_tree() {
        let src: &[(&str, Ent)] = &[
            ("caller.rs", Ent::File(CALLER.as_bytes())),
            ("lib.rs", Ent::Edited),
        ];
        let root = [("src", Ent::Dir(src)), ("src", Ent::Submodule)];
        let (paths, incomplete) = across_orders(&root, "src/lib.rs");
        assert_eq!(incomplete, ["bad_object"]);
        assert_eq!(paths, ["src/caller.rs"]);
    }

    /// The blob comes before the tree, so a directory that a blob shares its name
    /// with is not followed.
    #[test]
    fn a_directory_name_used_by_a_blob_too_is_not_followed() {
        let src: &[(&str, Ent)] = &[
            ("caller.rs", Ent::File(CALLER.as_bytes())),
            ("lib.rs", Ent::Edited),
        ];
        let root = [("src", Ent::Dir(src)), ("src", Ent::File(b"x\n"))];
        let (paths, incomplete) = across_orders(&root, "src/lib.rs");
        assert_eq!(incomplete, ["bad_object"]);
        assert!(paths.is_empty(), "{paths:?}");
    }

    /// Any name counts, also one the scan keeps nothing of.
    #[test]
    fn a_name_nobody_wants_that_repeats_across_kinds_says_bad_object() {
        let inner: &[(&str, Ent)] = &[("a.txt", Ent::File(b"a\n"))];
        for other in [
            Ent::Dir(inner),
            Ent::Symlink("t"),
            Ent::Submodule,
            Ent::File(b"two\n"),
        ] {
            let root = [
                ("notes.txt", Ent::File(b"one\n")),
                ("notes.txt", other),
                ("lib.rs", Ent::Edited),
            ];
            let (_, incomplete) = across_orders(&root, "lib.rs");
            assert_eq!(incomplete, ["bad_object"], "{other:?}");
        }
    }

    /// Names compare by exact bytes: a case variant is another name, so neither
    /// `C.rs` and `c.rs` nor `AGENTS.md` and `agents.md` is a repeat.
    #[test]
    fn names_that_differ_in_case_are_no_repeat() {
        // Each pair is next to each other in name order, with a caller in each.
        let root = [
            ("c.rs", Ent::File(CALLER.as_bytes())),
            ("C.rs", Ent::File(CALLER_B.as_bytes())),
            ("lib.rs", Ent::Edited),
        ];
        let (paths, incomplete) = across_orders(&root, "lib.rs");
        assert!(incomplete.is_empty(), "{incomplete:?}");
        assert_eq!(paths, ["C.rs", "c.rs"]);
        let root = [
            ("AGENTS.md", Ent::File(b"rules\n")),
            ("agents.md", Ent::File(b"rules\n")),
            ("lib.rs", Ent::Edited),
        ];
        let (_, incomplete) = across_orders(&root, "lib.rs");
        assert!(incomplete.is_empty(), "{incomplete:?}");
    }

    #[test]
    fn a_file_with_a_syntax_error_is_unparsed_and_the_rest_goes_on() {
        let s = repo_of(&[
            ("src/broken.rs", "pub fn broken( {\n    tgt();\n"),
            ("src/caller.rs", CALLER),
        ]);
        let m = checked(&s, &Options::default());
        assert!(incomplete(&m, "uses_unparsed"));
        assert_eq!(affected_paths(&m), ["src/caller.rs"]);
    }

    #[test]
    fn a_path_1000_levels_deep_has_its_siblings_scanned() {
        let dir = "d/".repeat(1_000);
        let lib = format!("{dir}lib.rs");
        let caller = format!("{dir}caller.rs");
        let s = tree_scenario(
            &[
                (lib.as_bytes(), TreeEnt::File(OLD.as_bytes())),
                (caller.as_bytes(), TreeEnt::File(CALLER.as_bytes())),
            ],
            &[(lib.as_bytes(), Some(TreeEnt::File(NEW.as_bytes())))],
        );
        let m = with_timeout(Duration::from_secs(120), "deep path", move || {
            checked(&s, &Options::default())
        });
        assert_eq!(affected_paths(&m), [caller.as_str()]);
    }

    #[test]
    fn a_changed_file_at_the_root_scans_the_root_and_its_paths_have_no_leading_slash() {
        let mut repo = RepoBuilder::new();
        repo.write("lib.rs", OLD.as_bytes());
        repo.write("caller.rs", CALLER.as_bytes());
        repo.write("sub/deep.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("lib.rs", NEW.as_bytes());
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let (m, (listings, reads, _, _)) = counted(&s, &Options::default());
        // Only the root: `sub/` holds no changed file.
        assert_eq!((listings, reads), (1, 1));
        assert_eq!(affected_paths(&m), ["caller.rs"]);
    }

    #[test]
    fn every_directory_of_a_changed_file_is_scanned_and_only_those() {
        // `a/` and `b/c/` hold changed files; `b/` and `z/` do not.
        let mut repo = RepoBuilder::new();
        repo.write("a/lib.rs", OLD.as_bytes());
        repo.write("a/caller.rs", CALLER.as_bytes());
        repo.write("b/c/lib.rs", b"pub fn other() {}\n");
        repo.write("b/c/caller.rs", CALLER.as_bytes());
        repo.write("b/near.rs", CALLER.as_bytes());
        repo.write("z/far.rs", CALLER.as_bytes());
        repo.write("top.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a/lib.rs", NEW.as_bytes());
        repo.write("b/c/lib.rs", b"pub fn other() { 1; }\n");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let m = checked(&s, &Options::default());
        assert_eq!(affected_paths(&m), ["a/caller.rs", "b/c/caller.rs"]);
    }

    // ---- the directories of paths that left (F1) ----

    /// The model's files with this status.
    fn status_count(m: &Model, status: &str) -> usize {
        m.files.iter().filter(|f| f.status == status).count()
    }

    /// The `uses` edges whose target is a removed symbol of this name.
    fn uses_of_removed(m: &Model, name: &str) -> usize {
        uses(m)
            .iter()
            .filter(|e| {
                m.nodes.iter().any(|n| {
                    n.id == e.to
                        && n.state == DocState::Removed
                        && n.symbol.as_ref().is_some_and(|s| s.name == name)
                })
            })
            .count()
    }

    /// `a.rs` defines `tgt` and `c.rs` calls it. At the head `a.rs` is deleted,
    /// or with `keep` it stays and no longer defines `tgt`.
    fn removed_tgt(keep: bool) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write("c.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        if keep {
            repo.write("a.rs", b"pub fn other() -> u8 {\n    1\n}\n");
        } else {
            repo.remove("a.rs");
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    /// A caller that the change did not update points at the removed symbol (R78),
    /// whether the symbol left by an edit or with its file.
    #[test]
    fn a_caller_of_a_symbol_removed_with_its_file_is_found() {
        let kept = checked(&removed_tgt(true), &Options::default());
        assert_eq!(affected_paths(&kept), ["c.rs"], "the control");
        assert_eq!(uses_of_removed(&kept, "tgt"), 1, "the control");
        let s = removed_tgt(false);
        let m = checked(&s, &Options::default());
        assert_eq!(status_count(&m, "deleted"), 1);
        assert_eq!(affected_paths(&m), ["c.rs"]);
        assert_eq!(uses_of_removed(&m, "tgt"), 1);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
        // The two models draw the same edge.
        let edge = |m: &Model| {
            let e = uses(m)[0];
            (e.provenance, e.evidence_total)
        };
        assert_eq!(edge(&m), edge(&kept));
    }

    const WIDE_OLD: &str = "pub fn tgt() -> u8 {\n    1\n}\n\npub fn keep_a() -> u8 {\n    10\n}\n\npub fn keep_b() -> u8 {\n    20\n}\n";
    const WIDE_NEW: &str = "pub fn tgt() -> u8 {\n    2\n}\n\npub fn keep_a() -> u8 {\n    10\n}\n\npub fn keep_b() -> u8 {\n    20\n}\n";

    /// `old/a.rs` moves to `new/a.rs` with an edit to `tgt`. `old/c.rs` calls it
    /// and stays. With `same_dir` the file moves to `old/b.rs` instead.
    fn renamed_tgt(same_dir: bool) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("old/a.rs", WIDE_OLD.as_bytes());
        repo.write("old/c.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.remove("old/a.rs");
        repo.write(
            if same_dir { "old/b.rs" } else { "new/a.rs" },
            WIDE_NEW.as_bytes(),
        );
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    #[test]
    fn a_caller_in_the_old_directory_of_a_renamed_file_is_found() {
        let s = renamed_tgt(false);
        let m = checked(&s, &Options::default());
        assert_eq!(status_count(&m, "renamed"), 1, "{:?}", m.files);
        assert_eq!(affected_paths(&m), ["old/c.rs"]);
        assert_eq!(uses(&m).len(), 1);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    /// The old and the new directory are one: it is listed once, and the caller
    /// is read once.
    #[test]
    fn a_rename_inside_one_directory_lists_it_once() {
        let s = renamed_tgt(true);
        let (m, (listings, reads, _, _)) = counted(&s, &Options::default());
        assert_eq!(status_count(&m, "renamed"), 1, "{:?}", m.files);
        assert_eq!(affected_paths(&m), ["old/c.rs"]);
        // The root, to find `old`, and `old` itself.
        assert_eq!((listings, reads), (2, 1));
    }

    /// A directory that is gone at the head is empty, not an error.
    #[test]
    fn a_deleted_file_in_a_deleted_directory_scans_nothing_and_is_no_error() {
        let mut repo = RepoBuilder::new();
        repo.write("gone/deep/a.rs", OLD.as_bytes());
        repo.write("gone/deep/c.rs", CALLER.as_bytes());
        repo.write("top.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.remove("gone/deep/a.rs");
        repo.remove("gone/deep/c.rs");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let (m, (listings, reads, _, _)) = counted(&s, &Options::default());
        assert_eq!(status_count(&m, "deleted"), 2);
        assert!(uses(&m).is_empty());
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
        // Only the root is listed: `gone` is not in it. Nothing is read.
        assert_eq!((listings, reads), (1, 0));
    }

    // ---- a changed path with the content it had is a candidate (F2) ----

    const TWIN: &str = "pub fn tgt() -> u8 {\n    9\n}\n";

    /// How `b.rs`, a second definition of `tgt` beside the changed `a.rs`, is
    /// touched between the commits.
    #[derive(Clone, Copy)]
    enum Touch {
        Nothing,
        Mode,
        Rename,
    }

    /// `a.rs` changes `tgt`, `b.rs` also defines `tgt`, `c.rs` calls it.
    fn twin_of(touch: Touch) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write(
            match touch {
                Touch::Rename => "b0.rs",
                _ => "b.rs",
            },
            TWIN.as_bytes(),
        );
        repo.write("c.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        match touch {
            Touch::Nothing => {}
            Touch::Mode => repo.chmod_x("b.rs"),
            Touch::Rename => {
                repo.remove("b0.rs");
                repo.write("b.rs", TWIN.as_bytes());
            }
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    /// A twin definition in a file that changed only its mode or its name still
    /// counts: one changed `tgt` and two definitions make the edge `inferred`.
    fn twin_edge_is_inferred(touch: Touch, status: &str) {
        let m = checked(&twin_of(touch), &Options::default());
        if !status.is_empty() {
            let b = m
                .files
                .iter()
                .find(|f| f.new_path.as_deref() == Some("b.rs"));
            assert_eq!(b.map(|f| f.status.as_str()), Some(status));
            let bare = m.hunks.iter().filter(|h| h.old_len + h.new_len == 0);
            assert_eq!(bare.count(), 1, "one hunk with no lines");
        }
        assert_eq!(uses(&m).len(), 1);
        assert_eq!(uses(&m)[0].provenance, Provenance::Inferred);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_twin_definition_in_an_untouched_file_makes_the_edge_inferred() {
        twin_edge_is_inferred(Touch::Nothing, "");
    }

    #[test]
    fn a_twin_definition_in_a_file_that_only_changed_mode_is_seen() {
        twin_edge_is_inferred(Touch::Mode, "modified");
    }

    #[test]
    fn a_twin_definition_in_a_purely_renamed_file_is_seen() {
        twin_edge_is_inferred(Touch::Rename, "renamed");
    }

    /// `a.rs` changes `tgt`, `c.rs` calls it, and `b.rs` holds a twin definition
    /// of `tgt` and CHANGES between the commits, but the diff gives it no line
    /// hunks (it is binary, or over the size cap). Its content changed, so it is
    /// a changed path and never an unchanged candidate: its definitions stay out
    /// of the catalog and the scan does not read it.
    fn changed_without_hunks(base_b: &str, head_b: &str) -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write("b.rs", base_b.as_bytes());
        repo.write("c.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        repo.write("b.rs", head_b.as_bytes());
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    /// The edge `user -> tgt` is `approximate` when `a.rs` is the one definition
    /// of `tgt` that the scan may count.
    fn only_a_defines_tgt(m: &Model) {
        assert_eq!(affected_paths(m), ["c.rs"]);
        assert_eq!(uses(m).len(), 1);
        assert_eq!(uses(m)[0].provenance, Provenance::Approximate);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_binary_file_that_changed_is_not_an_unchanged_candidate() {
        let (old, new) = (format!("// \0 1\n{TWIN}"), format!("// \0 2\n{TWIN}"));
        let s = changed_without_hunks(&old, &new);
        let m = checked(&s, &Options::default());
        let b = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some("b.rs"));
        let bare = m.hunks.iter().filter(|h| Some(h.file) == b);
        assert_eq!(bare.map(|h| h.old_len + h.new_len).collect::<Vec<_>>(), [0]);
        assert!(m.not_analyzed.iter().any(|n| n.path == "b.rs"), "binary");
        only_a_defines_tgt(&m);
    }

    #[test]
    fn an_oversize_file_that_changed_is_not_an_unchanged_candidate() {
        let pad = "x".repeat(400);
        let (old, new) = (format!("{TWIN}// {pad} 1\n"), format!("{TWIN}// {pad} 2\n"));
        let s = changed_without_hunks(&old, &new);
        let opts = Options {
            max_blob_bytes: 300,
            ..Options::default()
        };
        let m = checked(&s, &opts);
        assert!(m.not_analyzed.iter().any(|n| n.path == "b.rs"), "too big");
        only_a_defines_tgt(&m);
    }

    /// A caller that only changed its mode is read like any unchanged file.
    #[test]
    fn a_caller_that_only_changed_its_mode_is_scanned() {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write("c.rs", CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        repo.chmod_x("c.rs");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let (m, (_, reads, parses, _)) = counted(&s, &Options::default());
        assert_eq!(affected_paths(&m), ["c.rs"]);
        assert_eq!(uses(&m).len(), 1);
        // `c.rs` is read once, as a candidate. `a.rs` is a changed file.
        assert_eq!((reads, parses), (1, 1));
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    // ---- an exact rename keeps its language (review G2) ----

    /// `a.rs` changes `tgt`, and `from` holds `CALLER` at the base and is
    /// renamed to `to` with no edit.
    fn renamed_caller(from: &str, to: &str) -> Model {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write(from, CALLER.as_bytes());
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        repo.remove(from);
        repo.write(to, CALLER.as_bytes());
        let head = repo.commit("head");
        let m = checked(&Scenario { repo, base, head }, &Options::default());
        let status = |f: &&crate::model::ModelFile| f.new_path.as_deref() == Some(to);
        let moved = m.files.iter().find(status);
        assert_eq!(moved.map(|f| f.status.as_str()), Some("renamed"));
        m
    }

    /// The content was not Rust (or Python) at the base, so the file is not an
    /// unchanged caller: nothing says it called `tgt` before.
    #[test]
    fn a_text_file_renamed_to_rust_is_not_scanned_as_unchanged() {
        let m = renamed_caller("notes.txt", "user.rs");
        assert!(affected(&m).is_empty(), "{:?}", affected_paths(&m));
        assert!(uses(&m).is_empty());
    }

    #[test]
    fn a_python_file_renamed_to_rust_is_not_scanned_as_unchanged() {
        let m = renamed_caller("user.py", "user.rs");
        assert!(affected(&m).is_empty(), "{:?}", affected_paths(&m));
        assert!(uses(&m).is_empty());
    }

    #[test]
    fn a_rust_file_renamed_to_rust_is_scanned() {
        let m = renamed_caller("old_user.rs", "user.rs");
        assert_eq!(affected_paths(&m), ["user.rs"]);
        assert_eq!(uses(&m).len(), 1);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    // ---- a mode-only change of a file that is not analyzed (review G3) ----

    /// `a.rs` changes `tgt`, and `c.rs` holds `content` in both commits. With
    /// `chmod` the head gives `c.rs` another mode and nothing else.
    fn mode_only_caller(content: &[u8], chmod: bool, opts: &Options) -> Model {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.write("c.rs", content);
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        if chmod {
            repo.chmod_x("c.rs");
        }
        let head = repo.commit("head");
        checked(&Scenario { repo, base, head }, opts)
    }

    /// A file that cannot be analyzed says the same whether or not its mode
    /// changed: the scan reports the gap with its usual code, and the file stays
    /// listed in `not_analyzed` for the reason the diff gave.
    fn same_gap_touched_or_not(content: &[u8], reason: &str, code: &str, opts: &Options) {
        let (touched, untouched) = (
            mode_only_caller(content, true, opts),
            mode_only_caller(content, false, opts),
        );
        assert!(
            incomplete(&untouched, code),
            "{:?}",
            untouched.graph.incomplete
        );
        assert_eq!(touched.graph.incomplete, untouched.graph.incomplete);
        let listed = |m: &Model| m.not_analyzed.iter().any(|n| n.path == "c.rs");
        assert!(listed(&touched), "{reason} is not listed");
        assert!(!listed(&untouched));
    }

    #[test]
    fn a_binary_caller_that_only_changed_its_mode_says_uses_unparsed() {
        let content = b"pub fn user() {\n    let _ = tgt();\n}\n// \0\n";
        same_gap_touched_or_not(content, "binary", "uses_unparsed", &Options::default());
    }

    #[test]
    fn a_non_utf8_caller_that_only_changed_its_mode_says_uses_unparsed() {
        let content = b"pub fn user() {\n    let _ = tgt();\n}\n// \xff\n";
        same_gap_touched_or_not(content, "non_utf8", "uses_unparsed", &Options::default());
    }

    #[test]
    fn an_oversize_caller_that_only_changed_its_mode_says_uses_bytes() {
        let opts = Options {
            max_blob_bytes: 100,
            ..Options::default()
        };
        let pad = "x".repeat(200);
        let content = format!("pub fn user() {{\n    let _ = tgt();\n}}\n// {pad}\n");
        same_gap_touched_or_not(content.as_bytes(), "too_large", "uses_bytes", &opts);
    }

    /// A symlink that became a regular file with the same blob (a type change)
    /// is not "the same content": at the base it was a link, not code. It stays a
    /// changed path, with its reason in `not_analyzed`, and is not scanned.
    #[test]
    fn a_symlink_that_became_a_file_with_the_same_blob_is_not_scanned_as_unchanged() {
        let mut repo = RepoBuilder::new();
        repo.write("a.rs", OLD.as_bytes());
        repo.symlink("c.rs", CALLER);
        let base = repo.commit("base");
        repo.write("a.rs", NEW.as_bytes());
        repo.remove("c.rs");
        repo.write("c.rs", CALLER.as_bytes());
        let head = repo.commit("head");
        let m = checked(&Scenario { repo, base, head }, &Options::default());
        let status = |f: &&crate::model::ModelFile| f.new_path.as_deref() == Some("c.rs");
        assert_eq!(
            m.files.iter().find(status).map(|f| f.status.as_str()),
            Some("type_change")
        );
        assert!(m.not_analyzed.iter().any(|n| n.path == "c.rs"));
        assert!(affected(&m).is_empty(), "{:?}", affected_paths(&m));
    }

    // ---- the budgets, with the scan called directly ----

    struct Run {
        out: ScanOut,
        parse_used: u64,
        parse_spent: bool,
        idents_used: usize,
    }

    fn scan(
        s: &Scenario,
        changed: &[&str],
        names: &[&str],
        opts: &Options,
        before: (u64, bool, usize),
    ) -> Run {
        let repo = Repo::open(s.repo.path()).expect("opens");
        let head = repo.resolve_commit(&s.head).expect("head");
        let paths: Vec<FilePaths<'_>> = changed
            .iter()
            .map(|p| (Some(p.as_bytes()), Some(p.as_bytes())))
            .collect();
        let mut parsers = Parsers::new();
        let (mut parse_used, mut parse_spent, mut idents_used) = before;
        let out = scan_unchanged(
            &repo,
            head,
            &paths,
            &ScanScope::default(),
            &names_of(names),
            opts,
            &mut Meters {
                parsers: &mut parsers,
                parse_used: &mut parse_used,
                parse_spent: &mut parse_spent,
                idents_used: &mut idents_used,
            },
        );
        Run {
            out,
            parse_used,
            parse_spent,
            idents_used,
        }
    }

    fn paths_of(r: &Run) -> Vec<String> {
        r.out
            .files
            .iter()
            .map(|f| String::from_utf8_lossy(&f.path).into_owned())
            .collect()
    }

    const FRESH: (u64, bool, usize) = (0, false, 0);

    /// A caller of `tgt` with a name of its own, of the same length for each
    /// letter.
    fn caller(c: char) -> String {
        format!("pub fn user_{c}() {{\n    let _ = tgt();\n}}\n")
    }

    fn five_callers() -> Scenario {
        let all: Vec<(String, String)> = ['e', 'b', 'd', 'a', 'c']
            .iter()
            .map(|&c| (format!("src/{c}.rs"), caller(c)))
            .collect();
        let refs: Vec<(&str, &str)> = all.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        repo_of(&refs)
    }

    #[test]
    fn the_read_file_cap_sets_uses_files() {
        let s = five_callers();
        let cap = |n| Options {
            max_graph_read_files: n,
            ..Options::default()
        };
        reset();
        let r = scan(&s, &[SIBLINGS_CHANGED], &["tgt"], &cap(2), FRESH);
        // The first two in path order, and the cut is said.
        assert_eq!(paths_of(&r), ["src/a.rs", "src/b.rs"]);
        assert_eq!(r.out.incomplete, ["uses_files"]);
        assert_eq!(counts().1, 2, "the third is never read");
        // At the cap exactly nothing is cut: lib.rs is a changed path, so five
        // candidates remain.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(5), FRESH);
        assert_eq!(paths_of(&r).len(), 5);
        assert!(r.out.incomplete.is_empty(), "{:?}", r.out.incomplete);
        // No file at all.
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(0), FRESH);
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_files"]);
        assert_eq!(counts().1, 0);
    }

    #[test]
    fn the_read_byte_cap_sets_uses_bytes() {
        let s = five_callers();
        let size = caller('a').len() as u64;
        let cap = |bytes| Options {
            max_graph_read_bytes: bytes,
            ..Options::default()
        };
        // Room for two files and a byte short of the third.
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(3 * size - 1), FRESH);
        assert_eq!(paths_of(&r), ["src/a.rs", "src/b.rs"]);
        assert_eq!(r.out.incomplete, ["uses_bytes"]);
        assert_eq!(counts().1, 2);
        // Exactly the bytes of all five: no cut.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &cap(5 * size), FRESH);
        assert_eq!(paths_of(&r).len(), 5);
        assert!(r.out.incomplete.is_empty());
        // The bytes of a blob at many paths count once.
        let same = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
        ]);
        let r = scan(&same, &["src/lib.rs"], &["tgt"], &cap(size), FRESH);
        assert_eq!(paths_of(&r).len(), 3);
        assert!(r.out.incomplete.is_empty(), "{:?}", r.out.incomplete);
    }

    /// `a_sparse.rs` is long and holds one hit; `b_dense.rs` is short and all
    /// hits. A budget that fits only the dense file keeps it if the files are
    /// parsed by hit density, and loses it if they go in path order, where the
    /// sparse file is first and ends the budget.
    #[test]
    fn the_parse_budget_sets_uses_parse_budget_and_the_order_is_hit_density() {
        let filler: String = (0..120).map(|i| format!("// filler line {i}\n")).collect();
        let sparse = format!("{filler}pub fn sparse() {{\n    tgt();\n}}\n");
        let dense = "pub fn dense() {\n    tgt(); tgt(); tgt(); tgt();\n}\n";
        let s = repo_of(&[("src/a_sparse.rs", &sparse), ("src/b_dense.rs", dense)]);
        let opts = Options {
            max_total_parse_bytes: 600,
            ..Options::default()
        };
        assert!(sparse.len() > 600);
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, FRESH);
        assert_eq!(paths_of(&r), ["src/b_dense.rs"]);
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
        assert_eq!(counts().2, 1, "the sparse file is never parsed");
        // The dense file was charged at least its length, and the budget is
        // spent by the sparse file that did not fit.
        assert!(r.parse_used >= dense.len() as u64);
        assert!(r.parse_spent);
        // With a roomy budget both are parsed, in path order in the output.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert_eq!(paths_of(&r), ["src/a_sparse.rs", "src/b_dense.rs"]);
        assert!(r.out.incomplete.is_empty());
    }

    #[test]
    fn a_spent_parse_budget_refuses_every_hit_file_without_a_parse() {
        let s = five_callers();
        reset();
        let r = scan(
            &s,
            &["src/lib.rs"],
            &["tgt"],
            &Options::default(),
            (0, true, 0),
        );
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
        assert_eq!(counts().2, 0);
        // The budget is the model's: what the changed files spent is gone.
        let opts = Options {
            max_total_parse_bytes: 100,
            ..Options::default()
        };
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, (100, false, 0));
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_parse_budget"]);
    }

    #[test]
    fn a_blob_at_many_paths_is_charged_to_the_parse_budget_once() {
        let one = repo_of(&[("src/a.rs", CALLER)]);
        let many = repo_of(&[
            ("src/a.rs", CALLER),
            ("src/b.rs", CALLER),
            ("src/c.rs", CALLER),
            ("src/d.rs", CALLER),
        ]);
        let opts = Options::default();
        let (a, b) = (
            scan(&one, &["src/lib.rs"], &["tgt"], &opts, FRESH),
            scan(&many, &["src/lib.rs"], &["tgt"], &opts, FRESH),
        );
        assert!(a.parse_used >= CALLER.len() as u64);
        assert_eq!(a.parse_used, b.parse_used);
        assert_eq!(a.idents_used, b.idents_used);
        assert_eq!((a.out.files.len(), b.out.files.len()), (1, 4));
        // The paths share one parse.
        assert!(Rc::ptr_eq(&b.out.files[0].symbols, &b.out.files[3].symbols));
    }

    #[test]
    fn the_identifier_records_of_a_scanned_file_are_charged_and_cut_at_the_cap() {
        let s = repo_of(&[("src/caller.rs", CALLER)]);
        let opts = Options::default();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &opts, FRESH);
        assert!(r.idents_used >= 2, "{}", r.idents_used);
        assert!(r.out.incomplete.is_empty());
        // One record of room: the index is cut, and the model says so.
        let tight = Options {
            max_index_records: 1,
            ..Options::default()
        };
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &tight, FRESH);
        assert_eq!(r.out.incomplete, ["uses_records"]);
        assert_eq!(r.idents_used, 1);
        // No room at all, because the changed files used it.
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &tight, (0, false, 1));
        assert_eq!(r.out.incomplete, ["uses_records"]);
    }

    #[test]
    fn a_hit_file_that_is_not_utf8_is_unparsed_and_not_charged() {
        let mut repo = RepoBuilder::new();
        repo.write("src/lib.rs", OLD.as_bytes());
        repo.write("src/bad.rs", b"fn user() { tgt(); } // \xff\xfe\n");
        let base = repo.commit("base");
        repo.write("src/lib.rs", NEW.as_bytes());
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert!(r.out.files.is_empty());
        assert_eq!(r.out.incomplete, ["uses_unparsed"]);
        assert_eq!(r.parse_used, 0);
        assert_eq!(counts().2, 0);
    }

    #[test]
    fn the_total_of_directory_entries_stops_the_deepest_and_says_dir_entries() {
        let mut repo = RepoBuilder::new();
        for d in ["a", "a/b", "a/b/c"] {
            repo.write(format!("{d}/lib.rs"), OLD.as_bytes());
            repo.write(format!("{d}/caller.rs"), CALLER.as_bytes());
        }
        let base = repo.commit("base");
        for d in ["a", "a/b", "a/b/c"] {
            repo.write(format!("{d}/lib.rs"), NEW.as_bytes());
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let names = ["tgt"];
        let changed = ["a/lib.rs", "a/b/lib.rs", "a/b/c/lib.rs"];
        // Everything fits.
        let r = scan(&s, &changed, &names, &Options::default(), FRESH);
        assert_eq!(
            paths_of(&r),
            ["a/b/c/caller.rs", "a/b/caller.rs", "a/caller.rs"]
        );
        // The root (1 entry), `a` (3) and `a/b` (3) cost 7: `a/b/c` is not read.
        SCAN_ENTRIES_TOTAL.with(|c| c.set(7));
        let r = scan(&s, &changed, &names, &Options::default(), FRESH);
        SCAN_ENTRIES_TOTAL.with(|c| c.set(MAX_SCAN_ENTRIES_TOTAL));
        assert_eq!(paths_of(&r), ["a/b/caller.rs", "a/caller.rs"]);
        assert_eq!(r.out.incomplete, ["dir_entries"]);
    }

    #[test]
    fn a_blob_named_by_a_changed_path_is_not_a_candidate() {
        // `lib.rs` holds `tgt` and is changed: it is read for its own parse
        // only. A renamed file's new path is a changed path too.
        let s = repo_of(&[("src/caller.rs", CALLER)]);
        reset();
        let r = scan(&s, &["src/lib.rs"], &["tgt"], &Options::default(), FRESH);
        assert_eq!(paths_of(&r), ["src/caller.rs"]);
        assert_eq!(counts().1, 1);
        // A deleted file has no new path: it names no directory by `paths`. Its
        // old directory is in the scope.
        let repo = Repo::open(s.repo.path()).expect("opens");
        let head = repo.resolve_commit(&s.head).expect("head");
        let mut parsers = Parsers::new();
        let (mut used, mut spent, mut idents) = (0u64, false, 0usize);
        let out = scan_unchanged(
            &repo,
            head,
            &[(Some(b"src/gone.rs"), None)],
            &ScanScope::default(),
            &names_of(&["tgt"]),
            &Options::default(),
            &mut Meters {
                parsers: &mut parsers,
                parse_used: &mut used,
                parse_spent: &mut spent,
                idents_used: &mut idents,
            },
        );
        assert!(out.files.is_empty() && out.incomplete.is_empty());
    }
}
