//! `uses` edges inside changed files (R78, ADR 0025).
//!
//! The stage reads the head side of each changed file, from the identifier
//! index that the one walk of the parse already built (R75). It is a pure
//! function of that index, the changed symbols and the options.
//!
//! The pieces, so that the unchanged-file scan (R79, Task 33) adds more
//! definitions and more occurrences without changing a type:
//!
//! * `Names`: the sorted names of the changed symbols (N). A lookup is a
//!   first-byte and length filter and then a binary search over the bytes.
//!   There is no hash set: the order is deterministic and a crafted name cannot
//!   flood it.
//! * `Targets`: the changed symbols by name, in id order, with the first
//!   candidates for each position already picked.
//! * `Catalog`: how many definitions of each name and kind the files read hold,
//!   for the `approximate` test. A caller adds the definitions of a file with
//!   `Catalog::add_file`, so the scan of unchanged files adds its own.
//! * `UseFile`: one file whose identifiers are read. `file` is `Some` for a
//!   changed file, whose lines the evidence points to, and `None` for an
//!   unchanged one.
//! * `uses_in_symbols`: the edges, the affected symbols they need and the
//!   `graph.incomplete` codes of the stage.
//! * `cap_edges`: the one function that applies the bounds of R78 to a list of
//!   edges, for the engine and the tests.
//!
//! Work. Each distinct `Symbols` (paths that hold one pair of blobs share it) is
//! grouped once: its occurrences are sorted into groups of (enclosing
//! definition, name, class, position) with a count and the first 32 sites. A
//! path then visits groups, not occurrences, and the work of a model (a group
//! costs its candidates) is bounded by `MAX_USES_VISITS`. The enclosing definition of an occurrence was
//! found by the walk's stack of open definitions (R75): there is no parent call
//! here and no search.
//!
//! What stays small. A definition keeps at most 64 edges out of it (the
//! candidates of one definition are sorted and cut before the next is read), the
//! stage stops at the room that the total cap leaves, and only then does
//! `cap_edges` apply the bound on the edges into a node. The cut of the total is
//! therefore a prefix in file order, as the cut of `defines` is.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use super::changed::{Changes, FileChanged};
use super::governs::FilePaths;
use super::graph::{
    DocState, Edge, EdgeKind, Node, NodeKind, Provenance, Span, SpanSide, SymbolFields,
    SymbolGraph, hex, ordinals, symbol_edge_cap, symbol_id, symbol_node_cap,
};
use super::language::Language;
use super::symbols::{Class, MAX_NAME_BYTES, NO_ENCLOSING, Pos, SymKind, Symbols};
use super::unchanged::{Meters, ScanScope, scan_unchanged};
use super::whitespace::line_starts;
use crate::repo::Repo;
use crate::{Options, escape_text};

#[cfg(test)]
thread_local! {
    /// How many groupings of a `Symbols` the stage has made on this thread: a
    /// test reads it to see that a model with no changed name does none.
    pub(crate) static HITS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most affected definitions the stage held at once on this thread.
    pub(crate) static AFFECTED_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The visit bound a test runs the stage with, in place of `MAX_USES_VISITS`.
    pub(crate) static USES_VISITS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MAX_USES_VISITS) };
}

fn visit_cap() -> usize {
    #[cfg(test)]
    return USES_VISITS.with(|c| c.get());
    #[cfg(not(test))]
    MAX_USES_VISITS
}

/// The most changed symbols one use may point at (R78).
pub(crate) const MAX_CANDIDATES_PER_USE: usize = 16;

/// The most `uses` edges one node has, in each direction (R78). `defines` is not
/// bounded by it (a hunk that adds 100 functions has 100 edges).
pub(crate) const MAX_EDGES_PER_NODE_DIR: usize = 64;

/// The most use sites an edge shows as evidence (R78). `evidence_total` is exact.
pub(crate) const MAX_EVIDENCE_SITES: usize = 32;

/// The most work of all files that one model does (R78), counted in groups and
/// candidates: a group is the uses of one name inside one definition and costs
/// its candidates, at least one. Paths that hold one pair of blobs share their
/// groups but each path visits them, so 5,000 paths of a 250,000-use pair would
/// visit a billion without it. Equal to `Options::max_index_records`, so one pass
/// over a full index of single-candidate groups fits. Past it the stage stops and
/// says `uses_edges`.
pub(crate) const MAX_USES_VISITS: usize = 2_000_000;

/// How many targets of a name and position are kept for the candidates of a
/// use: the 16 that may be used, one that is the use's own definition, and one
/// more to know that a 17th exists.
const FIT_KEPT: usize = MAX_CANDIDATES_PER_USE + 2;

/// A changed symbol that has a node: what a use can point at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub name: Vec<u8>,
    pub kind: SymKind,
    pub id: String,
}

/// The sorted names of the changed symbols, N (R78).
#[derive(Debug, Default)]
pub(crate) struct Names {
    sorted: Vec<Box<[u8]>>,
    /// A bit for each first byte of a name.
    first: [u64; 4],
    /// A bit for each length of a name, 0 to `MAX_NAME_BYTES`.
    lens: [u64; 5],
    /// The names with a byte of 0x80 or more, sorted: the prefilter of the
    /// unchanged-file scan searches them as bytes (R79).
    wide: Vec<Box<[u8]>>,
    /// A bit for each first byte of a name in `wide`.
    wide_first: [u64; 4],
}

fn bit(set: &[u64], i: usize) -> bool {
    set.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 == 1)
}

fn set_bit(set: &mut [u64], i: usize) {
    if let Some(w) = set.get_mut(i / 64) {
        *w |= 1 << (i % 64);
    }
}

impl Names {
    /// The names, sorted and without repeats. A name that is empty or over
    /// `MAX_NAME_BYTES` is dropped: no record can carry it.
    pub(crate) fn new<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Names {
        let mut sorted: Vec<Box<[u8]>> = names
            .into_iter()
            .filter(|n| !n.is_empty() && n.len() <= MAX_NAME_BYTES)
            .map(Box::from)
            .collect();
        sorted.sort_unstable();
        sorted.dedup();
        let mut out = Names {
            sorted,
            ..Names::default()
        };
        for n in &out.sorted {
            if let Some(&b) = n.first() {
                set_bit(&mut out.first, usize::from(b));
                if !n.is_ascii() {
                    set_bit(&mut out.wide_first, usize::from(b));
                }
            }
            set_bit(&mut out.lens, n.len());
        }
        // `sorted` is in byte order, so the names taken from it are too.
        out.wide = out
            .sorted
            .iter()
            .filter(|n| !n.is_ascii())
            .cloned()
            .collect();
        out
    }

    /// The names with a non-ASCII byte, sorted.
    pub(crate) fn wide(&self) -> &[Box<[u8]>] {
        &self.wide
    }

