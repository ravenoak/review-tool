//! Cohorts (R88 to R90). `cohort_order` is the pure core: given items, pairs to
//! join and pairs that order, it lists the cohorts, and knows nothing of hunks,
//! symbols or edges. `cohorts_of` builds the pairs from the hunks, nodes and
//! edges of a model, and `cohort_id` names a cohort.
//!
//! * `joins` union items into components (union-find).
//! * `order` pairs `(before, after)` become edges between components. A pair
//!   inside one component adds nothing, and repeated pairs count once.
//! * A cycle of components is one cohort: the strongly connected components
//!   of the component graph (iterative Tarjan).
//! * Cohorts are listed in topological order. Among cohorts that are ready,
//!   the one with the smallest member item goes first (Kahn with a min-heap).
//!
//! Items are numbered `0..n` by the caller, in sorted hunk id order, so a smaller
//! index is a smaller id. A pair that names an item `>= n` is ignored: the
//! caller builds pairs from a model, and a model is data that can lie.
//!
//! Nothing here recurses on input, so a path or a cycle of any length runs on a
//! small stack. The work is linear in `n` plus the pairs, except for one sort of
//! the order pairs and the heap of Kahn, which add a log factor. No `HashMap`
//! is used, so no iteration order reaches the output.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::graph::{Edge, EdgeKind, Node, NodeKind, Provenance};

#[cfg(test)]
thread_local! {
    /// Steps of work done on this thread: a test says the work is linear
    /// without a clock. The sort and the heap cost a log factor that it does not
    /// count.
    static COUNTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn tick(steps: usize) {
    COUNTED.with(|c| c.set(c.get() + steps));
}

#[cfg(not(test))]
#[inline(always)]
fn tick(_steps: usize) {}

/// The components of the items and the edges between them.
#[derive(Debug, PartialEq, Eq)]
struct Components {
    /// `comp_of[i]` is the component of item `i`. Components are numbered
    /// `0..count` by their smallest item.
    comp_of: Vec<u32>,
    count: usize,
    /// The order edges between different components, sorted, without repeats.
    edges: Vec<(u32, u32)>,
}

/// The root of the set of `x`, shortening the walk as it goes (path halving).
/// Roots are the smallest item of their set, because `union` hangs the larger
/// root under the smaller.
fn find(parent: &mut [u32], mut x: u32) -> u32 {
    loop {
        tick(1);
        let p = parent[x as usize];
        if p == x {
            return x;
        }
        let g = parent[p as usize];
        parent[x as usize] = g;
        x = g;
    }
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra.max(rb) as usize] = ra.min(rb);
    }
}

/// `count` nodes and `edges` as an adjacency in compressed form: the targets of
/// node `v` are `targets[offsets[v]..offsets[v + 1]]`, in the order of `edges`.
fn adjacency(count: usize, edges: &[(u32, u32)]) -> (Vec<usize>, Vec<u32>) {
    let mut offsets = vec![0usize; count + 1];
    for &(from, _) in edges {
        offsets[from as usize + 1] += 1;
    }
    for v in 0..count {
        offsets[v + 1] += offsets[v];
    }
    let mut next = offsets.clone();
    let mut targets = vec![0u32; edges.len()];
    for &(from, to) in edges {
        tick(1);
        targets[next[from as usize]] = to;
        next[from as usize] += 1;
    }
    (offsets, targets)
}

