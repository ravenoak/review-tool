# ADR 0027: Cohorts

Status: Accepted, 2026-12-27 (M1.6)

## Context
M1.5 built the graph: hunks, changed symbols and docs are nodes, and the edges say how they relate (ADR 0024, 0025, 0026). The spec says a reviewer walks the change by cohorts: "connected components over hunk relations", cycles condensed, in an order from definitions to uses. Spike M1.6 (`docs/superpowers/spikes/2026-12-27-m1-6-cohorts.md`, macOS arm64, release builds, public data only) measured which relations make useful cohorts, how often `uses` has cycles, and whether petgraph fits. It read 211 ranges of seven public repositories (12,420 hunks). This ADR holds the decisions and the rulings R88 to R92 (rows in ADR 0018). The plan's "as built" notes of Tasks 41 to 43 record where the build differs from the plan, and the differences are in the sections below.

A cohort only groups hunks for walking. It never collapses, hides or re-labels a hunk, and it changes no hunk id, fingerprint, tier, flag or change kind (ADR 0013, P4).

## Options
What joins two hunks:
1. `moved_from`, `same_edit_as` and `deviates_from` only. Rejected alone: 84 % of the hunks are alone, and the largest component is 36 hunks.
2. Those, plus a shared changed symbol (`defines`). Chosen.
3. Those, plus `uses`, `likely_covers` or `governs`. Rejected: see the numbers below.

What a giant is: more than 50 % of the hunks of a range in one component.

## Decision
- **A cohort joins hunks by `moved_from`, `same_edit_as`, `deviates_from` and `defines` only.** Over the 79 ranges of 10 or more hunks, this gives a giant in 2 ranges (2.5 %), none at 30 or more hunks, and leaves 56 % of the hunks alone. Adding `uses` gives a giant in 34 ranges (43 %), adding `likely_covers` 42 (53 %), adding `governs` 44 (56 %). The root `CLAUDE.md` and `AGENTS.md` of the spike's one repository with docs govern 96 to 100 % of the hunks of every range. Undo: add a relation to the join (R88).
- **`uses` orders cohorts and never joins them.** The order edge runs from the cohort that defines a changed symbol to the cohort of a changed symbol that uses it, only for `uses` edges that are not `inferred`. Of the 210 ranges with a hunk, 18 % have a cycle over all `uses` edges and 3 % over the others, and the 2-cycles the spike read (12 of 35) were same-named methods (`now`, `fold`, `__init__`). A cycle over `inferred` edges would merge unrelated cohorts on a name collision. Undo: include `inferred` edges in the order (R89).
- **A cycle of cohorts condenses into one cohort** (spec line 78). After it, 2 of the 79 ranges of 10 or more hunks hold a cohort over 50 % of the hunks (3 if `inferred` edges order).
- **No petgraph.** `tarjan_scc` is recursive: it overflows on a path of 1,000,000 nodes on a 2 MiB and an 8 MiB stack, and in a debug build at 5,000 nodes, which is the line-hunk cap. `condensation(.., true)` took 9.7 s on a star of 100,000 nodes. petgraph's output depends on the order edges were inserted (400 of 400 random cyclic graphs differed), and the tie-break is ours either way. The own code is about 115 lines with no dependency: union-find, iterative Tarjan, and Kahn with a heap. Undo: add petgraph and call only `kosaraju_scc` and `UnionFind`.
- **A giant is left and reported as it is.** A cap or a split would hide a relation (P4) and break the verifier's recompute. The giants the spike read were one file with one big symbol, which is one place for a reviewer.
- **`governs` and `likely_covers` add no field to a cohort.** A UI reads them from the edges.
- **Singletons are cohorts.** A hunk with no relation is a cohort of 1. A UI may fold them; the model does not.
- **An empty cohort is not allowed.** R92 did not say this. The engine never makes one, and a list of zero hunks has a valid id, so the sum check alone would let one hide a hunk that sits in another list.

