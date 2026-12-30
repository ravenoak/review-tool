//! `governs` edges: the docs of the rules tree that govern a hunk (ADR 0024,
//! R72, spike S6 algorithm B2).
//!
//! The rules tree is the tree of the rules commit, never head or the work tree
//! (I4). A *doc* is a regular-file entry named `AGENTS.md` or `CLAUDE.md`, ASCII
//! case folded and with the characters that fold to ASCII mapped; a symlink, a submodule or a directory of that name is not one.
//!
//! The pass reads each distinct existing ancestor directory of the changed paths
//! once, top down. The directories are the nodes of a trie whose names borrow
//! from the paths the model already holds, so the memory is a few words for
//! each directory and no path text is copied. A directory read scans its
//! entries once: it finds the docs, the child directories the trie wants, and
//! the files that `[[governs]]` entries name. No scan of a parent per child, no
//! lookup from the root per path, and a tree is never trusted to be sorted.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use super::graph::{
    DocState, Edge, EdgeKind, Node, NodeKind, Provenance, Scope, doc_id, hunk_span,
};
use super::{ModelFile, ModelHunk};
use crate::config::ascii_fold_map;
use crate::repo::MAX_TREE_BYTES;
use crate::{EntryKind, Error, Repo, RuleSet, escape_text};

/// Most docs that govern one hunk (R72).
pub(crate) const MAX_DOCS_PER_HUNK: usize = 8;
/// Most entries of one directory that the pass reads (R72).
pub(crate) const MAX_DIR_ENTRIES: usize = 65_536;

/// Most entries the pass scans in the directories of one model (F5): a hostile
/// rules commit can map each of 250,000 directories to one shared tree of
/// `MAX_DIR_ENTRIES` entries, and the cap of one directory bounds nothing in all.
pub(crate) const MAX_DIR_ENTRIES_TOTAL: usize = 4_194_304;

#[cfg(test)]
thread_local! {
    /// The total a test runs the pass with, on this thread, in place of
    /// `MAX_DIR_ENTRIES_TOTAL`: a test cannot build millions of entries.
    pub(crate) static DIR_ENTRIES_TOTAL: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_DIR_ENTRIES_TOTAL) };
}

/// The total of entries the pass may scan in one model.
fn dir_entries_total() -> usize {
    #[cfg(test)]
    return DIR_ENTRIES_TOTAL.with(|c| c.get());
    #[cfg(not(test))]
    MAX_DIR_ENTRIES_TOTAL
}

/// The old and the new path of one file.
pub(crate) type FilePaths<'a> = (Option<&'a [u8]>, Option<&'a [u8]>);

/// One entry of a directory: its name, its kind and its object id.
pub(super) type Row = (Vec<u8>, EntryKind, gix::ObjectId);

/// Where a kind stands when one name has entries of more than one kind: a file
/// first (a file is what both passes read: a doc, a candidate), then a
/// directory, a symlink and a submodule.
fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Blob => 0,
        EntryKind::Tree => 1,
        EntryKind::Link => 2,
        EntryKind::Commit => 3,
    }
}

/// The entries of one directory with one entry for each name, in name order, and
/// whether a name occurred more than once (review G1). Names compare by exact
/// bytes, whatever the kind: a blob and a tree of one name are a repeat. A tree
/// is never trusted to be sorted or to be free of repeats, so the entry kept is
/// the first by (kind rank, object id), and does not depend on the order of the
/// entries (I5). A repeat is a malformed tree, and the caller says `bad_object`.
pub(super) fn one_per_name(mut rows: Vec<Row>) -> (Vec<Row>, bool) {
    rows.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| kind_rank(a.1).cmp(&kind_rank(b.1)))
            .then_with(|| a.2.cmp(&b.2))
    });
    let before = rows.len();
    rows.dedup_by(|later, first| later.0 == first.0);
    let repeated = rows.len() != before;
    (rows, repeated)
}

/// What the pass found.
pub(crate) struct Governs {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// `graph.incomplete` codes: `bad_object`, `dir_entries`, `docs_per_hunk`.
    pub incomplete: Vec<&'static str>,
}

/// The two doc names, in their order: `AGENTS.md` first.
const DOC_NAMES: [&[u8]; 2] = [b"AGENTS.md", b"CLAUDE.md"];

/// The rank of a name that is a doc name under ASCII case fold, as written and
/// with the characters a filesystem folds to ASCII mapped (R40, ADR 0021:
/// U+017F is `s`).
fn doc_rank(name: &[u8]) -> Option<usize> {
    let rank = |n: &[u8]| DOC_NAMES.iter().position(|d| n.eq_ignore_ascii_case(d));
    rank(name).or_else(|| ascii_fold_map(name).and_then(|m| rank(&m)))
}

pub(super) const NO_PARENT: usize = usize::MAX;

/// The directories that matter: every ancestor directory of a changed path, and
/// of a `[[governs]]` doc. Index 0 is the root. A directory is created after its
/// parent, so a parent has the smaller index. The unchanged-file scan of `uses`
/// (R79) builds the same trie over the new paths.
pub(super) struct Trie<'a> {
    pub(super) parent: Vec<usize>,
    pub(super) name: Vec<&'a [u8]>,
    /// (parent, name) to the directory.
    pub(super) index: BTreeMap<(usize, &'a [u8]), usize>,
}