fn components(n: usize, joins: &[(u32, u32)], order: &[(u32, u32)]) -> Components {
    // The caller's cap on items is far below `u32::MAX`; clamp so that every
    // index fits a `u32`.
    let n = n.min(u32::MAX as usize);
    let inside = |&&(a, b): &&(u32, u32)| (a as usize) < n && (b as usize) < n;
    let mut parent: Vec<u32> = (0..n as u32).collect();
    // Pairs that name an item out of range are ignored.
    for &(a, b) in joins.iter().filter(inside) {
        union(&mut parent, a, b);
    }
    // A root is the smallest item of its set and is never above an item of the
    // set, so one pass numbers the sets by smallest item.
    let mut dense = vec![0u32; n];
    let mut comp_of = vec![0u32; n];
    let mut count = 0usize;
    for i in 0..n {
        let r = find(&mut parent, i as u32);
        if r as usize == i {
            dense[i] = count as u32;
            count += 1;
        }
        comp_of[i] = dense[r as usize];
    }
    let mut edges: Vec<(u32, u32)> = order
        .iter()
        .filter(inside)
        .map(|&(a, b)| (comp_of[a as usize], comp_of[b as usize]))
        .filter(|(x, y)| x != y)
        .collect();
    tick(order.len());
    // The one sort: it makes the repeats adjacent so `dedup` can drop them.
    edges.sort_unstable();
    edges.dedup();
    Components {
        comp_of,
        count,
        edges,
    }
}

const UNSET: u32 = u32::MAX;

/// The strongly connected components of a graph of `count` nodes (Tarjan, with
/// an explicit stack so that no input can deepen the call stack). Returns the
/// component of each node and the number of components.
fn strong_components(count: usize, edges: &[(u32, u32)]) -> (Vec<u32>, usize) {
    let (offsets, targets) = adjacency(count, edges);
    let mut index = vec![UNSET; count];
    let mut low = vec![0u32; count];
    let mut on_stack = vec![false; count];
    let mut next: Vec<usize> = offsets[..count].to_vec();
    let mut scc_of = vec![UNSET; count];
    let mut found = 0u32;
    let mut counter = 0u32;
    let mut stack: Vec<u32> = Vec::new();
    let mut calls: Vec<u32> = Vec::new();
    for start in 0..count {
        if index[start] != UNSET {
            continue;
        }
        calls.push(start as u32);
        index[start] = counter;
        low[start] = counter;
        counter += 1;
        stack.push(start as u32);
        on_stack[start] = true;
        while let Some(&v) = calls.last() {
            tick(1);
            let vi = v as usize;
            if next[vi] < offsets[vi + 1] {
                let w = targets[next[vi]];
                next[vi] += 1;
                let wi = w as usize;
                if index[wi] == UNSET {
                    index[wi] = counter;
                    low[wi] = counter;
                    counter += 1;
                    stack.push(w);
                    on_stack[wi] = true;
                    calls.push(w);
                } else if on_stack[wi] {
                    low[vi] = low[vi].min(index[wi]);
                }
            } else {
                calls.pop();
                if low[vi] == index[vi] {
                    while let Some(w) = stack.pop() {
                        on_stack[w as usize] = false;
                        scc_of[w as usize] = found;
                        if w == v {
                            break;
                        }
                    }
                    found += 1;
                }
                if let Some(&parent) = calls.last() {
                    low[parent as usize] = low[parent as usize].min(low[vi]);
                }
            }
        }
    }
    (scc_of, found as usize)
}

/// The cohorts of `n` items, in order (see the module comment). Each cohort is
/// a sorted list of items, and every item is in exactly one cohort.
pub(crate) fn cohort_order(n: usize, joins: &[(u32, u32)], order: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let c = components(n, joins, order);
    let (scc_of, scc_count) = strong_components(c.count, &c.edges);
    // Items in ascending order, so each member list is sorted.
    let mut members: Vec<Vec<u32>> = vec![Vec::new(); scc_count];
    for (item, &comp) in c.comp_of.iter().enumerate() {
        members[scc_of[comp as usize] as usize].push(item as u32);
    }
    // The graph between cohorts has no cycle. Two cycle members may point at
    // one cohort, so an edge can repeat. Each copy is counted in `waiting` and
    // released once, so the counts agree.
    let dag: Vec<(u32, u32)> = c
        .edges
        .iter()
        .map(|&(x, y)| (scc_of[x as usize], scc_of[y as usize]))
        .filter(|(x, y)| x != y)
        .collect();
    let (offsets, targets) = adjacency(scc_count, &dag);
    let mut waiting = vec![0u32; scc_count];
    for &(_, to) in &dag {
        waiting[to as usize] += 1;
    }
    // Ready cohorts, by their smallest member. Members are never empty.
    let mut ready: BinaryHeap<Reverse<(u32, u32)>> = (0..scc_count)
        .filter(|&s| waiting[s] == 0)
        .map(|s| Reverse((members[s][0], s as u32)))
        .collect();
    let mut out = Vec::with_capacity(scc_count);
    while let Some(Reverse((_, s))) = ready.pop() {
        tick(1);
        let si = s as usize;
        out.push(std::mem::take(&mut members[si]));
        for &t in &targets[offsets[si]..offsets[si + 1]] {
            tick(1);
            let ti = t as usize;
            waiting[ti] -= 1;
            if waiting[ti] == 0 {
                ready.push(Reverse((members[ti][0], t)));
            }
        }
    }
    out
}