### R88, what a cohort is
The vertices are the hunks. Union two hunks when an edge of kind `moved_from`, `same_edit_as` or `deviates_from` joins them, and when each has a `defines` edge to the same `changed_symbol` node. Every hunk is in exactly one component. Provenance does not matter for the join: a `defines` of a header or a decoration is `approximate` and joins too.

### R89, order and condensation
For each `uses` edge whose provenance is not `inferred` (R78 gives a `uses` edge only `approximate` or `inferred`), whose `from` and `to` are `changed_symbol` nodes, with C(S) the component that holds the hunks that define S: when C(to) is not C(from), add the order edge C(to) before C(from). A changed symbol with no `defines` edge has no component, and its edges are skipped. Condense the strongly connected components of this graph; a component of size over 1 becomes one cohort, the union of its members. Cohorts are listed in topological order of the condensed graph, ties broken by the smallest member hunk id (Kahn's algorithm with a min-heap keyed by that id, ids compared as bytes). The code is iterative and has no recursion on input.

As built (Tasks 41 and 42):
- `cohort_order(n, joins, order)` has no `key` parameter and there is no `Order` struct: items are numbered by sorted hunk id, so the index is the key. A pair with an item `>= n` is ignored.
- `cohorts_of(hunk_ids, nodes, edges)` takes ids and not `ModelHunk`s, so a test can call it on hand-made input. It finds hunks and symbols by binary search and uses no hash map. Each hunk that defines a symbol joins the first hunk seen that defines it. An edge end that names no hunk and no node is skipped.
- The work counter is a test-only thread-local fed by one tick for each `find` step, adjacency write, Tarjan step and Kahn step. The one sort and the heap add a log factor that it does not count.
- A cohort lists its members ascending, and its place is decided by its smallest member.

### R90, JSON and id
A top-level `cohorts` array after `hunks` and before `nodes` (spec line 53), always present. Each entry is `{ id, hunks }`. `hunks` is the member hunk ids, sorted ascending as bytes, without repeats. `id` is the lowercase hex SHA-256 over the domain `coh1` followed by the member ids in ascending order, each part framed by its `u64` little-endian length (ADR 0013). The id changes when a hunk joins or leaves, and not when the cohort moves in the list. The array order is the order of R89, so there is no order field.

As built: `analyzer_version` changed because `build.rs` hashes `src/`, with no code of its own. Thirteen CLI model snapshots gained only the `cohorts` array, and one snapshot (`cli__cohorts`) is new. The cross-process test is in `review-cli/tests/cli.rs`, because only that crate can name the built binary.

### R91, bounds
At most one cohort for each hunk. No new cap on `uses` edges: the existing 100,000 per kind bound the work. Union-find, Tarjan and Kahn are linear in hunks plus edges. Order edges are deduplicated. A model with a non-empty `graph.incomplete` gets cohorts that are a lower bound on the joins, with no new field.

As built: the plan said "at most the hunk cap (5,000)". The cap counts line hunks only (ADR 0009). A file with no line hunks has one zero-line hunk, and a model may hold up to `max_changed_files` (250,000) files. So the bound is the number of hunks of the model, and the work at 250,000 hunks is not measured (see Known limits).

### R92, the verifier
New code `graph_cohort`, from the model alone, run last of the model-only checks (after `graph_test_links`, named `graph_coverage` until M1.7). With counts first:
1. The number of cohorts is at most the number of hunks.
2. The lists together hold as many entries as there are hunks (the sum of the lengths, read before any list is walked).
3. For each cohort in order: it is not empty; its id is 64 lowercase hex digits; its list is strictly ascending as bytes; each entry is the id of a hunk of the model and is in no earlier cohort; the id is the hash of its own list.
4. The two ends of a `moved_from`, `same_edit_as` or `deviates_from` edge are in one cohort, and so are all hunks that have a `defines` edge to one changed symbol.

With the sum right, no entry repeated and every entry a hunk, each hunk is in exactly one cohort. The order of the cohorts, and whether a cohort should exist where no edge joins its hunks (a cycle of `uses` makes one), are the recompute's: it rebuilds the model and compares `cohorts` whole, order and ids included. `graph_cohort` reads the model alone. The recompute is the full build from the repository that `check` always runs, so it reads what `check` reads for the other checks and no more.

As built (Task 43):
- The recompute's `first_difference` names `cohorts` after `nodes`, `edges` and `graph`, not before them. The cohorts are built from those, so a forged edge is named before the cohort change it would cause. Task 42 had put the line first, in field order.
- Six existing tests changed, each in one commit with the check. They forge a model by adding an edge that joins hunks or by changing the hunks, so `graph_cohort` now refuses the model before the recompute. Each builds the cohorts that fit its forged model and expects the code it expected before. In `graph_tests.rs` (`with_cohorts`): `an_added_edge_fails_the_recompute` and `the_new_incomplete_codes_are_known_and_a_removed_edge_or_node_fails_the_recompute`. In `tests/conservation.rs` (`refit`): `tampered_fingerprint_is_caught`, `a_degrading_reason_that_the_file_does_not_have_does_not_excuse_it`, `a_diff_budget_claim_on_a_file_that_was_analyzed_is_caught` and `a_line_bound_claim_on_a_file_that_was_analyzed_is_caught`.
- The plan said the recompute "rebuilds the cohorts from the model's own edges and nodes". As built it rebuilds the whole model from the repository and compares it, as it does for every other part of the model. The check is the same and the cost is the one `check` already pays.
- The 10 million cohorts test builds the vector as Rust values (the model has no JSON reader): 10,000,000 entries with an empty id and an empty list, which allocate nothing and use 480 MB. The count is refused before any entry is read.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| Cohorts | at most the hunks of the model | R91. Each hunk is in one cohort. The verifier reads the count first. |
| Hunks | line hunks at most `max_hunks` (5,000); zero-line hunks one for each changed file, at most `max_changed_files` (250,000) | Existing (ADR 0009). The work at 250,000 hunks is not measured. |
| Members of a cohort | no cap; all cohorts together hold the hunks | A cap would split a cohort and hide a relation (P4). |
| `uses` edges | 100,000 in a model (`MAX_SYMBOL_EDGES`), 64 for a node in each direction (`MAX_EDGES_PER_NODE_DIR`) | Existing (ADR 0025). Bounds the order pairs. |
| Order pairs | at most one for each `uses` edge, sorted and deduplicated | R91. A repeated pair adds no information. |
| Work | linear in hunks plus edges, with a log factor for the sorts and the heap | Counted in a test, not timed (I5). |
| Stack | none used | No recursion on input. Guard: a path and a cycle of 100,000 on a 2 MiB thread (a recursive Tarjan overflows there and passes the 5,000 tests). A chain of 5,000 cohorts is an end to end check of the order. |
| Item index | `u32`, clamped at `u32::MAX` | A model cannot hold that many hunks. |
| Verifier: cohorts | at most the hunks, read before any list | `graph_cohort`. |
| Verifier: listed hunks | the sum of the list lengths equals the hunks, saturating, before any entry | `graph_cohort`. A flood of a million entries in one list is refused by the sum. |
| Verifier: id | 64 bytes, checked before any hash | `graph_cohort`. An id of a megabyte is refused by its length. |
| Verifier: sets | one set and one map of at most the hunks of the model, built after the sum; a map from changed symbol to its first definer, at most the edge cap; one list of members for each cohort | `graph_cohort`. |
| Verifier: edges | the edge cap of `graph_edge_count` and `graph_span`, which run first | One pass over the edges. |

## What a cohort does not mean
- A cohort says its hunks relate by a join edge (`moved_from`, `same_edit_as`, `deviates_from`) or by one changed symbol that each of them defines. It says no more.
- It does not say the hunks should be reviewed in one sitting, in one order, or by one person.
- It does not say they are safe together, or that reading one tells you about another.
- It does not say one hunk caused another. A cohort made by a cycle of `uses` joins hunks that no edge joins.
- The order of cohorts says a defining cohort is listed before the cohort of a changed symbol that uses it by name. It is advice for a walk, not a proof that one needs the other.
- A cohort of 1 says the engine found no relation. It does not say the hunk is independent.
- A large cohort is one place to look. It says nothing about risk.

## Known limits
Each limit has an issue.
- **Giants are left and reported (#125).** The spike found a giant in 2 of 79 ranges of 10 or more hunks with the chosen join, and in 3 of 79 after condensation. Each giant read was one file with one large symbol. A cap or a split is rejected (P4, the recompute).
- **`uses` by name can order wrongly (#126).** A call by a bare name matches every changed symbol of that name. A method call is `inferred` and orders nothing, so the order misses real uses. A same-named pair that both change can still order wrongly through an `approximate` edge, and a cycle of them condenses into one cohort.
- **No join through `uses`, `likely_covers` or `governs` (#127).** `governs` and `likely_covers` are for the UI to show beside a cohort. "Join by `uses` under a hub cap" is not built: a cap of 1 or 2 users removed the giants in the spike, but it also brought the share of lone hunks back to about 50 %, and a cap tuned on seven repositories is not a rule to ship.
- **Rust and Python only (#128, #101).** Symbols exist for these two languages. A hunk of another language has no `defines` edge, so it is in a cohort only through `moved_from`, `same_edit_as` or `deviates_from`, or alone.
- **The order is advice (#129).** The model-only check cannot see the order, a cycle, or a cohort made by one. The recompute does.
- **`graph.incomplete` makes cohorts a lower bound (#130).** A cut `uses` or `defines` stage drops edges, so fewer hunks join. 49 of 210 spike ranges (the large ones) had a cut stage. The giants did not come from them, but the joins are undercounted there.
- **One-symbol rewrites make the largest cohorts (#131).** Hunks of one symbol join, so a rewrite of one large function is one cohort of many hunks.
- **A small sample (#132).** Seven repositories and 211 ranges, one commit window each, the largest range 1,613 hunks. The largest model the engine accepts is not measured. Only one repository has docs that govern.
- **The spike measured shape and not use (#132).** Size, giants and lone hunks are numbers. Whether a reviewer walks a change better by cohorts is not measured.
- **Work at 250,000 hunks is not measured (#133).** The bound is linear and the 5,000-hunk case is tested.
- **"Join by `uses` under a hub cap" (#127) and "annotate a cohort with its docs and tests" (#134).** The second is UI work (M2).

## The verifier
See R92 above. `check_cohort`, in `verify/graph_checks.rs`, is called last by `independent_checks`. Each rule has a forged-model test that names it and fails when the rule is removed, and the recompute tests below it show what the model-only check leaves out: a cohort moved in the list, two cohorts swapped against the order of a `uses` edge, two cohorts merged, and a cohort made by a cycle split in two each fail it with `recompute (cohorts)`.

## Consequences
The model gains `cohorts`, so `analyzer_version` changes and every CLI model snapshot gains the array. The testkit scenario `cohorts` is in both registries. The pure core adds no dependency. `Cargo.lock` is unchanged. No build-time code runs.

Risks:
- A cohort can read as a unit of review. The section above says it is not one.
- The giants of the spike are one repository's shape; another repository may differ.
- A cohort of a cycle has no edge that explains it. A UI that shows "why" must say "a cycle of `uses`".
- The verifier reads the cohorts but not their order, so the recompute carries that check, and `check` builds the model twice.

## Undo
Stop emitting `cohorts`, drop `graph_cohort`, and remove `cohorts.rs`. Each decision names its own undo above (join by another relation, order by `inferred` edges, add petgraph).