    /// Whether a name of `wide` starts with byte `b`.
    pub(crate) fn wide_starts_with(&self, b: u8) -> bool {
        bit(&self.wide_first, usize::from(b))
    }

    pub(crate) fn len(&self) -> usize {
        self.sorted.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sorted.is_empty()
    }

    /// The bytes of name `i`.
    #[cfg(test)]
    pub(crate) fn get(&self, i: usize) -> Option<&[u8]> {
        self.sorted.get(i).map(|b| &**b)
    }

    /// The index of `name` in N. A first-byte and length table rejects most
    /// names before the binary search.
    pub(crate) fn lookup(&self, name: &[u8]) -> Option<usize> {
        let first = *name.first()?;
        if !bit(&self.first, usize::from(first)) || !bit(&self.lens, name.len()) {
            return None;
        }
        self.sorted.binary_search_by(|n| (**n).cmp(name)).ok()
    }
}

/// The changed symbols by name, each name's in id order (R78).
#[derive(Debug, Default)]
pub(crate) struct Targets {
    all: Vec<Target>,
    range: Vec<Range<u32>>,
    /// Per name and position, the first `FIT_KEPT` targets whose kind fits it,
    /// as indexes into `all`.
    fit: Vec<[Vec<u32>; Pos::COUNT]>,
    ids: HashSet<String>,
}

impl Targets {
    /// The targets of `items` whose name is in `names`, grouped by name, each
    /// group sorted by id.
    pub(crate) fn new(names: &Names, items: Vec<Target>) -> Targets {
        let mut by_name: Vec<Vec<Target>> = vec![Vec::new(); names.len()];
        for t in items {
            if let Some(list) = names.lookup(&t.name).and_then(|i| by_name.get_mut(i)) {
                list.push(t);
            }
        }
        let mut out = Targets::default();
        for mut list in by_name {
            list.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            let start = u32::try_from(out.all.len()).unwrap_or(u32::MAX);
            let mut fit: [Vec<u32>; Pos::COUNT] = Default::default();
            for (k, t) in list.iter().enumerate() {
                let at = start.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
                for (slot, pos) in fit.iter_mut().zip(Pos::ALL) {
                    if slot.len() < FIT_KEPT && pos.fits(t.kind) {
                        slot.push(at);
                    }
                }
            }
            out.ids.extend(list.iter().map(|t| t.id.clone()));
            out.all.extend(list);
            let end = u32::try_from(out.all.len()).unwrap_or(u32::MAX);
            out.range.push(start..end);
            out.fit.push(fit);
        }
        out
    }

    /// How many changed symbols have the name.
    pub(crate) fn count(&self, name: usize) -> usize {
        self.range
            .get(name)
            .map_or(0, |r| (r.end - r.start) as usize)
    }

    /// Whether a changed symbol with a node has this id.
    pub(crate) fn has_id(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn target(&self, at: u32) -> Option<&Target> {
        self.all.get(at as usize)
    }
}

/// How many definitions of each name and kind the files read hold (R78).
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    counts: Vec<[u32; KINDS]>,
}

/// How many `SymKind`s there are.
const KINDS: usize = 11;

/// Every kind, in the order of `SymKind as usize`.
const KIND_LIST: [SymKind; KINDS] = [
    SymKind::Function,
    SymKind::Struct,
    SymKind::Enum,
    SymKind::Union,
    SymKind::Trait,
    SymKind::Type,
    SymKind::Const,
    SymKind::Static,
    SymKind::Macro,
    SymKind::Module,
    SymKind::Class,
];

impl Catalog {
    pub(crate) fn new(names: &Names) -> Catalog {
        Catalog {
            counts: vec![[0; KINDS]; names.len()],
        }
    }

    /// The catalog of the definitions in `files`, each distinct `Symbols` once
    /// for all the paths that hold it.
    pub(crate) fn of(names: &Names, files: &[UseFile<'_>]) -> Catalog {
        let mut catalog = Catalog::new(names);
        // The files in first-seen order, and how many paths hold each: looked up
        // by address, never walked in the address's order.
        let mut slot: HashMap<*const Symbols, usize> = HashMap::new();
        let mut distinct: Vec<(&UseFile<'_>, u32)> = Vec::new();
        for f in files {
            match slot.get(&Rc::as_ptr(f.symbols)) {
                Some(&i) => distinct[i].1 = distinct[i].1.saturating_add(1),
                None => {
                    slot.insert(Rc::as_ptr(f.symbols), distinct.len());
                    distinct.push((f, 1));
                }
            }
        }
        for (f, times) in distinct {
            catalog.add_file(names, f.symbols, f.src, times);
        }
        catalog
    }

    /// Adds the definitions of one file, `times` over (paths that hold one pair
    /// of blobs hold the same definitions).
    pub(crate) fn add_file(&mut self, names: &Names, symbols: &Symbols, src: &[u8], times: u32) {
        for d in &symbols.defs {
            let Some(name) = src.get(d.name.start as usize..d.name.end as usize) else {
                continue;
            };
            if let Some(n) = names
                .lookup(name)
                .and_then(|i| self.counts.get_mut(i))
                .and_then(|row| row.get_mut(d.kind as usize))
            {
                *n = n.saturating_add(times);
            }
        }
    }

    /// How many definitions of the name have a kind that a use at `pos` can name.
    pub(crate) fn compatible(&self, name: usize, pos: Pos) -> u32 {
        let Some(row) = self.counts.get(name) else {
            return 0;
        };
        KIND_LIST
            .iter()
            .filter(|&&k| pos.fits(k))
            .fold(0u32, |sum, &k| {
                sum.saturating_add(row.get(k as usize).copied().unwrap_or(0))
            })
    }
}

/// One file whose identifiers are read.
pub(crate) struct UseFile<'a> {
    /// The path bytes of the node's `path`: the new path.
    pub path: &'a [u8],
    pub lang: Language,
    /// The index the file has in `files` when it is a changed file, so that the
    /// evidence can point into it; `None` for an unchanged file.
    pub file: Option<usize>,
    pub symbols: &'a Rc<Symbols>,
    /// The bytes the offsets of `symbols` index.
    pub src: &'a [u8],
    /// The changed symbols of the file: a definition in it is a changed symbol,
    /// never an affected one. `None` for an unchanged file.
    pub changed: Option<&'a Changes>,
}

/// An enclosing definition that is not a changed symbol: an `affected_symbol`
/// node once an edge uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AffectedDef {
    pub id: String,
    /// The path bytes, shared by every definition of one file.
    pub path: Rc<[u8]>,
    pub name: Vec<u8>,
    pub kind: SymKind,
    pub lang: Language,
    /// The 0-based first line and the line count of the definition.
    pub start: usize,
    pub len: usize,
}

/// What the stage found.
#[derive(Debug, Default)]
pub(crate) struct UsesOut {
    pub edges: Vec<Edge>,
    pub affected: Vec<AffectedDef>,
    pub incomplete: Vec<&'static str>,
}