impl<'a> Trie<'a> {
    pub(super) fn new() -> Self {
        Trie {
            parent: vec![NO_PARENT],
            name: vec![&[]],
            index: BTreeMap::new(),
        }
    }

    pub(super) fn child(&mut self, parent: usize, name: &'a [u8]) -> usize {
        if let Some(&id) = self.index.get(&(parent, name)) {
            return id;
        }
        let id = self.parent.len();
        self.parent.push(parent);
        self.name.push(name);
        self.index.insert((parent, name), id);
        id
    }

    /// The directory that holds `path`, and the last part of it.
    pub(super) fn dir_of(&mut self, path: &'a [u8]) -> (usize, &'a [u8]) {
        let mut dir = 0;
        let mut parts = path.split(|&b| b == b'/').peekable();
        let mut last = path;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                last = part;
                break;
            }
            dir = self.child(dir, part);
        }
        (dir, last)
    }

    /// The path of directory `dir`, `/`-separated, with no trailing `/`.
    pub(super) fn path_of(&self, dir: usize) -> Vec<u8> {
        let mut parts = Vec::new();
        let mut cur = dir;
        while cur != 0 && cur != NO_PARENT {
            parts.push(self.name[cur]);
            cur = self.parent[cur];
        }
        parts.reverse();
        parts.join(&b'/')
    }
}

/// A doc found in the rules tree: its directory and the exact name bytes.
struct Doc {
    dir: usize,
    name: Vec<u8>,
}

/// What the changed files say about one doc, read when the doc is first
/// considered.
struct DocFacts {
    /// Files whose old or new path is the doc's path: their hunks are not
    /// governed by it.
    own: Vec<usize>,
    state: DocState,
}

fn is_deleting(status: &str) -> bool {
    matches!(status, "deleted" | "renamed")
}

/// What one scan of a tree object kept (F5). Nothing here depends on the
/// directory that named the tree, so every directory that names it reuses it.
struct TreeScan {
    /// What the scan costs the budget: the entries it visited, at least 1, and
    /// the size of the tree over 64 bytes (a tree that decodes nothing is not
    /// free, and the bytes decoded in one model are bounded by the total).
    charge: usize,
    /// The tree was not a tree, did not decode or could not be read (R34).
    failed: bool,
    /// An entry with a file mode named no blob, a name occurs twice, or the tree
    /// failed: `bad_object`.
    bad: bool,
    /// The tree has more entries than the scan could take: `dir_entries`.
    cut: bool,
    /// The child trees whose names some directory of the trie has.
    kids: BTreeMap<Vec<u8>, gix::ObjectId>,
    /// The blobs of the names a `[[governs]]` entry wants.
    blobs: BTreeMap<Vec<u8>, gix::ObjectId>,
    /// The names of the docs, sorted, without repeats, at most one more than a
    /// hunk may take.
    kept: Vec<Vec<u8>>,
}

/// Scans tree `id` for at most `max` entries and keeps what any directory may
/// want of it.
fn scan_once(
    repo: &Repo,
    id: gix::ObjectId,
    max: usize,
    child_names: &BTreeSet<&[u8]>,
    wanted_names: &BTreeSet<&[u8]>,
) -> TreeScan {
    let mut scan = TreeScan {
        charge: 1,
        failed: false,
        bad: false,
        cut: false,
        kids: BTreeMap::new(),
        blobs: BTreeMap::new(),
        kept: Vec::new(),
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
        // The entry that led here has a directory mode and names something that
        // is not a tree, or the tree does not decode, or the object cannot be
        // read: no entries and no docs, and the model says so (R34). The rules
        // tree may be hostile, and the diff never read this directory, so the
        // model is built without it. Only the path to the rules config fails
        // closed.
        Ok(None) | Err(_) => {
            scan.failed = true;
            scan.bad = true;
            return scan;
        }
    }
    // One entry for each name, the same one whatever the order of the tree's. A
    // name that repeats is a malformed tree: the model says so.
    let (rows, repeated) = one_per_name(rows);
    scan.bad |= repeated;
    let mut found: Vec<(usize, Vec<u8>, gix::ObjectId)> = Vec::new();
    for (name, kind, oid) in rows {
        match kind {
            EntryKind::Tree => {
                if child_names.contains(name.as_slice()) {
                    scan.kids.insert(name, oid);
                }
            }
            EntryKind::Blob => {
                if let Some(rank) = doc_rank(&name) {
                    found.push((rank, name.clone(), oid));
                }
                if wanted_names.contains(name.as_slice()) {
                    scan.blobs.insert(name, oid);
                }
            }
            EntryKind::Link | EntryKind::Commit => {}
        }
    }
    // By doc rank, then by name, so the order does not depend on the tree's. One
    // more than a hunk may take, so a hunk that lost a doc knows it. (A name is
    // there once, so there is nothing to drop.)
    found.sort();
    // An entry with a file mode must name a blob: one that names anything else is
    // no doc (R34).
    for (_, name, oid) in found {
        if scan.kept.len() > MAX_DOCS_PER_HUNK {
            break;
        }
        if repo.is_blob(oid) {
            scan.kept.push(name);
        } else {
            scan.bad = true;
        }
    }
    scan
}