/// One cohort (R90): hunks that relate by a join edge or one changed symbol.
/// `hunks` are the member hunk ids, ascending as bytes. The fields serialize in
/// the order declared here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Cohort {
    pub id: String,
    pub hunks: Vec<String>,
}

/// The domain tag of a cohort id (R90).
const COHORT_DOMAIN: &[u8] = b"coh1";

/// The id of a cohort (R90): lowercase hex SHA-256 over the domain `coh1`, then
/// the member hunk ids in ascending byte order, each part framed by its length as
/// `u64` little-endian (ADR 0013). The caller passes the ids sorted. The id
/// holds no position, so it does not change when the cohort moves in the list.
pub fn cohort_id(sorted_ids: &[&str]) -> String {
    let mut sha = Sha256::new();
    let ids = sorted_ids.iter().map(|id| id.as_bytes());
    for part in std::iter::once(COHORT_DOMAIN).chain(ids) {
        sha.update((part.len() as u64).to_le_bytes());
        sha.update(part);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// "No hunk defines this symbol".
const NO_HUNK: u32 = u32::MAX;

/// The cohorts of a model (R88, R89), in order. Every hunk id is in exactly one.
///
/// * The items are the hunk ids, sorted and without repeats, so an item number
///   is the rank of its id (what `cohort_order` needs).
/// * Join: the ends of a `moved_from`, `same_edit_as` or `deviates_from` edge,
///   and every hunk that has a `defines` edge to one `changed_symbol` node.
///   Provenance does not matter. `uses`, `governs` and `likely_covers` never join.
/// * Order: for a `uses` edge that is `deterministic` or `approximate`, from a
///   `changed_symbol` node to a `changed_symbol` node, a hunk that defines the
///   used symbol comes before a hunk that defines the user. The hunks that
///   define one symbol are joined, so any one of them stands for its cohort. An
///   `inferred` edge, an edge from an `affected_symbol`, and an edge that names a
///   symbol no hunk defines (a cap cut its `defines` edges) add nothing.
///
/// An edge end that names no hunk and no node is ignored. The result does not
/// depend on the order of `hunk_ids`, `nodes` or `edges`: lookups are binary
/// searches over sorted vectors, and no hash map is read. The work is linear in
/// the hunks plus the edges, with a log factor for the sorts and the searches.
pub fn cohorts_of(hunk_ids: &[&str], nodes: &[Node], edges: &[Edge]) -> Vec<Cohort> {
    let mut ids: Vec<&str> = hunk_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut symbols: Vec<&str> = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::ChangedSymbol)
        .map(|n| n.id.as_str())
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    // The item number of a hunk id. A model with over `u32::MAX` hunks cannot be
    // built (the cap is 5,000 line hunks), and `cohort_order` clamps likewise.
    let hunk = |id: &str| {
        let at = ids.binary_search(&id).ok()?;
        u32::try_from(at).ok()
    };
    let symbol = |id: &str| symbols.binary_search(&id).ok();

    // The first hunk seen that defines each changed symbol.
    let mut definer = vec![NO_HUNK; symbols.len()];
    let mut joins: Vec<(u32, u32)> = Vec::new();
    for e in edges {
        match e.kind {
            EdgeKind::MovedFrom | EdgeKind::SameEditAs | EdgeKind::DeviatesFrom => {
                if let (Some(a), Some(b)) = (hunk(&e.from), hunk(&e.to)) {
                    joins.push((a, b));
                }
            }
            EdgeKind::Defines => {
                let (Some(h), Some(s)) = (hunk(&e.from), symbol(&e.to)) else {
                    continue;
                };
                match definer[s] {
                    NO_HUNK => definer[s] = h,
                    first => joins.push((first, h)),
                }
            }
            // A clause edge joins no hunks: cohorts are made of hunks (M3).
            EdgeKind::Uses
            | EdgeKind::Governs
            | EdgeKind::LikelyCovers
            | EdgeKind::InClause
            | EdgeKind::ClauseMatches => {}
        }
    }
    let mut order: Vec<(u32, u32)> = Vec::new();
    for e in edges {
        if e.kind != EdgeKind::Uses || e.provenance == Provenance::Inferred {
            continue;
        }
        let (Some(user), Some(used)) = (symbol(&e.from), symbol(&e.to)) else {
            continue;
        };
        let (before, after) = (definer[used], definer[user]);
        if before != NO_HUNK && after != NO_HUNK {
            order.push((before, after));
        }
    }

    cohort_order(ids.len(), &joins, &order)
        .into_iter()
        .map(|group| {
            // Items ascend, so the ids ascend.
            let members: Vec<&str> = group
                .iter()
                .filter_map(|&i| ids.get(i as usize).copied())
                .collect();
            Cohort {
                id: cohort_id(&members),
                hunks: members.into_iter().map(str::to_owned).collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // A small deterministic generator (splitmix64), so no crate is needed.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, k: usize) -> usize {
            (self.next() % k as u64) as usize
        }

        fn shuffle<T>(&mut self, v: &mut [T]) {
            for i in (1..v.len()).rev() {
                v.swap(i, self.below(i + 1));
            }
        }
    }

    type Pairs = Vec<(u32, u32)>;

    /// A random graph: `n` up to `max_n`, with pairs that now and then name an
    /// item out of range.
    fn random_graph(rng: &mut Rng, max_n: usize) -> (usize, Pairs, Pairs) {
        let n = 1 + rng.below(max_n);
        let pair = |rng: &mut Rng| (rng.below(n + 2) as u32, rng.below(n + 2) as u32);
        let joins = (0..rng.below(n + 1)).map(|_| pair(rng)).collect();
        let order = (0..rng.below(2 * n + 1)).map(|_| pair(rng)).collect();
        (n, joins, order)
    }

    /// The same answer by brute force: components by label spreading,
    /// mutual reachability by a closure, and the order by repeatedly taking the
    /// ready cohort with the smallest member.
    fn reference(n: usize, joins: &[(u32, u32)], order: &[(u32, u32)]) -> Vec<Vec<u32>> {
        let inside = |&(a, b): &(u32, u32)| (a as usize) < n && (b as usize) < n;
        let mut label: Vec<usize> = (0..n).collect();
        loop {
            let mut changed = false;
            for &(a, b) in joins.iter().filter(|p| inside(p)) {
                let m = label[a as usize].min(label[b as usize]);
                for x in [a as usize, b as usize] {
                    if label[x] != m {
                        label[x] = m;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        // `label[i]` is now the smallest item of the component of `i`.
        let mut reach = vec![vec![false; n]; n];
        for (i, row) in reach.iter_mut().enumerate() {
            row[i] = true;
        }
        for &(a, b) in order.iter().filter(|p| inside(p)) {
            reach[label[a as usize]][label[b as usize]] = true;
        }
        for k in 0..n {
            for i in 0..n {
                for j in 0..n {
                    if reach[i][k] && reach[k][j] {
                        reach[i][j] = true;
                    }
                }
            }
        }
        // Two components are one cohort when each reaches the other. A root is
        // an item that labels itself.
        let mut class_of = vec![usize::MAX; n];
        let mut cohorts: Vec<Vec<u32>> = Vec::new();
        for l in (0..n).filter(|&l| label[l] == l) {
            if class_of[l] == usize::MAX {
                for m in (0..n).filter(|&m| label[m] == m && reach[l][m] && reach[m][l]) {
                    class_of[m] = cohorts.len();
                }
                cohorts.push(Vec::new());
            }
        }
        for item in 0..n {
            cohorts[class_of[label[item]]].push(item as u32);
        }
        let mut of = vec![0; n];
        for (c, members) in cohorts.iter().enumerate() {
            for &m in members {
                of[m as usize] = c;
            }
        }
        let mut before = vec![vec![false; cohorts.len()]; cohorts.len()];
        for &(a, b) in order.iter().filter(|p| inside(p)) {
            let (x, y) = (of[a as usize], of[b as usize]);
            if x != y {
                before[x][y] = true;
            }
        }
        let mut placed = vec![false; cohorts.len()];
        let mut out = Vec::new();
        while out.len() < cohorts.len() {
            let next = (0..cohorts.len())
                .filter(|&y| !placed[y])
                .filter(|&y| (0..cohorts.len()).all(|x| !before[x][y] || placed[x]))
                .min_by_key(|&y| cohorts[y][0])
                .expect("a condensed graph has no cycle");
            placed[next] = true;
            out.push(cohorts[next].clone());
        }
        out
    }

    fn on_a_2_mib_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .expect("spawn")
            .join()
            .expect("the thread finished")
    }

    fn counted() -> usize {
        COUNTED.with(std::cell::Cell::get)
    }

    #[test]
    fn joins_make_components() {
        let got = cohort_order(6, &[(0, 3), (3, 5), (1, 2)], &[]);
        assert_eq!(got, vec![vec![0, 3, 5], vec![1, 2], vec![4]]);
    }

    #[test]
    fn a_chain_orders_the_defining_cohort_first() {
        // (before, after): 3 before 2 before 1 before 0, against index order.
        let got = cohort_order(4, &[], &[(3, 2), (2, 1), (1, 0)]);
        assert_eq!(got, vec![vec![3], vec![2], vec![1], vec![0]]);
    }

    #[test]
    fn a_cycle_condenses_to_one_cohort() {
        let got = cohort_order(4, &[], &[(0, 1), (1, 2), (2, 0)]);
        assert_eq!(got, vec![vec![0, 1, 2], vec![3]]);
    }

    #[test]
    fn a_cycle_of_two_with_a_third_hanging_off_it() {
        // 3 before the cycle {1, 2}, and 0 after it.
        let got = cohort_order(4, &[], &[(1, 2), (2, 1), (3, 1), (2, 0)]);
        assert_eq!(got, vec![vec![3], vec![1, 2], vec![0]]);
    }

    #[test]
    fn a_self_pair_adds_nothing() {
        assert_eq!(
            cohort_order(3, &[], &[(1, 1)]),
            vec![vec![0], vec![1], vec![2]]
        );
        // Two items of one component, ordered both ways: still one cohort, and
        // no edge to the outside.
        assert_eq!(
            cohort_order(3, &[(0, 1)], &[(2, 2), (0, 1), (1, 0)]),
            vec![vec![0, 1], vec![2]]
        );
    }

    #[test]
    fn ties_go_to_the_smallest_member() {
        // Components {0,5}, {1}, {2,3}, {4}. Only 4 before 1 is ordered. Ready at
        // the start: {0,5}, {2,3}, {4}. After {4}, {1} is ready.
        let got = cohort_order(6, &[(0, 5), (2, 3)], &[(4, 1)]);
        assert_eq!(got, vec![vec![0, 5], vec![2, 3], vec![4], vec![1]]);
    }

    #[test]
    fn a_cycle_decides_its_place_by_its_smallest_member() {
        // The cycle {2, 5} is ready with no order to the others, so it takes its
        // place by 2, not by 5.
        let got = cohort_order(6, &[], &[(2, 5), (5, 2)]);
        assert_eq!(got, vec![vec![0], vec![1], vec![2, 5], vec![3], vec![4]]);
    }

    #[test]
    fn output_does_not_depend_on_the_order_of_the_pairs() {
        let mut rng = Rng(0x5EED_0001);
        for _ in 0..400 {
            let (n, mut joins, mut order) = random_graph(&mut rng, 40);
            let first = cohort_order(n, &joins, &order);
            assert_eq!(first, reference(n, &joins, &order));
            rng.shuffle(&mut joins);
            rng.shuffle(&mut order);
            for (a, b) in joins.iter_mut() {
                if rng.below(2) == 0 {
                    std::mem::swap(a, b);
                }
            }
            assert_eq!(cohort_order(n, &joins, &order), first);
        }
    }

    #[test]
    fn scc_equals_a_brute_force_on_small_graphs() {
        let mut rng = Rng(0x5EED_0002);
        for _ in 0..300 {
            let (n, joins, order) = random_graph(&mut rng, 12);
            assert_eq!(
                cohort_order(n, &joins, &order),
                reference(n, &joins, &order),
                "n {n} joins {joins:?} order {order:?}"
            );
        }
    }

    #[test]
    fn every_item_is_in_exactly_one_cohort() {
        let mut rng = Rng(0x5EED_0003);
        for _ in 0..300 {
            let (n, joins, order) = random_graph(&mut rng, 60);
            let got = cohort_order(n, &joins, &order);
            let mut seen = vec![0u32; n];
            for cohort in &got {
                assert!(!cohort.is_empty());
                assert!(cohort.windows(2).all(|w| w[0] < w[1]), "sorted: {cohort:?}");
                for &i in cohort {
                    seen[i as usize] += 1;
                }
            }
            assert!(seen.iter().all(|&c| c == 1), "{seen:?}");
            // Items that are joined share a cohort.
            let cohort_of = |i: u32| got.iter().position(|c| c.contains(&i));
            for &(a, b) in &joins {
                if (a as usize) < n && (b as usize) < n {
                    assert_eq!(cohort_of(a), cohort_of(b));
                }
            }
        }
    }

    #[test]
    fn a_topological_order_puts_every_cross_edge_forward() {
        let mut rng = Rng(0x5EED_0004);
        for _ in 0..300 {
            let (n, joins, order) = random_graph(&mut rng, 60);
            let got = cohort_order(n, &joins, &order);
            let mut at = vec![0usize; n];
            for (pos, cohort) in got.iter().enumerate() {
                for &i in cohort {
                    at[i as usize] = pos;
                }
            }
            for &(a, b) in &order {
                if (a as usize) < n && (b as usize) < n {
                    assert!(at[a as usize] <= at[b as usize], "({a}, {b}) in {got:?}");
                }
            }
        }
    }

    #[test]
    fn a_path_of_5000_runs_on_a_2_mib_thread() {
        let got = on_a_2_mib_thread(|| {
            let order: Pairs = (0..4_999).map(|i| (i + 1, i)).collect();
            cohort_order(5_000, &[], &order)
        });
        let want: Vec<Vec<u32>> = (0..5_000).rev().map(|i| vec![i]).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_cycle_of_5000_runs_on_a_2_mib_thread() {
        let got = on_a_2_mib_thread(|| {
            let order: Pairs = (0..5_000).map(|i| (i, (i + 1) % 5_000)).collect();
            cohort_order(5_000, &[], &order)
        });
        assert_eq!(got, vec![(0..5_000).collect::<Vec<u32>>()]);
    }

    #[test]
    fn a_star_of_5000_runs_on_a_2_mib_thread() {
        let got = on_a_2_mib_thread(|| {
            let order: Pairs = (0..4_999).map(|i| (4_999, i)).collect();
            cohort_order(5_000, &[], &order)
        });
        let mut want = vec![vec![4_999]];
        want.extend((0..4_999).map(|i| vec![i]));
        assert_eq!(got, want);
    }

    /// A lean recursive Tarjan survives 5,000 levels on 2 MiB in a debug build
    /// (a mutation showed it), so these go twenty times deeper.
    #[test]
    fn a_path_and_a_cycle_of_100000_run_on_a_2_mib_thread() {
        let (path, cycle) = on_a_2_mib_thread(|| {
            let n = 100_000u32;
            let down: Pairs = (0..n - 1).map(|i| (i + 1, i)).collect();
            let ring: Pairs = (0..n).map(|i| (i, (i + 1) % n)).collect();
            (
                cohort_order(n as usize, &[], &down),
                cohort_order(n as usize, &[], &ring),
            )
        });
        assert_eq!(path.len(), 100_000);
        assert_eq!(path.first(), Some(&vec![99_999]));
        assert_eq!(cycle, vec![(0..100_000).collect::<Vec<u32>>()]);
    }

    #[test]
    fn a_path_of_a_million_pairs_is_linear() {
        let pairs = 1_000_000u32;
        let order: Pairs = (0..pairs).map(|i| (i + 1, i)).collect();
        let before = counted();
        let got = cohort_order(pairs as usize + 1, &[], &order);
        let work = counted() - before;
        assert_eq!(got.len(), pairs as usize + 1);
        assert_eq!(got.first(), Some(&vec![pairs]));
        assert_eq!(got.last(), Some(&vec![0]));
        let size = 2 * pairs as usize + 1;
        assert!(work >= size / 2, "the counter is live: {work}");
        assert!(work <= 12 * size, "{work} steps for {size}");
    }

    #[test]
    fn a_deep_chain_of_joins_stays_linear() {
        // Joining k with k-1 from the top builds a chain 20,000 long under the
        // smallest-index root. Asking for its deepest item again and again costs
        // a full walk each time unless the walk shortens the chain.
        let n = 20_000u32;
        let mut joins: Pairs = (1..n).rev().map(|k| (k, k - 1)).collect();
        joins.extend((0..n).map(|_| (n - 1, 0)));
        let before = counted();
        let got = cohort_order(n as usize, &joins, &[]);
        let work = counted() - before;
        assert_eq!(got, vec![(0..n).collect::<Vec<u32>>()]);
        let size = n as usize + joins.len();
        assert!(work >= size / 2, "the counter is live: {work}");
        assert!(work <= 12 * size, "{work} steps for {size}");
    }

    #[test]
    fn duplicate_pairs_are_deduplicated() {
        // {0,1} -> {2} -> {3}, each pair given many times and in both items of
        // the first component.
        let mut order: Pairs = Vec::new();
        for _ in 0..1_000 {
            order.extend([(0, 2), (1, 2), (2, 3), (1, 1)]);
        }
        let c = components(4, &[(0, 1)], &order);
        assert_eq!(c.comp_of, vec![0, 0, 1, 2]);
        assert_eq!(c.count, 3);
        assert_eq!(c.edges, vec![(0, 1), (1, 2)]);
    }

    #[test]
    fn out_of_range_pairs_are_ignored() {
        let got = cohort_order(
            3,
            &[(0, 3), (7, 1), (u32::MAX, 0), (1, 2)],
            &[(0, 9), (9, 0), (5, 5), (2, 0), (u32::MAX, u32::MAX)],
        );
        assert_eq!(got, vec![vec![1, 2], vec![0]]);
    }

    #[test]
    fn empty_input_gives_no_cohorts() {
        assert!(cohort_order(0, &[], &[]).is_empty());
        // Every pair is out of range when there are no items.
        assert!(cohort_order(0, &[(0, 1)], &[(1, 0)]).is_empty());
    }
}