/// The uses of one name inside one definition, of one class and position.
#[derive(Debug, Clone, Copy)]
struct Group {
    enclosing: u32,
    name: u32,
    class: Class,
    pos: Pos,
    /// How many sites, exact.
    total: u32,
    /// Where the first sites (at most `MAX_EVIDENCE_SITES`) start in `Hits::sites`.
    sites_at: u32,
    sites_len: u8,
}

/// The occurrences of the names of N in one `Symbols`, grouped.
#[derive(Debug, Default)]
struct Hits {
    /// Sorted by (enclosing definition, name, class, position).
    groups: Vec<Group>,
    /// The byte offsets of the first sites of each group, in order.
    sites: Vec<u32>,
}

impl Hits {
    fn build(names: &Names, symbols: &Symbols, src: &[u8]) -> Hits {
        #[cfg(test)]
        HITS_BUILT.with(|c| c.set(c.get() + 1));
        // (enclosing, name, class, position, start): sorted, so that a group is
        // a run and its sites come in order.
        let mut rows: Vec<(u32, u32, u8, u8, u32)> = Vec::new();
        for i in &symbols.idents {
            if i.enclosing == NO_ENCLOSING || i.class == Class::NoEdge {
                continue;
            }
            let end = (i.start as usize).saturating_add(usize::from(i.len));
            let Some(bytes) = src.get(i.start as usize..end) else {
                continue;
            };
            if let Some(name) = names.lookup(bytes).and_then(|n| u32::try_from(n).ok()) {
                rows.push((i.enclosing, name, i.class as u8, i.pos as u8, i.start));
            }
        }
        rows.sort_unstable();
        let mut out = Hits::default();
        let mut last: Option<(u32, u32, u8, u8)> = None;
        for &(enclosing, name, class, pos, start) in &rows {
            let key = (enclosing, name, class, pos);
            if last == Some(key)
                && let Some(g) = out.groups.last_mut()
            {
                g.total = g.total.saturating_add(1);
                if usize::from(g.sites_len) < MAX_EVIDENCE_SITES {
                    g.sites_len += 1;
                    out.sites.push(start);
                }
                continue;
            }
            let (Some(&class), Some(&pos)) = (
                [Class::NoEdge, Class::Member, Class::Path, Class::Other].get(usize::from(class)),
                Pos::ALL.get(usize::from(pos)),
            ) else {
                continue;
            };
            last = Some(key);
            out.groups.push(Group {
                enclosing,
                name,
                class,
                pos,
                total: 1,
                sites_at: u32::try_from(out.sites.len()).unwrap_or(u32::MAX),
                sites_len: 1,
            });
            out.sites.push(start);
        }
        out
    }

    fn sites_of(&self, g: &Group) -> &[u32] {
        let at = g.sites_at as usize;
        self.sites
            .get(at..at.saturating_add(usize::from(g.sites_len)))
            .unwrap_or_default()
    }
}

fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Approximate => 0,
        Provenance::Inferred => 1,
        Provenance::Deterministic => 2,
    }
}

/// Adds `more` to the sites of a pair, and keeps the first `MAX_EVIDENCE_SITES`
/// in order.
fn merge_sites(into: &mut Vec<u32>, more: &[u32]) {
    into.extend_from_slice(more);
    into.sort_unstable();
    into.truncate(MAX_EVIDENCE_SITES);
}

/// One edge out of one definition, before its evidence is built.
struct Pair {
    target: u32,
    prov: Provenance,
    total: usize,
    sites: Vec<u32>,
}

/// The state of one run of the stage.
struct Stage<'a> {
    targets: &'a Targets,
    catalog: &'a Catalog,
    room: usize,
    visits: usize,
    out: UsesOut,
    flags: BTreeSet<&'static str>,
    /// By id. At most `symbol_node_cap()`: past it a definition is not admitted.
    affected: BTreeMap<String, AffectedDef>,
    /// The path of the file being read, shared by its affected definitions: the
    /// address of the `UseFile` it belongs to, and the copy.
    path: Option<(usize, Rc<[u8]>)>,
    hits: HashMap<*const Symbols, Rc<Hits>>,
    ords: HashMap<*const Symbols, Rc<Vec<u32>>>,
    lines: HashMap<*const Symbols, Rc<Vec<u32>>>,
}