/// The docs that govern each hunk of the model, as nodes and edges (R72).
///
/// `paths` is the old and new path of each file, in the order of `files`.
/// `globs_ok` says for each file whether the glob meter had room for its
/// `[[governs]]` globs (R44): when it did not, the file and every later one get
/// no `glob` edge, and `config.error` already says `glob_work_exceeded`.
pub(crate) fn governs(
    repo: &Repo,
    rules_commit: gix::ObjectId,
    rules: &RuleSet,
    paths: &[FilePaths],
    files: &[ModelFile],
    hunks: &[ModelHunk],
    globs_ok: &[bool],
) -> Result<Governs, Error> {
    let mut out = Governs {
        nodes: Vec::new(),
        edges: Vec::new(),
        incomplete: Vec::new(),
    };
    if hunks.is_empty() {
        return Ok(out);
    }

    // The trie: the directory of each file's path (new, else old: R57), and of
    // each `[[governs]]` doc.
    let mut trie = Trie::new();
    let file_dir: Vec<usize> = paths
        .iter()
        .map(|(old, new)| trie.dir_of(new.or(*old).unwrap_or_default()).0)
        .collect();
    let entries = rules.governs();
    // The entries that name a file, by directory: (name, entry index).
    let mut wanted: BTreeMap<usize, BTreeMap<&[u8], Vec<usize>>> = BTreeMap::new();
    for (j, (doc, _)) in entries.iter().enumerate() {
        let (dir, name) = trie.dir_of(doc.as_bytes());
        wanted
            .entry(dir)
            .or_default()
            .entry(name)
            .or_default()
            .push(j);
    }

    // One top-down pass, one scan for each distinct tree object that a directory
    // of the rules tree names, and one read for each.
    let count = trie.parent.len();
    let mut tree: Vec<Option<gix::ObjectId>> = vec![None; count];
    tree[0] = Some(repo.tree_id_of(rules_commit)?);
    // The docs of each directory, as a range of `docs`, and the nearest
    // directory at or above it that holds a doc.
    let mut docs: Vec<Doc> = Vec::new();
    let mut doc_range: Vec<(usize, usize)> = vec![(0, 0); count];
    let mut nearest: Vec<Option<usize>> = vec![None; count];
    // The doc of each `[[governs]]` entry, if it is a regular file in the tree.
    let mut entry_doc: Vec<Option<usize>> = vec![None; entries.len()];
    // The entries the pass may still scan in all (F5). The distinct directories
    // are taken shallowest first, so when the budget runs out the deepest are the
    // ones not read and the docs near the root survive. Ties go by the names on
    // the way down, so the order does not depend on the order of the changed
    // files or of a tree.
    let mut budget = dir_entries_total();
    let mut cut = false;
    // An entry of the rules tree lied about its object (R34).
    let mut bad = false;
    // The names a scan keeps: the names of the trie's directories, and the names
    // that a `[[governs]]` entry wants. Nothing else in a tree is kept.
    let child_names: BTreeSet<&[u8]> = trie.name.iter().skip(1).copied().collect();
    let wanted_names: BTreeSet<&[u8]> = wanted
        .values()
        .flat_map(|names| names.keys().copied())
        .collect();
    // What each distinct tree object gave on its one scan, whatever its depth.
    let mut scans: BTreeMap<gix::ObjectId, TreeScan> = BTreeMap::new();
    let mut by_depth: Vec<Vec<usize>> = Vec::new();
    let mut depth = vec![0usize; count];
    for dir in 0..count {
        let d = if dir == 0 {
            0
        } else {
            depth[trie.parent[dir]] + 1
        };
        depth[dir] = d;
        if by_depth.len() <= d {
            by_depth.resize_with(d + 1, Vec::new);
        }
        by_depth[d].push(dir);
    }
    // The place of each directory in the order of the pass.
    let mut rank = vec![0usize; count];
    let mut next_rank = 0usize;
    for mut level in by_depth {
        level.sort_by(|&a, &b| {
            (rank[trie.parent[a].min(count - 1)], trie.name[a])
                .cmp(&(rank[trie.parent[b].min(count - 1)], trie.name[b]))
        });
        for &dir in &level {
            rank[dir] = next_rank;
            next_rank += 1;
            nearest[dir] = if dir == 0 {
                None
            } else {
                nearest[trie.parent[dir]]
            };
        }
        for &dir in &level {
            let Some(id) = tree[dir] else { continue };
            // A tree object that was scanned before, at any depth, is not read or
            // charged again: its kept names are reused, and the reasons it gave
            // (`bad`, `cut`) are already in the pass. A doc path is per
            // directory, so only names are shared (F5).
            if let Entry::Vacant(slot) = scans.entry(id) {
                // The budget is spent: this directory is not read, and neither
                // are the ones under it, whose trees only a read of it would
                // name.
                if budget == 0 {
                    cut = true;
                    continue;
                }
                let scan = scan_once(
                    repo,
                    id,
                    MAX_DIR_ENTRIES.min(budget),
                    &child_names,
                    &wanted_names,
                );
                // What the scan visited is spent, whether or not it succeeded.
                budget = budget.saturating_sub(scan.charge);
                bad |= scan.bad;
                cut |= scan.cut;
                slot.insert(scan);
            }
            let Some(scan) = scans.get(&id) else { continue };
            // A tree that was not a tree, did not decode or could not be read has
            // no entries and no docs (R34).
            if scan.failed {
                continue;
            }
            for (&(_, name), &child) in trie.index.range((dir, &[][..])..(dir + 1, &[][..])) {
                if let Some(&oid) = scan.kids.get(name) {
                    tree[child] = Some(oid);
                }
            }
            let start = docs.len();
            docs.extend(scan.kept.iter().map(|name| Doc {
                dir,
                name: name.clone(),
            }));
            doc_range[dir] = (start, docs.len());
            if docs.len() > start {
                nearest[dir] = Some(dir);
            }
            // The docs of this directory are contiguous, the extra ones of the
            // entries (a name that is not `AGENTS.md` or `CLAUDE.md`) at the end.
            let want = wanted.remove(&dir).unwrap_or_default();
            for (&name, js) in &want {
                if let Some(&oid) = scan.blobs.get(name) {
                    for &j in js {
                        if entry_doc[j].is_some() {
                            continue;
                        }
                        if !repo.is_blob(oid) {
                            bad = true;
                            continue;
                        }
                        let slot = (start..docs.len())
                            .find(|&s| docs[s].name == name)
                            .unwrap_or_else(|| {
                                docs.push(Doc {
                                    dir,
                                    name: name.to_vec(),
                                });
                                docs.len() - 1
                            });
                        entry_doc[j] = Some(slot);
                    }
                }
            }
        }
    }
    if bad {
        out.incomplete.push("bad_object");
    }
    if cut {
        out.incomplete.push("dir_entries");
    }

    // The files that may be a doc: by name, or named by a `[[governs]]` entry.
    let governs_docs: BTreeSet<&[u8]> = entries.iter().map(|(d, _)| d.as_bytes()).collect();
    let mut named: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    for (i, (old, new)) in paths.iter().enumerate() {
        let mut both = [*old, *new].into_iter().flatten().collect::<Vec<_>>();
        both.dedup();
        for p in both {
            let base = p.rsplit(|&b| b == b'/').next().unwrap_or(p);
            if doc_rank(base).is_some() || governs_docs.contains(p) {
                named.entry(p).or_default().push(i);
            }
        }
    }

    let doc_path = |slot: usize, docs: &[Doc]| {
        let mut path = trie.path_of(docs[slot].dir);
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(&docs[slot].name);
        path
    };
    let mut facts: Vec<Option<DocFacts>> = (0..docs.len()).map(|_| None).collect();
    let mut node_id: Vec<Option<String>> = vec![None; docs.len()];

    let mut lost = false;
    let mut last_file = usize::MAX;
    let mut glob_slots: Vec<usize> = Vec::new();
    for h in hunks {
        let f = h.file;
        if f >= file_dir.len() {
            continue;
        }
        if f != last_file {
            last_file = f;
            glob_slots.clear();
            let path = paths[f].1.or(paths[f].0).unwrap_or_default();
            if globs_ok.get(f).copied().unwrap_or(false) {
                for (j, slot) in entry_doc.iter().enumerate() {
                    if let Some(slot) = slot
                        && !glob_slots.contains(slot)
                        && rules.governs_matches(j, path)
                    {
                        glob_slots.push(*slot);
                    }
                }
            }
        }
        // The docs of this hunk, nearest directory first: the directory docs,
        // then the glob docs that are not among them. Collecting stops once
        // there are more than a hunk can take, even if the hunk's own file
        // (at most two docs) is among them.
        let mut candidates: Vec<(usize, Scope)> = Vec::new();
        let mut dir = nearest[file_dir[f]];
        while let Some(d) = dir {
            let (from, to) = doc_range[d];
            candidates.extend((from..to).map(|s| (s, Scope::Directory)));
            if candidates.len() > MAX_DOCS_PER_HUNK + 2 {
                break;
            }
            dir = if d == 0 {
                None
            } else {
                nearest[trie.parent[d]]
            };
        }
        candidates.extend(glob_slots.iter().map(|&s| (s, Scope::Glob)));
        let mut chosen: Vec<(usize, Scope)> = Vec::new();
        for (slot, scope) in candidates {
            if scope == Scope::Glob && chosen.iter().any(|(s, _)| *s == slot) {
                continue;
            }
            let info = facts[slot].get_or_insert_with(|| {
                let path = doc_path(slot, &docs);
                let mut state = DocState::Unchanged;
                let mut own = Vec::new();
                for &i in named.get(path.as_slice()).map_or(&[][..], Vec::as_slice) {
                    own.push(i);
                    if paths[i].0 == Some(path.as_slice()) {
                        let deleting = files.get(i).is_some_and(|x| is_deleting(&x.status));
                        state = if deleting || state == DocState::Deleted {
                            DocState::Deleted
                        } else {
                            DocState::Modified
                        };
                    }
                }
                DocFacts { own, state }
            });
            if info.own.contains(&f) {
                continue;
            }
            if chosen.len() == MAX_DOCS_PER_HUNK {
                lost = true;
                break;
            }
            chosen.push((slot, scope));
        }
        for (slot, scope) in chosen {
            if node_id[slot].is_none() {
                let path = doc_path(slot, &docs);
                let id = doc_id(&path);
                out.nodes.push(Node {
                    kind: NodeKind::Doc,
                    id: id.clone(),
                    path: escape_text(&path),
                    path_bytes_hex: path.iter().map(|b| format!("{b:02x}")).collect(),
                    state: facts[slot]
                        .as_ref()
                        .map_or(DocState::Unchanged, |f| f.state),
                    symbol: None,
                    clause: None,
                });
                node_id[slot] = Some(id);
            }
            let from = node_id[slot].clone().unwrap_or_default();
            out.edges.extend(Edge::new(
                EdgeKind::Governs,
                from,
                h.id.clone(),
                Provenance::Deterministic,
                vec![hunk_span(h, files)],
                1,
                Some(scope),
            ));
        }
    }
    if lost {
        out.incomplete.push("docs_per_hunk");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{DIR_ENTRIES_TOTAL, MAX_DIR_ENTRIES_TOTAL};
    use crate::model::{ModelFile, ModelHunk};
    use crate::repo::TREE_READS;
    use crate::{Options, build_model, check_conservation};
    use crate::{RuleSet, repo::Repo};
    use review_testkit::{
        Scenario, Shared, TreeEnt, distinct_garbage_rules, shared_rules, tree_scenario,
    };

    const RULES: TreeEnt = TreeEnt::File(b"rules\n");

    /// `d/d/.../f.txt` with 1,024 directories above it, changed at head, plus
    /// `g.txt` in the directory at depth 500. `docs` names the depths that hold
    /// an `AGENTS.md` (0 is the root).
    fn deep(docs: impl Iterator<Item = usize>) -> Scenario {
        let at = |depth: usize, name: &str| format!("{}{name}", "d/".repeat(depth)).into_bytes();
        let doc_paths: Vec<Vec<u8>> = docs.map(|d| at(d, "AGENTS.md")).collect();
        let (f, g) = (at(1024, "f.txt"), at(500, "g.txt"));
        let mut base: Vec<(&[u8], TreeEnt)> =
            doc_paths.iter().map(|p| (p.as_slice(), RULES)).collect();
        base.push((&f, TreeEnt::File(b"one\n")));
        base.push((&g, TreeEnt::File(b"one\n")));
        tree_scenario(
            &base,
            &[
                (&f, Some(TreeEnt::File(b"one\ntwo\n"))),
                (&g, Some(TreeEnt::File(b"one\ntwo\n"))),
            ],
        )
    }

    /// A doc is named for the directory it sits in, so its path can be longer
    /// than the longest changed path (#123): the file is `MAX_PATH_BYTES` long
    /// and the `AGENTS.md` of its directory is 8 bytes longer. The verifier
    /// bound on a node path is 8,192 bytes (graph_checks `MAX_NODE_PATH_BYTES`),
    /// not `MAX_PATH_BYTES`, for this reason. A bound of `MAX_PATH_BYTES` would
    /// refuse this honest model.
    #[test]
    fn a_doc_path_can_be_8_bytes_longer_than_the_longest_changed_path() {
        use crate::changes::MAX_PATH_BYTES;
        use crate::model::graph::NodeKind;
        // 1,024 directories (the depth limit): one of two bytes and 1,023 of three,
        // so the directory is 4,094 bytes and the file under it is 4,096.
        let dir = format!("dd/{}", ["ddd"; 1023].join("/"));
        let f = format!("{dir}/f").into_bytes();
        let doc = format!("{dir}/AGENTS.md").into_bytes();
        assert_eq!(f.len(), MAX_PATH_BYTES);
        let s = tree_scenario(
            &[(&doc, RULES), (&f, TreeEnt::File(b"one\n"))],
            &[(&f, Some(TreeEnt::File(b"one\ntwo\n")))],
        );
        let (_, m) = reads_of(&s);
        let nodes: Vec<_> = m.nodes.iter().filter(|n| n.kind == NodeKind::Doc).collect();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].path.len(), MAX_PATH_BYTES + 8);
        check_conservation(s.repo.path(), &m, &Options::default())
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
    }

    fn reads_of(s: &Scenario) -> (usize, crate::Model) {
        TREE_READS.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
            .unwrap_or_else(|e| panic!("build_model: {e}"));
        (TREE_READS.with(|c| c.get()), m)
    }

    #[test]
    fn a_1024_deep_path_reads_each_directory_once() {
        // A doc at every level: the nearest eight govern each hunk.
        let s = deep(0..=1024);
        let (reads, m) = reads_of(&s);
        assert!(reads <= 1025, "{reads} tree reads");
        assert_eq!(reads, 1025, "every directory exists, and each is read once");
        assert_eq!(m.edges.len(), 16, "eight docs for each of the two hunks");
        assert_eq!(m.nodes.len(), 16, "the two hunks share no doc");
        assert_eq!(m.graph.incomplete, vec!["docs_per_hunk".to_owned()]);
    }

    #[test]
    fn a_1024_deep_path_with_only_a_root_doc_reads_each_directory_once() {
        let s = deep(std::iter::once(0));
        let (reads, m) = reads_of(&s);
        assert_eq!(reads, 1025);
        assert_eq!(m.edges.len(), 2);
        assert_eq!(m.nodes.len(), 1);
        assert!(m.graph.incomplete.is_empty());
    }

    #[test]
    fn a_directory_missing_from_the_rules_tree_is_not_read() {
        // The rules tree has the root only, and the diff adds a deep path.
        let at = |depth: usize| format!("{}f.txt", "d/".repeat(depth)).into_bytes();
        let f = at(40);
        let s = tree_scenario(
            &[(b"AGENTS.md", RULES)],
            &[(&f, Some(TreeEnt::File(b"one\n")))],
        );
        let (reads, m) = reads_of(&s);
        assert_eq!(reads, 1, "only the root exists at base");
        assert_eq!(m.edges.len(), 1, "the root doc governs the new file");
    }

    /// Sets the total of scanned entries for this thread, and puts the constant
    /// back when it drops.
    struct Total;

    impl Total {
        fn set(n: usize) -> Total {
            DIR_ENTRIES_TOTAL.with(|c| c.set(n));
            Total
        }
    }

    impl Drop for Total {
        fn drop(&mut self) {
            DIR_ENTRIES_TOTAL.with(|c| c.set(MAX_DIR_ENTRIES_TOTAL));
        }
    }

    /// Ten directories `d00` to `d09`, each with an `AGENTS.md` and an `x.txt`,
    /// and `x.txt` changes in each. The root has ten entries, so a pass that
    /// reads everything scans 10 + 10 * 2 = 30 entries. Each `x.txt` has its own
    /// text, so no two directories share a tree object (a shared one is scanned
    /// once, F5).
    fn ten_directories() -> Scenario {
        let names: Vec<Vec<u8>> = (0..10)
            .flat_map(|i| {
                [
                    format!("d{i:02}/AGENTS.md").into_bytes(),
                    format!("d{i:02}/x.txt").into_bytes(),
                ]
            })
            .collect();
        let texts: Vec<(Vec<u8>, Vec<u8>)> = (0..10)
            .map(|i| {
                (
                    format!("one {i}\n").into_bytes(),
                    format!("one {i}\ntwo\n").into_bytes(),
                )
            })
            .collect();
        let base: Vec<(&[u8], TreeEnt)> = names
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let ent = if n.ends_with(b"AGENTS.md") {
                    RULES
                } else {
                    TreeEnt::File(&texts[k / 2].0)
                };
                (n.as_slice(), ent)
            })
            .collect();
        let head: Vec<(&[u8], Option<TreeEnt>)> = names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.ends_with(b"x.txt"))
            .map(|(k, n)| (n.as_slice(), Some(TreeEnt::File(&texts[k / 2].1))))
            .collect();
        tree_scenario(&base, &head)
    }

    /// The model of `s`, its tree reads, and the verifier's verdict.
    fn with_total(s: &Scenario) -> (usize, crate::Model) {
        let (reads, m) = reads_of(s);
        check_conservation(s.repo.path(), &m, &Options::default())
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
        (reads, m)
    }

    #[test]
    fn the_whole_budget_reads_every_directory_and_is_not_incomplete() {
        let s = ten_directories();
        let _total = Total::set(30);
        let (reads, m) = with_total(&s);
        assert_eq!(reads, 11, "the root and ten directories");
        assert_eq!(m.edges.len(), 10);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    #[test]
    fn a_spent_budget_stops_the_directories_that_come_after_it() {
        // The root costs 10 and `d00` 2, so 12 is the whole budget: `d01` to
        // `d09` are never read, their hunks get no edge from them, and the model
        // says `dir_entries`.
        let s = ten_directories();
        let _total = Total::set(12);
        let (reads, m) = with_total(&s);
        assert_eq!(reads, 2, "the root and d00 only");
        assert_eq!(m.edges.len(), 1);
        assert_eq!(m.hunks.len(), 10, "no hunk is dropped");
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
    }

    #[test]
    fn a_budget_that_ends_inside_a_directory_cuts_its_scan() {
        // 29: the last directory has one entry of budget, `AGENTS.md` comes
        // first in tree order, and the scan stops before `x.txt`.
        let s = ten_directories();
        let _total = Total::set(29);
        let (reads, m) = with_total(&s);
        assert_eq!(reads, 11);
        assert_eq!(m.edges.len(), 10);
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
    }

    /// The model of `many_directories(n)` and the tree reads it took.
    fn many(n: usize) -> (Scenario, Options, usize, crate::Model) {
        let s = review_testkit::with_timeout(
            std::time::Duration::from_secs(120),
            "build the directories",
            move || review_testkit::many_directories(n),
        );
        let opts = Options {
            max_hunks: n,
            ..Options::default()
        };
        TREE_READS.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts)
            .unwrap_or_else(|e| panic!("build_model: {e}"));
        let reads = TREE_READS.with(|c| c.get());
        (s, opts, reads, m)
    }

    #[test]
    fn ten_thousand_directories_read_each_once_and_the_model_passes_the_verifier() {
        // One file in each of 10,000 directories, all under one root doc. The
        // rules tree names one shared subtree, so each directory is a read of
        // the same object, which is scanned and read once: two tree reads, the
        // root and that tree. About 17 s in a debug build on an Apple M-series
        // laptop, with the verifier's two rebuilds.
        let n = 10_000;
        let (s, opts, reads, m) = many(n);
        assert_eq!(reads, 2, "the root, and the shared tree once");
        assert_eq!(m.hunks.len(), n);
        assert_eq!(m.edges.len(), n, "the root doc governs each hunk");
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
        check_conservation(s.repo.path(), &m, &opts)
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
    }

    #[test]
    fn thirty_thousand_directories_read_each_once_without_the_verifier() {
        // The same, three times as many and no verifier run, to see the cost of
        // the pass alone grow in line. 100,000 directories took about 60 s in a
        // debug build, over the 30 s this test may take, so the size is 30,000.
        let n = 30_000;
        let (_s, _opts, reads, m) = many(n);
        assert_eq!(reads, 2, "the root, and the shared tree once");
        assert_eq!(m.hunks.len(), n);
        assert_eq!(m.edges.len(), n);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    // F5, follow-up: when the budget runs out, the deepest directories are the
    // ones not read, whatever the order of the changed files.

    /// A doc at the root, one in `m` (depth 1) and one in `a/b/c/d/e` (depth 5).
    /// `a/b/c/d/e/x.txt` sorts before `m/x.txt`, so a pass that follows the order
    /// of the changed files reads the deep chain first.
    fn shallow_and_deep() -> Scenario {
        let file = TreeEnt::File(b"one\n");
        tree_scenario(
            &[
                (b"AGENTS.md", RULES),
                (b"m/AGENTS.md", RULES),
                (b"m/x.txt", file),
                (b"a/b/c/d/e/AGENTS.md", RULES),
                (b"a/b/c/d/e/x.txt", file),
            ],
            &[
                (b"m/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
                (b"a/b/c/d/e/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
            ],
        )
    }

    /// The docs that govern the hunk of the file at `path`, by path.
    fn docs_of(m: &crate::Model, path: &str) -> Vec<String> {
        let file = m
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some(path))
            .unwrap_or_else(|| panic!("no file {path}"));
        let ids: Vec<&str> = m
            .hunks
            .iter()
            .filter(|h| h.file == file)
            .map(|h| h.id.as_str())
            .collect();
        let mut docs: Vec<String> = m
            .edges
            .iter()
            .filter(|e| ids.contains(&e.to.as_str()))
            .map(|e| {
                let node = m.nodes.iter().find(|n| n.id == e.from).expect("a node");
                node.path.clone()
            })
            .collect();
        docs.sort();
        docs
    }

    #[test]
    fn a_budget_for_two_levels_keeps_the_root_and_depth_one_and_drops_depth_five() {
        // The root has 3 entries, `m` 2 and `a` 1: 6 covers the root and the
        // first level. Depth 5 is not read, though its file is listed first.
        let s = shallow_and_deep();
        let _total = Total::set(6);
        let (_, m) = with_total(&s);
        assert_eq!(docs_of(&m, "m/x.txt"), ["AGENTS.md", "m/AGENTS.md"]);
        assert_eq!(docs_of(&m, "a/b/c/d/e/x.txt"), ["AGENTS.md"]);
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
    }

    /// The edges (from, to), the node ids and `incomplete` of the pass run on
    /// these files and hunks of the model of `s`.
    type Run = (Vec<(String, String)>, Vec<String>, Vec<&'static str>);

    fn run_governs(s: &Scenario, files: &[ModelFile], hunks: &[ModelHunk]) -> Run {
        let repo = Repo::open(s.repo.path()).expect("open");
        let rules = gix::ObjectId::from_hex(s.base.as_bytes()).expect("a commit id");
        let paths: Vec<super::FilePaths> = files
            .iter()
            .map(|f| {
                (
                    f.old_path.as_deref().map(str::as_bytes),
                    f.new_path.as_deref().map(str::as_bytes),
                )
            })
            .collect();
        let ok = vec![true; files.len()];
        let g = super::governs(&repo, rules, RuleSet::builtin(), &paths, files, hunks, &ok)
            .unwrap_or_else(|e| panic!("governs: {e}"));
        let mut edges: Vec<(String, String)> = g
            .edges
            .iter()
            .map(|e| (e.from.clone(), e.to.clone()))
            .collect();
        edges.sort();
        let mut nodes: Vec<String> = g.nodes.iter().map(|n| n.id.clone()).collect();
        nodes.sort();
        (edges, nodes, g.incomplete)
    }

    /// The pass on the files and hunks of `m` as they are, and reversed.
    fn forward_and_reversed(s: &Scenario, m: &crate::Model) -> (Run, Run) {
        let last = m.files.len() - 1;
        let files: Vec<ModelFile> = m.files.iter().rev().cloned().collect();
        let hunks: Vec<ModelHunk> = m
            .hunks
            .iter()
            .rev()
            .map(|h| ModelHunk {
                file: last - h.file,
                ..h.clone()
            })
            .collect();
        (
            run_governs(s, &m.files, &m.hunks),
            run_governs(s, &files, &hunks),
        )
    }

    #[test]
    fn the_pass_does_not_depend_on_the_order_of_the_changed_files() {
        // The pass is run on the files and hunks of the model as they are and
        // reversed, with the budget that cuts the deep chain: the same edges
        // and nodes come out.
        let s = shallow_and_deep();
        let _total = Total::set(6);
        let (_, m) = with_total(&s);
        let (forward, reversed) = forward_and_reversed(&s, &m);
        assert_eq!(reversed, forward);
        assert_eq!(forward.0.len(), 3, "the root doc twice and the doc of m");
    }

    #[test]
    fn a_budget_that_ends_between_siblings_reads_the_one_that_sorts_first() {
        // G2: `a` and `b` are both at depth 1 with a doc each, and their trees
        // differ. The root costs 2 and `a` 2, so 4 pays for the root and one
        // sibling. The one read is `a` (the first by name), whichever of the two
        // files is listed first.
        let s = tree_scenario(
            &[
                (b"a/AGENTS.md", RULES),
                (b"a/x.txt", TreeEnt::File(b"one a\n")),
                (b"b/AGENTS.md", RULES),
                (b"b/x.txt", TreeEnt::File(b"one b\n")),
            ],
            &[
                (b"a/x.txt", Some(TreeEnt::File(b"one a\ntwo\n"))),
                (b"b/x.txt", Some(TreeEnt::File(b"one b\ntwo\n"))),
            ],
        );
        let _total = Total::set(4);
        let (_, m) = with_total(&s);
        assert_eq!(docs_of(&m, "a/x.txt"), ["a/AGENTS.md"]);
        assert!(docs_of(&m, "b/x.txt").is_empty());
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
        let (forward, reversed) = forward_and_reversed(&s, &m);
        assert_eq!(reversed, forward);
        assert_eq!(forward.0.len(), 1);
    }

    // F5, follow-up: a tree object that several directories name is scanned,
    // read and charged once.

    fn shared_model(n: usize, shared: Shared) -> (usize, crate::Model, Scenario) {
        rules_model(shared_rules(n, shared))
    }

    /// The model of `s` with the explicit rules commit, the tree reads it took,
    /// and the verifier's verdict (it rebuilds with the same code).
    fn rules_model((s, rules): (Scenario, String)) -> (usize, crate::Model, Scenario) {
        TREE_READS.with(|c| c.set(0));
        let m = build_model(
            s.repo.path(),
            &s.base,
            &s.head,
            Some(&rules),
            &Options::default(),
        )
        .unwrap_or_else(|e| panic!("build_model: {e}"));
        let reads = TREE_READS.with(|c| c.get());
        check_conservation(s.repo.path(), &m, &Options::default())
            .unwrap_or_else(|e| panic!("check_conservation: {e}"));
        (reads, m, s)
    }

    #[test]
    fn a_thousand_directories_that_share_one_wide_tree_cost_one_scan() {
        // The shared tree has 65,537 entries, one past the cap, so the scan is
        // cut, and `AGENTS.md` (the first entry) is found for every directory.
        // 1,000 scans would cost 65 million entries, past the total.
        let (reads, m, _s) = shared_model(1_000, Shared::Wide(65_537));
        assert_eq!(reads, 2, "the root, and the shared tree once");
        assert_eq!(m.hunks.len(), 1_000);
        assert_eq!(m.edges.len(), 1_000, "each directory has its doc");
        assert_eq!(m.nodes.len(), 1_000, "one doc node for each path");
        let paths: std::collections::BTreeSet<&str> =
            m.nodes.iter().map(|n| n.path.as_str()).collect();
        assert_eq!(paths.len(), 1_000);
        assert!(paths.contains("d000/AGENTS.md") && paths.contains("d999/AGENTS.md"));
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
    }

    #[test]
    fn a_shared_tree_that_does_not_decode_is_read_once_and_says_bad_object() {
        let (reads, m, _s) = shared_model(50, Shared::Garbage);
        assert_eq!(reads, 2, "the root, and the shared tree once");
        assert_eq!(m.hunks.len(), 50);
        assert!(m.edges.is_empty());
        assert_eq!(m.graph.incomplete, vec!["bad_object".to_owned()]);
    }

    #[test]
    fn a_tree_that_appears_at_two_depths_is_read_and_charged_once() {
        // `a` (depth 1) and `b/c/d` (depth 3) hold the same two files, so they
        // are one tree object. The cost is the root (2 entries), that tree
        // (2), `b` (1) and `b/c` (1): 6. A pass that dedups per level scans the
        // tree twice, reads 5 trees, and has no budget left for `b/c/d`.
        let file = TreeEnt::File(b"one\n");
        let s = tree_scenario(
            &[
                (b"a/AGENTS.md", RULES),
                (b"a/x.txt", file),
                (b"b/c/d/AGENTS.md", RULES),
                (b"b/c/d/x.txt", file),
            ],
            &[
                (b"a/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
                (b"b/c/d/x.txt", Some(TreeEnt::File(b"one\ntwo\n"))),
            ],
        );
        let _total = Total::set(6);
        let (reads, m) = with_total(&s);
        assert_eq!(reads, 4, "the root, a, b and b/c; b/c/d is a cached tree");
        assert_eq!(docs_of(&m, "a/x.txt"), ["a/AGENTS.md"]);
        assert_eq!(docs_of(&m, "b/c/d/x.txt"), ["b/c/d/AGENTS.md"]);
        assert!(m.graph.incomplete.is_empty(), "{:?}", m.graph.incomplete);
    }

    // G1: a tree object is bounded by its size, from the header, before it is
    // loaded, and every load spends budget even if it decodes nothing.

    #[test]
    fn a_tree_object_over_the_size_cap_is_not_loaded_and_says_dir_entries() {
        // 17 MiB of zero bytes, past `MAX_TREE_BYTES` (16 MiB). Three
        // directories name it. It is never loaded, so only the root is read,
        // and the directory is cut: no entries, `dir_entries`, no `bad_object`.
        let (reads, m, _s) = shared_model(3, Shared::Zeros(17 * 1024 * 1024));
        assert_eq!(reads, 1, "the root only");
        assert_eq!(m.hunks.len(), 3);
        assert!(m.edges.is_empty());
        assert_eq!(m.graph.incomplete, vec!["dir_entries".to_owned()]);
    }

    #[test]
    fn a_hundred_distinct_trees_that_fail_at_once_spend_the_budget() {
        // Each tree fails at its first entry and visits nothing, but a load costs
        // at least 1. The root costs 100, so 150 pays for 50 loads: the other 50
        // directories are not read.
        let _total = Total::set(150);
        let (reads, m, _s) = rules_model(distinct_garbage_rules(100));
        assert_eq!(reads, 1 + 50, "the root and 50 garbage trees");
        assert_eq!(m.hunks.len(), 100);
        assert_eq!(
            m.graph.incomplete,
            vec!["bad_object".to_owned(), "dir_entries".to_owned()]
        );
    }
}