impl Stage<'_> {
    /// Reads one definition's groups. Returns `false` when the stage must stop.
    fn definition(&mut self, file: &UseFile<'_>, hits: &Hits, run: &[Group]) -> bool {
        let Some(first) = run.first() else {
            return true;
        };
        let Some(def) = file.symbols.defs.get(first.enclosing as usize) else {
            return true;
        };
        let Some(name) = file.src.get(def.name.start as usize..def.name.end as usize) else {
            return true;
        };
        // The candidates of each group: the changed symbols of its name that its
        // position can name, but not this definition itself (recursion).
        let mut from_id: Option<String> = None;
        let mut cands: Vec<(u32, Provenance, usize)> = Vec::new();
        for (gi, g) in run.iter().enumerate() {
            // A group costs its candidates, at least one: a group with 16 makes
            // 16 pairs and a sort. The first is charged here, the others below.
            self.visits = self.visits.saturating_add(1);
            if self.visits > visit_cap() {
                self.flags.insert("uses_edges");
                return false;
            }
            let Some(fit) = self
                .targets
                .fit
                .get(g.name as usize)
                .and_then(|f| f.get(g.pos as usize))
                .filter(|f| !f.is_empty())
            else {
                continue;
            };
            let from = from_id.get_or_insert_with(|| {
                let ords = self
                    .ords
                    .entry(Rc::as_ptr(file.symbols))
                    .or_insert_with(|| Rc::new(ordinals(file.symbols, file.src)));
                symbol_id(
                    file.lang,
                    SpanSide::New,
                    file.path,
                    def.kind,
                    name,
                    ords.get(first.enclosing as usize).copied().unwrap_or(0),
                )
            });
            let approximate = g.class == Class::Path
                && self.targets.count(g.name as usize) == 1
                && self.catalog.compatible(g.name as usize, g.pos) == 1;
            let prov = if approximate {
                Provenance::Approximate
            } else {
                Provenance::Inferred
            };
            let mut taken = 0;
            for &t in fit {
                let Some(target) = self.targets.target(t) else {
                    continue;
                };
                if target.id == *from {
                    continue;
                }
                if taken == MAX_CANDIDATES_PER_USE {
                    self.flags.insert("uses_candidates");
                    break;
                }
                taken += 1;
                if taken > 1 {
                    self.visits = self.visits.saturating_add(1);
                }
                cands.push((t, prov, gi));
            }
        }
        if self.visits > visit_cap() {
            self.flags.insert("uses_edges");
            return false;
        }
        let Some(from_id) = from_id.filter(|_| !cands.is_empty()) else {
            return true;
        };
        // A changed symbol that has no node (a cap cut it) cannot start an edge,
        // and must not become an affected one under the same id.
        let changed = file
            .changed
            .is_some_and(|c| c.new_side_has(first.enclosing));
        if changed && !self.targets.has_id(&from_id) {
            return true;
        }
        // One pair for each target: the best provenance, every site.
        cands.sort_unstable_by_key(|&(t, p, _)| (t, rank(p)));
        let mut pairs: Vec<Pair> = Vec::new();
        for &(t, prov, gi) in &cands {
            let g = &run[gi];
            let sites = hits.sites_of(g);
            match pairs.last_mut() {
                Some(p) if p.target == t => {
                    p.total = p.total.saturating_add(g.total as usize);
                    merge_sites(&mut p.sites, sites);
                }
                _ => pairs.push(Pair {
                    target: t,
                    prov,
                    total: g.total as usize,
                    sites: sites.to_vec(),
                }),
            }
        }
        for p in &mut pairs {
            p.sites.sort_unstable();
            p.sites.truncate(MAX_EVIDENCE_SITES);
        }
        // At most 64 out of one node: approximate first, then the target's id.
        let targets = self.targets;
        pairs.sort_unstable_by(|a, b| {
            let id = |p: &Pair| targets.target(p.target).map(|t| &t.id);
            (rank(a.prov), id(a)).cmp(&(rank(b.prov), id(b)))
        });
        if pairs.len() > MAX_EDGES_PER_NODE_DIR {
            pairs.truncate(MAX_EDGES_PER_NODE_DIR);
            self.flags.insert("uses_edges_per_node");
        }
        // The room the total leaves.
        let left = self.room.saturating_sub(self.out.edges.len());
        let mut more = true;
        if pairs.len() > left {
            pairs.truncate(left);
            self.flags.insert("uses_edges");
            more = false;
        }
        if pairs.is_empty() {
            return more;
        }
        // An enclosing definition that is not a changed symbol is an affected
        // one, and at most `symbol_node_cap()` are admitted, the first in file
        // order. One that is not has no node, so its edges are not made.
        if !changed && !self.affected.contains_key(&from_id) {
            if self.affected.len() >= symbol_node_cap() {
                self.flags.insert("symbols_nodes");
                return more;
            }
            let at = file as *const UseFile<'_> as usize;
            let path = match &self.path {
                Some((a, p)) if *a == at => Rc::clone(p),
                _ => {
                    let p: Rc<[u8]> = Rc::from(file.path);
                    self.path = Some((at, Rc::clone(&p)));
                    p
                }
            };
            self.affected.insert(
                from_id.clone(),
                AffectedDef {
                    id: from_id.clone(),
                    path,
                    name: name.to_vec(),
                    kind: def.kind,
                    lang: file.lang,
                    start: def.first_row as usize,
                    len: (def.last_row as usize)
                        .saturating_sub(def.first_row as usize)
                        .saturating_add(1),
                },
            );
            #[cfg(test)]
            AFFECTED_PEAK.with(|c| c.set(c.get().max(self.affected.len())));
        }
        let starts = file.file.map(|_| {
            Rc::clone(
                self.lines
                    .entry(Rc::as_ptr(file.symbols))
                    .or_insert_with(|| Rc::new(line_starts(file.src))),
            )
        });
        for p in pairs {
            let Some(target) = self.targets.target(p.target) else {
                continue;
            };
            let evidence: Vec<Span> = match (file.file, &starts) {
                (Some(file), Some(starts)) => p
                    .sites
                    .iter()
                    .map(|&at| Span {
                        file,
                        side: SpanSide::New,
                        start: starts.partition_point(|&s| s <= at).saturating_sub(1),
                        len: 1,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            self.out.edges.extend(Edge::new(
                EdgeKind::Uses,
                from_id.clone(),
                target.id.clone(),
                p.prov,
                evidence,
                p.total,
                None,
            ));
        }
        more
    }
}

/// The edges of `uses` from the definitions of `files` to the changed symbols,
/// at most `room` of them before `cap_edges` (R78). With no name the answer is
/// empty and nothing is read.
pub(crate) fn uses_in_symbols(
    names: &Names,
    targets: &Targets,
    catalog: &Catalog,
    files: &[UseFile<'_>],
    room: usize,
) -> UsesOut {
    if names.is_empty() {
        return UsesOut::default();
    }
    let mut stage = Stage {
        targets,
        catalog,
        room,
        visits: 0,
        out: UsesOut::default(),
        flags: BTreeSet::new(),
        affected: BTreeMap::new(),
        path: None,
        hits: HashMap::new(),
        ords: HashMap::new(),
        lines: HashMap::new(),
    };
    'files: for file in files {
        let key = Rc::as_ptr(file.symbols);
        let hits = Rc::clone(
            stage
                .hits
                .entry(key)
                .or_insert_with(|| Rc::new(Hits::build(names, file.symbols, file.src))),
        );
        let mut i = 0;
        while i < hits.groups.len() {
            let enclosing = hits.groups[i].enclosing;
            let len = hits.groups[i..]
                .iter()
                .take_while(|g| g.enclosing == enclosing)
                .count();
            if !stage.definition(file, &hits, &hits.groups[i..i + len]) {
                break 'files;
            }
            i += len;
        }
    }
    let Stage {
        out,
        mut flags,
        affected,
        room,
        ..
    } = stage;
    let (edges, per_node, total) = cap_edges(out.edges, room);
    if per_node {
        flags.insert("uses_edges_per_node");
    }
    if total {
        flags.insert("uses_edges");
    }
    // An affected symbol is a node only if an edge that was kept uses it.
    let used: HashSet<&str> = edges.iter().map(|e| e.from.as_str()).collect();
    let affected: Vec<AffectedDef> = affected
        .into_values()
        .filter(|a| used.contains(a.id.as_str()))
        .collect();
    UsesOut {
        edges,
        affected,
        incomplete: flags.into_iter().collect(),
    }
}

/// Applies the bounds of R78 to `edges`: at most 64 for each node and
/// direction, kept in order `approximate` before `inferred` and then by the
/// other endpoint's id, and at most `total` in all, kept in order `approximate`
/// before `inferred`, then by `from`, then by `to`. Returns the edges sorted,
/// whether a node bound dropped one, and whether the total did.
pub(crate) fn cap_edges(mut edges: Vec<Edge>, total: usize) -> (Vec<Edge>, bool, bool) {
    let mut per_node = false;
    // Out of a node: by (from, provenance, to). Then into a node, by (to,
    // provenance, from). Each is a run of equal ends, cut after the 64th.
    edges.sort_unstable_by(|a, b| {
        (&a.from, rank(a.provenance), &a.to).cmp(&(&b.from, rank(b.provenance), &b.to))
    });
    per_node |= keep_first_of_each(&mut edges, |e| e.from.as_str());
    edges.sort_unstable_by(|a, b| {
        (&a.to, rank(a.provenance), &a.from).cmp(&(&b.to, rank(b.provenance), &b.from))
    });
    per_node |= keep_first_of_each(&mut edges, |e| e.to.as_str());
    let over = edges.len() > total;
    if over {
        edges.sort_unstable_by(|a, b| {
            (rank(a.provenance), &a.from, &a.to).cmp(&(rank(b.provenance), &b.from, &b.to))
        });
        edges.truncate(total);
    }
    edges.sort_unstable();
    (edges, per_node, over)
}

/// Keeps the first `MAX_EDGES_PER_NODE_DIR` of each run of edges with the same
/// end, in a list that is sorted by that end. Returns whether one was dropped.
fn keep_first_of_each(edges: &mut Vec<Edge>, end: fn(&Edge) -> &str) -> bool {
    let mut keep = Vec::with_capacity(edges.len());
    let (mut run_start, mut dropped) = (0usize, false);
    for (i, e) in edges.iter().enumerate() {
        if i > 0 && edges.get(i - 1).is_some_and(|p| end(p) != end(e)) {
            run_start = i;
        }
        let kept = i - run_start < MAX_EDGES_PER_NODE_DIR;
        dropped |= !kept;
        keep.push(kept);
    }
    let mut it = keep.into_iter();
    edges.retain(|_| it.next().unwrap_or(true));
    dropped
}

/// What the scan of the unchanged files reads from (R79): the repository, the
/// head commit, the options and the counters of the model.
pub(crate) struct ScanInput<'a, 'm> {
    pub repo: &'a Repo,
    pub head: gix::ObjectId,
    pub opts: &'a Options,
    pub scope: ScanScope<'a>,
    pub meters: Meters<'m>,
}

/// Adds the `uses` edges and the affected nodes to `graph`, the changed symbols
/// and their `defines` edges (R78). Returns at once when no symbol changed.
/// The files are the head side of each changed file and then the unchanged files
/// of their directories (R79), whose uses have no evidence span.
pub(crate) fn add_uses(
    graph: &mut SymbolGraph,
    changed: &[FileChanged],
    paths: &[FilePaths],
    scan: &mut ScanInput<'_, '_>,
) {
    if graph.targets.is_empty() {
        return;
    }
    // The index of a pair was cut at the record cap: some use may be unseen.
    if changed.iter().any(|fc| fc.idents_cut) {
        graph.incomplete.push("uses_records");
    }
    let items = std::mem::take(&mut graph.targets);
    let names = Names::new(items.iter().map(|t| t.name.as_slice()));
    let targets = Targets::new(&names, items);
    let scanned = scan_unchanged(
        scan.repo,
        scan.head,
        paths,
        &scan.scope,
        &names,
        scan.opts,
        &mut scan.meters,
    );
    let mut files: Vec<UseFile<'_>> = changed
        .iter()
        .filter_map(|fc| {
            let (_, new_path) = paths.get(fc.file as usize)?;
            Some(UseFile {
                path: (*new_path)?,
                lang: fc.lang,
                file: Some(fc.file as usize),
                symbols: fc.new_symbols.as_ref()?,
                src: fc.new_src.as_slice(),
                changed: Some(&*fc.changes),
            })
        })
        .collect();
    files.extend(scanned.files.iter().map(|f| UseFile {
        path: f.path.as_slice(),
        lang: f.lang,
        file: None,
        symbols: &f.symbols,
        src: f.src.as_slice(),
        changed: None,
    }));
    let catalog = Catalog::of(&names, &files);
    let room = symbol_edge_cap().saturating_sub(graph.edges.len());
    let found = uses_in_symbols(&names, &targets, &catalog, &files, room);
    graph.edges.extend(found.edges);
    graph.nodes.extend(found.affected.into_iter().map(|a| Node {
        kind: NodeKind::AffectedSymbol,
        id: a.id,
        path: escape_text(&a.path),
        path_bytes_hex: hex(&a.path),
        state: DocState::Unchanged,
        symbol: Some(SymbolFields {
            name: escape_text(&a.name),
            name_bytes_hex: hex(&a.name),
            symbol_kind: a.kind,
            lang: a.lang,
            side: SpanSide::New,
            start: a.start,
            len: a.len,
        }),
        clause: None,
    }));
    graph.incomplete.extend(found.incomplete);
    graph.incomplete.extend(scanned.incomplete);
    graph.reads = scanned.reads;
    graph.incomplete.sort_unstable();
    graph.incomplete.dedup();
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use review_testkit::{RepoBuilder, Scenario, with_timeout};

    use super::*;
    use crate::model::facts::walk_cap;
    use crate::model::graph::{EdgeKind, Provenance, SYMBOL_EDGES, SYMBOL_NODES, symbol_id};
    use crate::parse::{Limits, Parsers, Verdict};
    use crate::{Options, build_model, check_conservation};

    fn names_of(list: &[&str]) -> Names {
        Names::new(list.iter().map(|s| s.as_bytes()))
    }

    #[test]
    fn names_are_sorted_without_repeats_and_empty_or_long_ones_are_dropped() {
        let long = "n".repeat(257);
        let at = "m".repeat(256);
        let n = names_of(&["b", "a", "b", "", &long, &at, "ab"]);
        let got: Vec<&[u8]> = (0..n.len()).map(|i| n.get(i).expect("a name")).collect();
        let want: Vec<&[u8]> = vec![b"a", b"ab", b"b", at.as_bytes()];
        assert_eq!(got, want);
        assert!(names_of(&[]).is_empty());
        assert!(names_of(&["", &long]).is_empty());
    }

    /// `lookup` agrees with a plain search on every string of a small alphabet,
    /// so the prefilter table never loses a name.
    #[test]
    fn lookup_finds_exactly_the_names() {
        let set = ["a", "ab", "b", "\u{e9}", "bab", "\u{e9}a"];
        let n = names_of(&set);
        let alphabet: [&[u8]; 5] = [b"a", b"b", b"\xc3", b"\xa9", b""];
        let mut all: Vec<Vec<u8>> = vec![Vec::new()];
        for _ in 0..3 {
            let next: Vec<Vec<u8>> = all
                .iter()
                .flat_map(|w| alphabet.iter().map(move |c| [w.as_slice(), c].concat()))
                .collect();
            all.extend(next);
        }
        for w in all {
            let found = n.lookup(&w);
            let expect = set.iter().any(|s| s.as_bytes() == w.as_slice());
            assert_eq!(found.is_some(), expect, "{w:?}");
            if let Some(i) = found {
                assert_eq!(n.get(i), Some(w.as_slice()));
            }
        }
        // 256 bytes is the longest, and 257 is no name.
        let at = "m".repeat(256);
        let n = names_of(&[&at]);
        assert_eq!(n.lookup(at.as_bytes()), Some(0));
        assert_eq!(n.lookup("m".repeat(257).as_bytes()), None);
    }

    /// 10,000 names of one length and one first byte, so the prefilter lets every
    /// query through: only the search itself keeps 500,000 lookups quick. A
    /// linear scan makes this 5 billion comparisons.
    #[test]
    fn a_lookup_is_a_binary_search_even_for_10000_names() {
        // Measured: 0.3 s in a debug build; a scan takes minutes.
        let got = with_timeout(Duration::from_secs(30), "10,000 names", || {
            let owned: Vec<String> = (0..10_000).map(|i| format!("a{i:04}b")).collect();
            let n = Names::new(owned.iter().map(|s| s.as_bytes()));
            let mut hits = 0usize;
            for round in 0..50 {
                for i in 0..10_000 {
                    let miss = format!("a{i:04}c");
                    assert!(n.lookup(miss.as_bytes()).is_none());
                    let hit = format!("a{:04}b", (i + round) % 10_000);
                    hits += usize::from(n.lookup(hit.as_bytes()).is_some());
                }
            }
            hits
        });
        assert_eq!(got, 500_000);
    }

    fn parse(lang: Language, src: &str) -> Rc<Symbols> {
        let (verdict, _, got) =
            Parsers::new().parse_with(lang, src.as_bytes(), Limits::DEFAULT, |t| {
                crate::model::symbols::collect(
                    lang,
                    t,
                    src.as_bytes(),
                    walk_cap(src.len()),
                    usize::MAX,
                )
            });
        assert_eq!(verdict, Verdict::Clean);
        Rc::new(got.flatten().expect("symbols").0)
    }

    #[test]
    fn the_catalog_counts_definitions_by_name_and_kind_for_each_position() {
        let src = "fn tgt() {}\nstruct tgt;\nmod m {\n    fn tgt() {}\n}\nmacro_rules! tgt { () => {} }\nfn other() {}\n";
        let n = names_of(&["tgt", "zzz"]);
        let sym = parse(Language::Rust, src);
        let mut c = Catalog::new(&n);
        c.add_file(&n, &sym, src.as_bytes(), 3);
        let tgt = n.lookup(b"tgt").expect("tgt");
        let zzz = n.lookup(b"zzz").expect("zzz");
        // 2 functions, 1 struct and 1 macro, three times over.
        assert_eq!(c.counts[tgt][SymKind::Function as usize], 6);
        assert_eq!(c.counts[tgt][SymKind::Struct as usize], 3);
        assert_eq!(c.counts[tgt][SymKind::Macro as usize], 3);
        assert_eq!(c.compatible(tgt, Pos::Call), 6);
        assert_eq!(c.compatible(tgt, Pos::Type), 3);
        assert_eq!(c.compatible(tgt, Pos::Macro), 3);
        assert_eq!(c.compatible(tgt, Pos::Mention), 12);
        assert_eq!(c.compatible(zzz, Pos::Mention), 0);
        // Another file adds to it.
        c.add_file(&n, &sym, src.as_bytes(), 1);
        assert_eq!(c.compatible(tgt, Pos::Call), 8);
        // A name out of range counts nothing and does not panic.
        assert_eq!(c.compatible(99, Pos::Call), 0);
    }

    fn target(name: &str, kind: SymKind, id: &str) -> Target {
        Target {
            name: name.as_bytes().to_vec(),
            kind,
            id: id.to_owned(),
        }
    }

    #[test]
    fn targets_are_in_id_order_and_keep_the_first_18_that_fit_each_position() {
        let mut items: Vec<Target> = (0..30)
            .map(|i| target("new", SymKind::Function, &format!("{:02}", 29 - i)))
            .collect();
        items.push(target("new", SymKind::Struct, "05b"));
        items.push(target("other", SymKind::Function, "00"));
        let n = names_of(&["new", "other"]);
        let t = Targets::new(&n, items);
        let new = n.lookup(b"new").expect("new");
        assert_eq!(t.count(new), 31);
        assert_eq!(t.count(n.lookup(b"other").expect("other")), 1);
        let ids = |list: &[u32]| -> Vec<&str> {
            list.iter()
                .map(|&i| t.all[i as usize].id.as_str())
                .collect()
        };
        let calls = ids(&t.fit[new][Pos::Call as usize]);
        assert_eq!(calls.len(), 18);
        assert_eq!(calls[..3], ["00", "01", "02"]);
        // The struct is not a callee, and is the 6th of the sorted ids.
        assert!(!calls.contains(&"05b"));
        let types = ids(&t.fit[new][Pos::Type as usize]);
        assert_eq!(types, ["05b"]);
        let any = ids(&t.fit[new][Pos::Mention as usize]);
        assert_eq!(any.len(), 18);
        assert_eq!(any[5..7], ["05", "05b"]);
        assert!(t.has_id("29") && t.has_id("05b") && !t.has_id("30"));
        assert_eq!(t.count(99), 0);
    }

    /// With no name the stage returns before it groups anything.
    #[test]
    fn an_empty_n_reads_nothing() {
        let src = "fn a() { b(); }\nfn b() {}\n";
        let sym = parse(Language::Rust, src);
        let file = UseFile {
            path: b"a.rs",
            lang: Language::Rust,
            file: Some(0),
            symbols: &sym,
            src: src.as_bytes(),
            changed: None,
        };
        let names = Names::default();
        HITS_BUILT.with(|c| c.set(0));
        let out = uses_in_symbols(
            &names,
            &Targets::default(),
            &Catalog::new(&names),
            &[file],
            100,
        );
        assert!(out.edges.is_empty() && out.affected.is_empty() && out.incomplete.is_empty());
        assert_eq!(HITS_BUILT.with(|c| c.get()), 0);
    }

    fn uses_edge(from: &str, to: &str, p: Provenance) -> Edge {
        Edge::new(
            EdgeKind::Uses,
            from.into(),
            to.into(),
            p,
            Vec::new(),
            1,
            None,
        )
        .expect("edge")
    }

    fn pairs(edges: &[Edge]) -> Vec<(&str, &str)> {
        edges
            .iter()
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect()
    }

    #[test]
    fn nothing_over_the_bounds_is_kept_whole_and_sorted() {
        let edges = vec![
            uses_edge("b", "x", Provenance::Inferred),
            uses_edge("a", "y", Provenance::Approximate),
            uses_edge("a", "x", Provenance::Inferred),
        ];
        let (kept, node, total) = cap_edges(edges, 100);
        assert_eq!(pairs(&kept), [("a", "x"), ("a", "y"), ("b", "x")]);
        assert!(!node && !total);
        assert_eq!(cap_edges(Vec::new(), 100), (Vec::new(), false, false));
    }

    #[test]
    fn a_node_keeps_64_edges_out_approximate_first_then_the_smaller_id() {
        // 100 edges from `x`; the 10 with the largest ids are approximate.
        let edges: Vec<Edge> = (0..100)
            .map(|i| {
                let p = if i >= 90 {
                    Provenance::Approximate
                } else {
                    Provenance::Inferred
                };
                uses_edge("x", &format!("t{i:03}"), p)
            })
            .collect();
        let (kept, node, total) = cap_edges(edges, 100_000);
        assert!(node && !total);
        assert_eq!(kept.len(), 64);
        let to: BTreeSet<&str> = kept.iter().map(|e| e.to.as_str()).collect();
        let want: BTreeSet<String> = (90..100).chain(0..54).map(|i| format!("t{i:03}")).collect();
        assert_eq!(to, want.iter().map(String::as_str).collect());
        // Exactly 64 is no cut.
        let edges: Vec<Edge> = (0..64)
            .map(|i| uses_edge("x", &format!("t{i:03}"), Provenance::Inferred))
            .collect();
        let (kept, node, _) = cap_edges(edges, 100_000);
        assert_eq!((kept.len(), node), (64, false));
    }

    #[test]
    fn a_node_keeps_64_edges_in_approximate_first_then_the_smaller_id() {
        let edges: Vec<Edge> = (0..100)
            .map(|i| {
                let p = if i < 10 {
                    Provenance::Approximate
                } else {
                    Provenance::Inferred
                };
                uses_edge(&format!("f{:03}", 99 - i), "x", p)
            })
            .collect();
        let (kept, node, _) = cap_edges(edges, 100_000);
        assert!(node);
        assert_eq!(kept.len(), 64);
        // The approximate ones are f090 to f099; then the smallest of the rest.
        let from: BTreeSet<&str> = kept.iter().map(|e| e.from.as_str()).collect();
        let want: BTreeSet<String> = (90..100).chain(0..54).map(|i| format!("f{i:03}")).collect();
        assert_eq!(from, want.iter().map(String::as_str).collect());
    }

    #[test]
    fn the_total_keeps_approximate_first_then_from_then_to() {
        // 6 edges, a total of 4; each node has one edge each way.
        let edges = vec![
            uses_edge("a", "b", Provenance::Inferred),
            uses_edge("c", "d", Provenance::Inferred),
            uses_edge("e", "f", Provenance::Approximate),
            uses_edge("g", "h", Provenance::Inferred),
            uses_edge("i", "j", Provenance::Approximate),
            uses_edge("k", "l", Provenance::Inferred),
        ];
        let (kept, node, total) = cap_edges(edges, 4);
        assert!(!node && total);
        assert_eq!(
            pairs(&kept),
            [("a", "b"), ("c", "d"), ("e", "f"), ("i", "j")]
        );
        // At the total exactly nothing is dropped.
        let edges = vec![
            uses_edge("a", "b", Provenance::Inferred),
            uses_edge("c", "d", Provenance::Inferred),
        ];
        assert!(!cap_edges(edges, 2).2);
    }

    #[test]
    fn more_than_100000_edges_keep_100000() {
        let edges: Vec<Edge> = (0..100_001)
            .map(|i| {
                uses_edge(
                    &format!("f{i:06}"),
                    &format!("t{i:06}"),
                    Provenance::Inferred,
                )
            })
            .collect();
        let (kept, node, total) = cap_edges(edges, 100_000);
        assert!(!node && total);
        assert_eq!(kept.len(), 100_000);
        assert_eq!(kept[99_999].from, "f099999");
    }

    fn scenario(files: &[(&str, &str, &str)]) -> Scenario {
        let mut repo = RepoBuilder::new();
        for (path, old, _) in files {
            repo.write(path, old.as_bytes());
        }
        let base = repo.commit("base");
        for (path, _, new) in files {
            repo.write(path, new.as_bytes());
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    #[test]
    fn no_changed_name_builds_no_group_and_a_changed_name_builds_one() {
        let text =
            |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n}}\n");
        // A comment before nothing changes: no changed symbol.
        let quiet = |v: u8| format!("fn user() {{\n    tgt();\n}}\n\n// {v}\n");
        let s = scenario(&[("src/lib.rs", &quiet(1), &quiet(2))]);
        HITS_BUILT.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert!(m.nodes.is_empty());
        assert_eq!(HITS_BUILT.with(|c| c.get()), 0, "N is empty: no work");
        let s = scenario(&[("src/lib.rs", &text(1), &text(2))]);
        HITS_BUILT.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert_eq!(HITS_BUILT.with(|c| c.get()), 1, "one file, one grouping");
        assert!(m.edges.iter().any(|e| e.kind == EdgeKind::Uses));
    }

    #[test]
    fn paths_that_hold_one_pair_are_grouped_once() {
        let text =
            |v: u8| format!("fn tgt() -> u8 {{\n    {v}\n}}\n\nfn user() {{\n    tgt();\n}}\n");
        let files: Vec<(String, String, String)> = (0..20)
            .map(|i| (format!("d{i:02}/lib.rs"), text(1), text(2)))
            .collect();
        let refs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, o, n)| (p.as_str(), o.as_str(), n.as_str()))
            .collect();
        let s = scenario(&refs);
        HITS_BUILT.with(|c| c.set(0));
        build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).unwrap();
        assert_eq!(HITS_BUILT.with(|c| c.get()), 1, "20 paths, one pair");
    }

    /// The total comes from `symbol_edge_cap`: a test lowers it, as it does the
    /// node cap, so the cut needs no 100,000 edges.
    #[test]
    fn the_total_cap_stops_the_stage_and_says_uses_edges() {
        let text = |v: u8| {
            let users: String = (0..30)
                .map(|i| format!("fn u{i:02}() {{ tgt(); }}\n"))
                .collect();
            format!("fn tgt() {{ {v}; }}\n{users}")
        };
        let s = scenario(&[("src/lib.rs", &text(1), &text(2))]);
        let opts = Options::default();
        // One `defines` edge, so the room for `uses` is 10 - 1.
        SYMBOL_EDGES.with(|c| c.set(10));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        check_conservation(s.repo.path(), &m, &opts).unwrap();
        SYMBOL_EDGES.with(|c| c.set(100_000));
        let uses = m.edges.iter().filter(|e| e.kind == EdgeKind::Uses).count();
        assert_eq!(uses, 9);
        assert_eq!(m.edges.len(), 10);
        assert_eq!(m.graph.incomplete, ["uses_edges"]);
        // The nodes of the edges that were kept, and no others.
        let affected = m
            .nodes
            .iter()
            .filter(|n| n.kind == crate::model::graph::NodeKind::AffectedSymbol)
            .count();
        assert_eq!(affected, 9);
        // The first 9 callers in definition order: the cap is a prefix.
        let mut want: Vec<String> = (0..9)
            .map(|i| {
                symbol_id(
                    Language::Rust,
                    crate::model::graph::SpanSide::New,
                    b"src/lib.rs",
                    SymKind::Function,
                    format!("u{i:02}").as_bytes(),
                    0,
                )
            })
            .collect();
        want.sort();
        let mut got: Vec<String> = m
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Uses)
            .map(|e| e.from.clone())
            .collect();
        got.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn many_paths_with_one_pair_stop_at_a_lowered_total() {
        let body = |v: u8| format!("fn tgt() {{ {v}; }}\nfn user() {{ tgt(); }}\n");
        let files: Vec<(String, String, String)> = (0..200)
            .map(|i| (format!("d{i:03}/lib.rs"), body(1), body(2)))
            .collect();
        let refs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, o, n)| (p.as_str(), o.as_str(), n.as_str()))
            .collect();
        let s = scenario(&refs);
        let opts = Options::default();
        // 200 `defines` edges and room for 100 `uses` edges in all.
        SYMBOL_EDGES.with(|c| c.set(300));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        SYMBOL_EDGES.with(|c| c.set(100_000));
        // The 200 `same_edit_as` edges are not `defines` or `uses`.
        let by = |k: EdgeKind| m.edges.iter().filter(|e| e.kind == k).count();
        assert_eq!(by(EdgeKind::Defines), 200);
        assert_eq!(by(EdgeKind::Uses), 100);
        assert!(m.graph.incomplete.contains(&"uses_edges".to_owned()));
    }

    #[test]
    fn the_affected_node_cap_drops_the_nodes_after_it_and_their_edges() {
        let text = |v: u8| {
            let users: String = (0..30)
                .map(|i| format!("fn u{i:02}() {{ tgt(); }}\n"))
                .collect();
            format!("fn tgt() {{ {v}; }}\n{users}")
        };
        let s = scenario(&[("src/lib.rs", &text(1), &text(2))]);
        let opts = Options::default();
        SYMBOL_NODES.with(|c| c.set(10));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        check_conservation(s.repo.path(), &m, &opts).unwrap();
        SYMBOL_NODES.with(|c| c.set(20_000));
        let affected = m
            .nodes
            .iter()
            .filter(|n| n.kind == crate::model::graph::NodeKind::AffectedSymbol)
            .count();
        assert_eq!(affected, 10);
        // Only 64 edges can enter `tgt`, and 30 callers are fewer: the 10 kept
        // are the first 10 in definition order.
        let uses = m.edges.iter().filter(|e| e.kind == EdgeKind::Uses).count();
        assert_eq!(uses, 10);
        assert_eq!(m.graph.incomplete, ["symbols_nodes"]);
    }

    #[test]
    fn the_visit_bound_stops_the_stage_for_every_path_and_says_uses_edges() {
        let body = |v: u8| format!("fn tgt() {{ {v}; }}\nfn user() {{ tgt(); }}\n");
        let files: Vec<(String, String, String)> = (0..50)
            .map(|i| (format!("d{i:02}/lib.rs"), body(1), body(2)))
            .collect();
        let refs: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, o, n)| (p.as_str(), o.as_str(), n.as_str()))
            .collect();
        let s = scenario(&refs);
        let opts = Options::default();
        // Each path has one group of its own, with 16 candidates among the 50
        // targets named `tgt`, and a group costs its candidates: 16 each, so 40
        // lets two groups through and stops at the third.
        USES_VISITS.with(|c| c.set(40));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &opts).unwrap();
        check_conservation(s.repo.path(), &m, &opts).unwrap();
        USES_VISITS.with(|c| c.set(MAX_USES_VISITS));
        let uses = m.edges.iter().filter(|e| e.kind == EdgeKind::Uses).count();
        assert_eq!(uses, 2 * 16);
        assert!(m.graph.incomplete.contains(&"uses_edges".to_owned()));
    }

    #[test]
    fn merging_sites_never_leaves_more_than_32_and_keeps_the_first() {
        let mut sites: Vec<u32> = (0..32).map(|i| 2 * i + 1).collect();
        // 32 odd offsets and 32 even: the 32 smallest of the 64.
        let more: Vec<u32> = (0..32).map(|i| 2 * i).collect();
        merge_sites(&mut sites, &more);
        assert_eq!(sites.len(), MAX_EVIDENCE_SITES);
        assert_eq!(sites, (0..32).collect::<Vec<u32>>());
        // Again and again: it stays at 32 after every merge.
        for k in 0..100 {
            merge_sites(&mut sites, &[1_000 + k, 2_000 + k, 3_000 + k]);
            assert_eq!(sites.len(), MAX_EVIDENCE_SITES);
        }
        assert_eq!(sites, (0..32).collect::<Vec<u32>>());
        let mut few = vec![5, 3];
        merge_sites(&mut few, &[4]);
        assert_eq!(few, [3, 4, 5]);
    }

    /// 5,000 definitions of a file with a 4,000-byte path each use one of 100
    /// changed names. With the node cap at 100, the stage never holds more than
    /// 100 affected definitions, says `symbols_nodes`, and the definitions share
    /// one copy of the path.
    #[test]
    fn the_affected_map_holds_at_most_the_node_cap_and_shares_the_path() {
        let users: String = (0..5_000)
            .map(|i| format!("fn u{i}() {{ t{}(); }}\n", i % 100))
            .collect();
        let src = format!("{users}\n");
        let sym = parse(Language::Rust, &src);
        let path: Vec<u8> = (0..20)
            .flat_map(|_| [vec![b'd'; 199], vec![b'/']].concat())
            .collect();
        assert_eq!(path.len(), 4_000);
        let file = UseFile {
            path: &path,
            lang: Language::Rust,
            file: Some(0),
            symbols: &sym,
            src: src.as_bytes(),
            changed: None,
        };
        let items: Vec<Target> = (0..100)
            .map(|i| target(&format!("t{i}"), SymKind::Function, &format!("id{i:03}")))
            .collect();
        let names = Names::new(items.iter().map(|t| t.name.as_slice()));
        let targets = Targets::new(&names, items);
        let catalog = Catalog::of(&names, std::slice::from_ref(&file));
        SYMBOL_NODES.with(|c| c.set(100));
        AFFECTED_PEAK.with(|c| c.set(0));
        let out = uses_in_symbols(&names, &targets, &catalog, &[file], 100_000);
        SYMBOL_NODES.with(|c| c.set(20_000));
        assert!(
            AFFECTED_PEAK.with(|c| c.get()) <= 100,
            "held {}",
            AFFECTED_PEAK.with(|c| c.get())
        );
        assert_eq!(out.affected.len(), 100);
        assert_eq!(out.incomplete, ["symbols_nodes"]);
        // The definitions that have no node have no edge either.
        assert_eq!(out.edges.len(), 100);
        let first = &out.affected[0].path;
        assert!(out.affected.iter().all(|a| Rc::ptr_eq(&a.path, first)));
    }
}
