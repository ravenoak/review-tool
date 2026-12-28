# M3 spike B: clause units and matching (findings)

Date: 2026-12-27. Machine: Apple M1 Max, macOS 26 (Darwin 25.6.0), arm64, Rust 1.100.1, comrak 1.4.0 (default features off), unicode-segmentation 1.14.0. Branch `m3-governance`, from `main` at `26d6214`. No product code changed. The prototype is a scratch crate outside the repo.

"Measured" means a program printed the number. REC marks a recommendation. GUESS marks a claim with no direct measurement. NOT MEASURED marks what I did not run. Counts come from the commands in the last section.

**Read this first.** Eight findings.

1. **Three units.** Section (a heading and what follows it), block (a leaf block: paragraph, table row, code block, HTML block, link definition, front matter), sentence. A block is the clause and the node. A section is a node too. A sentence is an evidence span inside a block pair, and a node never. In this data 44 to 71 percent of leaf blocks (by group) sit inside a list item, so a list item is not a unit. Its paragraphs are.
2. **The order of passes decides the quality.** (1) Sections with equal subtree hash, biggest first. (2) Blocks with equal normalized text: same heading path, then unique on both sides. (3) Sections that correspond by votes (a renamed heading), by path, and by children. (4) Equal-text duplicates, inside corresponding sections. (5) Label pairs (`**Label.**` lead-in or first table cell). (6) Similar blocks (Dice at 0.5), inside corresponding sections, then anywhere. (7) Sentences, only on blocks that nothing matched. Over 2,055 real file pairs the passes matched 531,029 blocks by section hash, 47,067 by exact text and 3,019 by similarity or label, and left 450 base and 3,597 head blocks unmatched.
3. **Match on section correspondence, and use the heading path as a hint.** A literal "same heading path text" rule calls 8,518 of 581,115 block pairs cross-path (1.5 percent overall, 18 percent in this repo's own ADRs and root docs, because ADR 0018's H1 carries a changing range "(R0 to R92)"). With section correspondence 552 remain. In heading mutations over 200 documents the correspondence put 2,554 of 2,555 untouched blocks back in place after a one-word rename and all 45,036 after a parent rename.
4. **Token-set Dice is the measure.** On real pairs it accepts a superset of normalized token Levenshtein (0 pairs only Levenshtein accepts, 150 only Dice accepts, mostly paragraphs that grew), and it costs 26 times less work on 1,500 blocks of 120 tokens (7.5 M against 198 M units). 3-gram shingle Jaccard is too strict: at 0.5 it accepts 1,683 of the 3,009 real pairs that Dice accepts, and it misses 42 of 414 one-word edits at 0.6. Threshold 0.5.
5. **Rates, with the sample caveat.** At Dice 0.5, I read 59 pairs: 2 wrong, 3 borderline. In 2,898 mutants (7 operations, 150 documents, 3 seeds) there were 3 false pairs among 828 deleted or unrelated inserted paragraphs (0.4 percent) and 0 wrong pairs among 2,070 edits and moves. Misses: about 37 percent of 32 near-miss unmatched blocks I read (Dice 0.3 to 0.5) were true matches. The sample is small, and one reader judged it. The false rate has a wide interval (2 of 59: 0.9 to 11.7 percent, Wilson).
6. **Two quadratic loops found and fixed.** A scan over already-claimed duplicate sections cost 0.239 s at 30,000 identical sections (0.011 s after a queue). A scan over already-claimed identical sentences cost 2.2 s at 100,000 (0.076 s after). Neither showed in the work counter until I added `scan_steps`. After the two fixes no case of 24 grows faster than n log n in the counter.
7. **Bounds.** Proposed: 20,000 clauses (blocks plus sections) per side, 50,000 sentences per side for the sentence pass, 64 Mi work units per file pair (256 Mi per model). The real maximum is 966 blocks, 544 sections and about 150,000 units. A file over a bound keeps its plain diff and is listed with `clause_budget_exceeded`.
8. **Surprises.** (a) My first kind gate (paragraph never pairs with HTML or code) caused about 20 of the 112 unmatched blocks I read: `<!-- Tell us what happens instead. -->` against `Tell us what happens instead.` scored 1.000 and stayed unmatched. One class of text-like kinds fixed it. (b) Sentence moves between blocks are nearly absent: 26 sentence pairs over 2,055 file pairs, against 560 block moves. Sentences are an edit-detail unit. (c) A hostile 1 MiB document nests 500,000 block quotes and my iterative walk handled it in 85 ms and 88 MiB, with no stack use.

---

## Data

Public data only. The record names no private repository.

| Repo | Ranges that touch Markdown | File pairs (modified) | Added files | Deleted files |
|---|---|---|---|---|
| review-tool, merged PRs (`git log --first-parent --merges origin/main`, base = first parent, head = merge) | 18 | | | |
| review-tool, non-merge commits (base = first parent) | 140 | 319 (both kinds, distinct blobs) | 74 | 0 |
| ripgrep, fd, itertools, flask, requests, rich: newest 400 first-parent commits that touch `*.md` (base = first parent) | 400, 400, 33, 24, 159, 400 | 451, 414, 39, 14, 158, 660 | 29, 8, 3, 13, 16, 26 | 16, 1, 0, 7, 3, 2 |
| **Total** | **1,574 ranges** | **2,055 distinct (base blob, head blob) pairs** | 169 | 29 |

- **The brief expected hundreds of merged PR ranges in this repo.** `main` has 20 merges (19 on the first-parent line). I added every non-merge commit that touches a `.md` file (140 ranges, each `c^1..c`). Both kinds are in the totals above. A PR range of this repo changes files that no commit alone changes in the same way, so the two kinds are different samples.
- **The six public repositories** are the ones named in `2026-12-27-m1-6-cohorts.md`, cloned with `git clone --filter=blob:none --no-tags` (public GitHub only), then `git sparse-checkout set '*.md'` and `git backfill` so every Markdown blob in history is local. Nothing from the clones was run. Their `.md` files: README (and its translations), CHANGELOG, CONTRIBUTING, FAQ, GUIDE, issue templates, release checklists, `docs/*.md` where present. flask and requests keep most docs in `.rst`, so they give little (flask 14 modified pairs).
- **Extraction** is `scripts/extract.py` (python3 with `-I`, `git diff-tree --raw -z`, `git cat-file --batch`, `GIT_NO_LAZY_FETCH=1`). 2,167 blobs, 69 MiB, 0 missing, 0 not UTF-8.
- **Groups for the size tables.** `public-6` (1,846 distinct document versions), `rt-governance` (this repo's ADRs and root docs: `AGENTS.md`, `CLAUDE.md`, `CONSTITUTION.md`, `README.md`, `SECURITY.md`, `BACKLOG.md`, `docs/adr/*`; 236 versions), `rt-specs-plans-spikes` (the spec, plans and spikes: 85 versions).
- **Bias.** The six public repositories are mostly READMEs and CHANGELOGs, not governance. This repo is the only governance corpus, and it is agent-written, short and table-heavy. The spec and plan files are long. The data says nothing about other people's `AGENTS.md` or `CLAUDE.md` files.

---

## Q1. Units

### Definitions (what the prototype does)

- **Parse.** `comrak::parse_document` with table, strikethrough, tasklist and footnotes on, front matter `---` on, and `parse.leave_link_reference_definitions` on (otherwise a link definition vanishes from the tree, and that hides a changed line). `sourcepos` gives 1-based lines. My walk is an explicit stack (no recursion).
- **Section.** A heading (ATX or setext, at any nesting) and the blocks until the next heading. The root section (index 0, empty path) holds blocks before the first heading, or the whole document if it has no heading. A heading closes every open section of the same or a higher level. `path_key` = hash of the parent's `path_key` and the heading text, lower-cased and whitespace-collapsed (`key`). The level is not in the path.
- **Block (clause).** A leaf block: `Paragraph`, `TableRow`, `CodeBlock`, `HtmlBlock`, `FrontMatter`, `LinkReferenceDefinition`. Normalized text = inline text with canonical markers, whitespace collapsed to single spaces, case kept (`**`, `*`, `~~`, backticks, `[text](url "title")`, `![`, footnote refs, a `[x] ` or `[ ] ` prefix for a task item, cells joined by ` | `). A link target, a checkbox and an emphasis change are text changes, so nothing hides. `ListItem` and `BlockQuote` are containers: a block keeps a flag for them and a depth, and is the unit.
- **Sentence.** `split_sentence_bound_indices` on a paragraph block's normalized text, trimmed, empty pieces dropped. Only paragraph blocks split. Table rows, code, HTML and headings are atomic.
- **Unit tests** (14, `tests/units.rs`, pass in debug): no heading gives one root section, an empty heading `#` is a section with an empty key, setext, a level jump nests (`#` then `###`), duplicate headings share a path key and differ in subtree hash, a heading in a quote is still a section, a link definition is a block, the task checkbox and a link target change the text, a table gives two blocks and one uncovered delimiter line, `e.g.` does not split a sentence.

### Counts (per document version; `out-stats.txt`, release build)

| metric | public-6 median / p99 / max | rt-governance median / p99 / max | rt-specs-plans-spikes median / p99 / max |
|---|---|---|---|
| bytes | 22,065 / 86,752 / 95,879 | 10,631 / 72,976 / 75,633 | 31,381 / 208,515 / 208,528 |
| lines | 555 / 2,359 / 2,417 | 52 / 168 / 171 | 297 / 822 / 822 |
| sections (headings) | 28 / 531 / 544 | 7 / 17 / 17 | 21 / 62 / 62 |
| leaf blocks | 174 / 941 / 966 | 32 / 125 / 127 | 187 / 528 / 528 |
| sentences (paragraph blocks) | 200 / 862 / 986 | 60 / 270 / 275 | 254 / 1,402 / 1,403 |
| list items (container) | 32 / 752 / 772 | 14 / 77 / 78 | 99 / 401 / 401 |
| blocks per section | 1 / 33 / 246 | 2 / 73 / 102 | 4 / 39 / 49 |
| block text bytes | 71 / 405 / 1,945 | 190 / 2,019 / 3,346 | 231 / 1,724 / 7,245 |
| sentences per paragraph block | 1 / 4 / 10 | 2 / 12 / 24 | 2 / 11 / 15 |
| sentence bytes | 72 / 224 / 1,552 | 70 / 346 / 953 | 88 / 835 / 1,383 |
| max container depth | 3 / 5 / 5 | 3 / 5 / 5 | 5 / 5 / 5 |

Other counts:

- **Leaf blocks by kind**, public-6 (557,922 blocks): paragraph 484,041, link definition 44,661 (rich's CHANGELOG), code 21,390, HTML 6,120, table row 1,663, front matter 47. rt-governance (10,724): paragraph 6,830, table row 3,885, code 9. rt-specs (18,938): paragraph 17,566, table row 1,318, code 53, HTML 1.
- **Inside a list item:** 393,918 of 557,922 (71 percent) public, 4,764 of 10,724 (44 percent) governance, 13,501 of 18,938 (71 percent) specs. **Inside a block quote:** 102, 0, 43.
- **Headings by level**, public-6: 15,049 H1, 77,393 H2, 96,482 H3, 749 H4. Documents with no heading: 61 of 1,846 (public), 1 of 236, 0 of 85. Duplicate heading text under one parent: 1,529 extra copies public (a CHANGELOG repeats `Bugfixes`), 0, 0. Heading level jumps (child level more than parent plus 1): 2,273, 0, 3. Empty headings: 0 in all three (the unit test covers one).
- **Lines no unit covers** (non-blank lines inside no leaf block and no heading): 559 of 1,546,040 lines public, 105 of 15,463 governance, 444 of 31,581 specs. They are `---` rules, table delimiter rows and the like. They stay in the line diff (I1). The clause view must not drop them: a hunk that touches no clause span is shown as such.
- **Not seen:** a block over 4 KiB of text in a real document except one (specs, 7,245 bytes).
- **Cost to build the units** (parse plus unit walk): 4,110 document versions in 2.2 to 3.6 s release (0.5 to 0.9 ms each), 30 s debug. The matcher itself took 0.2 to 0.33 s release and 1.9 s debug for the 2,055 pairs (0.1 to 0.16 ms a pair). Another spike measures comrak.

### What a "clause" is (REC)

- **Node (can be an edge end, has an id, has a path and a span):** `section` (the heading line, its level and its path) and `block` (one leaf block).
- **Evidence span (not a node):** a sentence. It lives inside the edge of a block pair, as a character range in the block's normalized text plus the block's line span. For P6 the reviewer opens the block's lines and sees the sentence in them.
- **Why not a sentence node:** 3,019 fuzzy block pairs hold 3,515 exact, 2,998 edited, 238 removed and 599 added sentences, and 1 sentence reordered. A sentence is the unit of an edit and never of a move (below). Making each one a node adds 580,000 nodes over the corpus for no matching use.
- **Why a block is the clause:** it is what a reviewer reads as one rule. Median 71 bytes (public) to 231 bytes (specs). A list item that has two paragraphs gives two clauses, and the nested items give theirs.
- **Open point:** a list item with a nested list holds its text in one paragraph block and the children in other blocks. The items have no node of their own. The `container` flag and `depth` carry the list structure. A change that only re-indents a nested list changes depth and nothing else. I did not measure how often.

---

## Q2. The matching algorithm

### Order of passes (what the code does; every step is deterministic)

| # | Pass | Rule | Cost |
|---|---|---|---|
| P0 | `section_exact` | A section whose subtree hash (heading key, the blocks' text hashes in order, the children's hashes) equals one in head, largest subtree first. Same path first. Otherwise pair only if the hash occurs exactly once on each side. A pair claims the whole subtree, section by section and block by block. | sort S by size; a queue for each (hash, path) |
| P1a | `block_exact_same_path` | Equal normalized text, same `path_key`, in document order. | sort B within each hash group |
| P1b | `block_exact_unique` | Equal text, exactly once left on each side. | O(B) |
| S | section correspondence | Votes: a head section and a base section that share exact block pairs correspond if the shared blocks are at least half of the smaller section. Then equal `path_key`, in order. Then **children**: a parent with no body of its own pairs through its paired children (at most 8 rounds). | O(P log P) |
| P1c | `block_exact_in_section`, `block_exact_ambiguous` | The duplicates left over pair first inside corresponding sections, then by document order (flagged ambiguous). | O(B) |
| L | `label_in_section` | A table row's first cell, or a paragraph's `**Lead-in.**`, unique on both sides inside a pair of corresponding sections, and Dice at least 0.15. | O(B) |
| P2a | `similar_in_section` | Candidates inside corresponding sections: all pairs if at most 1,024 for the section pair, else a window of 4 each side by relative rank. Score, keep at least the threshold, sort by (score desc, same section, position distance, ids), take greedily. | O(B * 9 * k) |
| P2b | `similar_elsewhere` | The rest: candidates from an inverted index on tokens with at most 32 postings (top 6 by shared tokens) plus the window. Same threshold. | O(B * (6 + 9) * k) |
| M | moves | A pair whose sections do not correspond is `moved`. Inside one section pair, pairs off the longest increasing run (patience, O(n log n)) are `reordered`. Section pairs get the same two marks against the parent correspondence. | O(P log P) |
| P3 | sentence pass | On paragraph blocks no block pass matched: exact sentences by hash (a queue each), then rare-token candidates. Inside matched block pairs, `align_pair`: exact by hash, a longest run for reorders, then Dice inside each gap. | O(S) |

"Section and paragraph moves are found before sentence moves" holds by construction: P3 reads only what P0 to P2 left. Exact text moves (P1b) come before similar moves (P2b), and moves inside the same document are found before sentences.

The kind gate lets paragraph, HTML block, link definition and code block pair with each other (one text-like class). Table rows pair only with table rows, front matter only with itself. Section pairs and block pairs carry `via` and `score`. The sort key of every list is total, a `HashMap` is only looked up or its entries are sorted before use, and the output digest over the whole corpus (pairs, section pairs, leftovers, passes, scores and move marks) was identical in 3 release processes and 1 debug process (`a1adbd0ed8366b0d`; the std hasher seed differs per process, and the debug run took 40 s to parse and 2.6 s to match).

### What each pass matched (2,055 file pairs, 2,055 x 2 documents; Dice 0.5)

| Pass | all (581,565 base / 584,712 head blocks) | rt-governance (10,827 / 11,138) | public-6 (551,206 / 553,187) |
|---|---|---|---|
| `section_exact` | 531,029 | 4,700 | 509,335 |
| `block_exact_same_path` | 44,046 | 4,019 | 37,707 |
| `block_exact_unique` | 2,991 | 1,754 | 1,213 |
| `block_exact_in_section` | 22 | 0 | 22 |
| `block_exact_ambiguous` | 8 | 0 | 8 |
| `label_in_section` | 9 | 3 | 0 |
| `similar_in_section` | 2,566 | 289 | 2,105 |
| `similar_elsewhere` | 444 | 28 | 414 |
| unmatched base / head | 450 / 3,597 | 34 / 345 | 402 / 2,383 |
| moved to another section | 560 | 28 | 530 |
| reordered inside a section | 37 | 0 | 37 |
| sentence pass (exact / similar / left base / left head) | 9 / 17 / 483 / 5,841 | 0 / 2 / 69 / 825 | 6 / 13 / 388 / 2,543 |
| sections paired / base / head | 192,731 / 192,930 / 193,505 | 1,695 of 1,723 base | |
| sections paired by merkle / votes / path / children | 188,448 / 3,296 / 2,534 / 507 | 1,202 / 444 / 255 / 28 | |
| section pairs with different heading text, level, path | 588, 46, 3,326 | 28, 0, 140 | |
| docs with ambiguous exact pairs | 4 | 0 | 4 |

Most of the corpus is unchanged text that P0 and P1a claim at no cost. The part a reviewer sees is the last six rows: about 3,000 fuzzy pairs, 4,047 unmatched blocks, 600 moves. (Governance docs only: 317 fuzzy pairs, 379 unmatched, 28 moves, over 10,827 blocks.)

The sentence pass found 26 sentence pairs in all. Inside the 3,019 fuzzy block pairs, 1 sentence changed place. REC: keep P3 as a small pass at the end, and say in the ADR that sentence moves are rare in real data.

### Measure comparison

Same candidate sets, same passes. Tokens are lower-cased Unicode words. Dice and shingles run on sorted hash sets, and above 128 distinct values on a bottom-128 sketch.

| Measure | Real pairs (3,097 found at Dice 0.3) accepted at 0.5 | Mutants, wrong or missed | Work, 1,500 blocks of 120 tokens |
|---|---|---|---|
| token-set Dice | 3,009 | best (below) | 7.5 M units, 0.034 s |
| normalized Levenshtein on tokens | 2,859 (0 not accepted by Dice) | similar, a bit more misses on `EditMed` | 198 M units, 0.375 s (194 M DP cells) |
| 3-gram shingle Jaccard | 1,683 | misses 42 of 414 one-word edits at 0.6 | 7.5 M units, 0.049 s |

Mutants (`mutants.rs`, 150 documents, 3 seeds, 2 instances of each of 7 operations per document and seed, so 414 per operation; truth is known): `Edit1` one word replaced, `EditMed` 15 percent replaced and 25 percent deleted, `EditHeavy` half replaced, `Move` the paragraph moved unchanged to another section, `MoveEdit1` moved and one word replaced, `Delete`, `InsertUnrelated` (a paragraph of another repository). Cells are correct / wrong pair / missed. Untouched blocks (46,845): 0 unpaired in every setting.

| Dice theta | Edit1 | EditMed | EditHeavy | Move | MoveEdit1 | Delete (false pair) | InsertUnrelated (false pair) |
|---|---|---|---|---|---|---|---|
| 0.3 | 414/0/0 | 414/0/0 | 414/0/0 | 414/0/0 | 405/3/6 | 7 | 3 |
| 0.4 | 414/0/0 | 414/0/0 | 413/0/1 | 414/0/0 | 410/1/3 | 4 | 1 |
| **0.5** | 414/0/0 | 410/0/4 | 397/0/17 | 414/0/0 | 413/0/1 | **2** | **1** |
| 0.6 | 414/0/0 | 387/0/27 | 265/0/149 | 414/0/0 | 414/0/0 | 0 | 0 |
| 0.7 | 414/0/0 | 231/0/183 | 59/0/355 | 414/0/0 | 411/0/3 | 0 | 0 |
| 0.8 | 411/0/3 | 35/0/379 | 6/0/408 | 414/0/0 | 396/0/18 | 0 | 0 |

(The Delete and Insert columns count blocks wrongly paired out of 414. The same run for the other two measures: Levenshtein at 0.4 gives `EditMed` 404/0/10, `EditHeavy` 404/0/10, 1 false pair on Delete, 0 on Insert, and at 0.5 gives 388/0/26, 381/0/33, 0 and 0. Jaccard at 0.3 gives `EditMed` 45/0/369 and at 0.4 gives `Edit1` 409/0/5, `EditMed` 12/0/402. Full tables: `mutants.out` in the scratch directory.) Mutants are an easy test: the false pairs they can produce are only between a deleted paragraph and an inserted one, and real prose has many more look-alike neighbors (list items, table rows, badges). The real-data reading below is the harder evidence.

### Threshold by reading (θ=0.3 run; 85 fuzzy pairs, bands of Dice)

I read every pair as "same clause, reworded or changed" (Y), "a different clause" (N) or "borderline" (?). One reader.

| Dice band | read | Y | N | ? | population over the corpus (θ=0.3 run) |
|---|---|---|---|---|---|
| 0.3 to 0.4 | 11 | 6 | 3 | 2 | 40 |
| 0.4 to 0.5 | 15 | 12 | 2 | 1 | 48 |
| 0.5 to 0.6 | 15 | 13 | 1 | 1 | 73 |
| 0.6 to 0.7 | 22 | 21 | 0 | 1 | 106 |
| 0.7 to 0.8 | 13 | 11 | 1 | 1 | 179 |
| 0.8 to 1.0 | 9 | 9 | 0 | 0 | 2,633 |

Below 0.5, 5 of 26 are wrong (19 percent, 31 percent with the borderline ones). At 0.5 and above, 2 of 59 (3.4 percent; 8.5 percent with borderline). A population-weighted estimate for 0.5 and above is 0.6 percent (about 19 wrong pairs in 3,071), and I trust it to within a factor of 5 either way. 15 more exact moves, reorders and ambiguous pairs: text equal, so the pair is right, whatever the move label means. I did not use Levenshtein or Jaccard bands to pick the threshold.

Why 0.5 and no "far" penalty: all three wrong pairs found in `similar_elsewhere` had Dice 0.34 to 0.46, and five right ones had 0.50 to 0.57. A stricter far threshold would have lost those five and dropped no wrong pair that 0.5 keeps.

### Samples (quotes are from the public repositories named; ellipses cut text)

Matched, right (Y):

| Repo and file | Base | Head | Dice |
|---|---|---|---|
| review-tool, spec | `**Corpus.** Fixtures are synthetic. Real changes run only from ...` | `**Corpus.** ... Real changes run only on the owner's machine, by \`task corpus\`, from ...` | 0.441 |
| fd, README.md | `Colorized terminal output (same as *ls*).` | `Uses colors to highlight different file types (same as *ls*).` | 0.375 |
| requests, README.md | `Requests is the one and only HTTP library for Python that is safe for human consumption.` | `**Requests** is an elegant and simple HTTP library for Python, built for human beings.` | 0.592 |
| ripgrep, RELEASE-CHECKLIST.md | `Run \`ci/build-deb\` locally and manually upload the deb package to the release.` | `Run \`git checkout $version && ci/build-and-publish-deb $version\` on a Linux system ...` | 0.344 |
| rich, CHANGELOG.md | `Officual Py3.10 release` | `Official Py3.10 release` | 0.666 |
| itertools, README.md | `toml [dependencies] itertools = "0.12.1"` | `... "0.13.0"` | 0.750 |
| requests, CONTRIBUTING.md | `Read our [Contributor's Guide](http://docs.python-requests.org/...)` | `... (https://requests.readthedocs.io/...)` | 0.761 |
| rich, README.es.md | `![syntax](https://github.com/textualize/rich/raw/master/imgs/syntax.png)` | `... /raw/main/imgs/syntax.png)` | 0.888 |
| review-tool, ADR 0024 | `**The cut and the rule.** After \`move_items\`, exactly-once holds over the kept items only ...` | `**The cut and the rule.** After \`move_items\` no \`moved_from\` edge exists ...` | 0.500 |
| review-tool, spec (label pass) | `Schema \| \`schemars\` 1.2 \| M1 \|` | `Schema \| \`schemars\` \`=1.2.3\`, derive only (ADR 0028) \| M1.7 \|` | 0.333 |
| review-tool, spec (label pass) | `Graph \| \`petgraph\` 0.8 \| in memory only \|` | `Graph \| none (own code, ADR 0027) \| M1.6 found ... \|` | 0.260 |
| rich, README.cn.md | a Chinese paragraph reworded (`[Rich API](...) 可以很容易的在终端输出...`) | the same paragraph, rewritten | 0.697 |

Matched, wrong (N) or borderline (?):

| Repo and file | Base | Head | Dice | Verdict |
|---|---|---|---|---|
| ripgrep, CHANGELOG.md | `[PERF #3184](...): Improve performance of large values with -A/--after-context.` | `[BUG #3194](...): Fix a regression with --line-buffered ...` | 0.375 | N (two list items with the same shape) |
| ripgrep, grep/README.md | `This is a *library* that provides grep-style line-by-line regex searching ...` | `This crate provides a \`pcre2\` feature (disabled by default) ...` | 0.341 | N |
| fd, README.md | `bash fd -t d -x chmod -wx` | `bash fd -e zip -x unzip` | 0.461 | N (two code examples) |
| fd, README.md | `A search in my home folder with ~150.000 subdirectories and ~1M files ...` | `Now let's try the same for \`fd\`. Note that \`fd\` *always* performs a regular expression search ...` | 0.520 | N, in section |
| rich, bug_report.md | `You may find a solution to your problem in the [docs](...) or [issues](...)` | `[ ] I've checked [docs](...) and [closed issues](...)` | 0.476 | N |
| review-tool, ADR 0012 | `The inputs the Decision names that do not exist yet (parse budget, ...) are not hashed ...` | `Inputs 6 to 8 are \`include_bytes!\` in \`model.rs\` ...` | 0.743 | N |
| review-tool, ADR 0017 | `\`diff_budget_exceeded\` is trusted like \`hunk_cap_exceeded\` and checked by the recompute only ...` | `Which file spends the cap, and the byte count of \`diff_budget_exceeded\`, need the line diff ...` | 0.511 | ? same topic, rewritten |
| review-tool, ADR 0021 | `an exact rename into the name from another name whose blob the tool did not read ...` | `an exact rename into the name with an empty baseline ...` | 0.677 | ? |
| fd, README.md | `/Users/fd_user/fd_examples/sub_dir/more_dir/...` (a listing) | `> fd test sub_dir sub_dir/more_dir/...` (a listing) | 0.782 | ? |

Unmatched (final configuration):

| Repo and file | Block | Best other block | Dice | Verdict |
|---|---|---|---|---|
| fd, README.md | `bash ❯ alias as-tree='tree --fromfile'` | `[\`as-tree\`]: https://github.com/jez/as-tree` | 0.400 | right to leave |
| rich, CHANGELOG.md | `[Unreleased]: https://github.com/.../compare/v11.0.0...HEAD` | `[0.3.2]: https://github.com/.../v0.3.2...v0.3.3` | 0.625 | right (link definitions for different releases) |
| rich, README.pt-br.md | `Por favor use esse recurso com sabedoria.` | `Please use this feature wisely.` | 0.166 | right (a translation is another document) |
| ripgrep, CHANGELOG.md | `[BUG #1064](...): Fix inner literal detection ...` | none | 0 | right (new item) |
| review-tool, plan | `A hunk flood: 5,000 hunks that all pair or group ...` | none | 0 | right |
| ripgrep, GUIDE.md | `gitignore globs (including global and repo-specific globs).` | `\`.gitignore\` globs (including ...). This includes \`.gitignore\` files in parent directories ...` | 0.411 | **miss** (a clause that grew) |
| fd, README.md | `... or with MacPorts:` | `You can install \`fd\` with MacPorts:` | 0.444 | **miss** |
| fd, README.md | `![Demo](https://cdn.rawgit.com/sharkdp/fd/0af3adc/screencast.svg)` | `![Demo](./screencast.svg)` | 0.444 | **miss** |
| review-tool, ADR 0028 | `Each limit has an issue (the numbers are filled in when the issues are filed).` | `Each limit has an issue. The limits of the test-only validator are #153 ...` | 0.368 | **miss** |
| review-tool, spec | `\`raw\` reads the two blobs of each file ...` | the same sentence plus 2 more | 0.329 | **miss** (containment) |
| flask, ISSUE_TEMPLATE.md | `<!-- Tell us what happens instead. -->` | `Tell us what happens instead.` | 1.000 | **miss in the first version** (kind gate), fixed |

### Reading ledger and honest rates

- **Matched pairs read:** 85 fuzzy (72 Y, 7 N, 6 ?) and 15 exact moves, reorders and ambiguous pairs (all right as text). 100 in all.
- **Unmatched blocks read:** 112 in the first configuration (kind gate on, no label pass): 7 + 13 of them were true matches the gate refused (20), 1 more the label pass fixed, and about 91 were right to leave. With a +0.1 cross-kind penalty (the second configuration) 13 unmatched blocks had Dice 0.5 or more (5 head, 8 base): 9 were true HTML-against-paragraph misses, which the final configuration (no penalty) matches, and 4 were link definitions of different releases, right to leave. In the final configuration I read 32 unmatched blocks with Dice 0.3 to 0.5 (13 head and 19 base: 12 true misses, 20 right to leave), and the rest of the first 112 below 0.3 (about 55, all right to leave except translations that cannot match).
- **False-match rate:** at Dice 0.5, 2 of 59 pairs I read were wrong (3.4 percent, Wilson 95 percent interval 0.9 to 11.7), 5 of 59 (8.5 percent) if the borderline ones count. The stratified estimate over the corpus is about 0.6 percent, a weak figure. In the mutants: 3 of 828 (0.4 percent) for Delete and InsertUnrelated at 0.5 and 0 of 2,070 for the other five operations.
- **Missed-match rate:** the near-miss pool (Dice 0.3 to 0.5, unmatched) is 204 blocks (91 base, 113 head). At 12 of 32 true, about 75 true misses, which is 2.4 percent of the 3,100 fuzzy relations (1.4 to 3.6 percent by the interval of 12 of 32). Below 0.3: 0 of about 55 read. The mutant misses at 0.5 are 4 of 414 for `EditMed`, 17 of 414 for `EditHeavy` and 1 of 414 for `MoveEdit1`.
- **A miss shows as "removed" plus "added". A false match shows as one "changed" pair that is two unrelated clauses.** The first is the cheaper error. Both leave every line visible in the hunks, and the pair is a label over them (P4). That is why the threshold leans to precision.
- **What I did not do:** a second reader, an inter-rater check, any ground truth for "same clause" that is not my reading, or reading of the pairs found only at θ=0.5 by the cross-kind rule beyond the 4 above.

### Measures I tried and left out

- **Containment** (`|A and B| / min(|A|,|B|)` at least 0.9, at least 6 tokens): +7 pairs (6 right, 1 wrong) over 3,019. It would catch a clause that grew by a sentence. YAGNI for now. The sentence pass finds the grown clause as a sentence match and costs no extra measure.
- **A "far" threshold:** see above, it lost five true pairs for no gain.
- **The cross-kind penalty (+0.1):** lost 4 true pairs at 0.5 to 0.6 and removed no wrong one, so it is 0.
- **Label pass threshold 0.15:** 9 pairs in all, 3 in governance docs, all right (the labels are `**Corpus.**`, `**The cut and the rule.**`, a table row first cell). The pass is cheap and fits governance documents, which are full of bold lead-ins and tables. REC: keep it.

---

## Q3. Heading changes

How the algorithm treats each case, with the measured result. `headmut.rs` edits real documents (200 documents, 3 seeds; "blocks" are untouched body blocks of the affected sections, "correct" is paired to the block at the right line).

| Case | Instances | Blocks | Correct | Wrong | Missed | Section pairs found |
|---|---|---|---|---|---|---|
| Rename one heading by one word | 450 | 2,555 | 2,554 | 1 | 0 | 449 of 450 |
| Rename one heading to an unrelated title | 450 | 2,522 | 2,522 | 0 | 0 | 450 of 450 |
| Rename a parent (all descendants get a new path) | 279 | 45,036 | 45,036 | 0 | 0 | 21,355 of 21,355 |
| Move a section (with children) before another heading of the same level | 435 | 2,986 | 2,986 | 0 | 0 | 449 of 449; 435 marked moved or reordered |
| Demote a subtree (`##` becomes `###` all through) | 450 | 4,245 | 4,245 | 0 | 0 | 707 of 707 |
| Promote one heading (`###` to `##`) | 410 | 2,049 | 2,049 | 0 | 0 | 410 of 410 |
| Delete a heading line (its body joins the section before it) | 450 | 3,110 | 3,110 | 0 | 0 | the body blocks are `moved` 578 times, as they should |
| Remove one of two duplicate headings with the same text | 9 | 12 | 12 | 0 | 0 | 9 of 9 |

- **REC for "how to match a path when the heading itself changed":** do not compare path text. Pair the sections first and give each clause the section pair. A section pairs by (1) equal subtree hash, (2) votes from exact blocks (at least half of the smaller section's blocks), (3) equal path, (4) its paired children, up to 8 rounds. A section left over is removed or added. The path text is then a fact that changed (`path_changed`), not a reason a clause failed to match. In real data: 588 section pairs have a different heading text, 46 a different level, 3,326 a different path. They include 40-odd ripgrep and fd CHANGELOG heading renames (`TBD` to `15.2.0 (2026-07-15)`, `Upcoming release` to `v8.4.0`) and ADR 0018's title with its changing range.
- **The children rule was added after reading real output.** Before it, ADR 0018's H1 (no body of its own, renamed in every commit) stayed unpaired, and every section under it was marked `moved`: 706 base and 1,281 head sections were unpaired, and 1,682 of the 1,784 section pairs that changed text, level or place were marked moved. After: 199 and 774 unpaired, and 509 of 1,128 marked moved. 418 of those 509 are in rich's CHANGELOG pairs, where the heading nesting really changed.
- **A level change.** The level is not in the path or in the subtree hash. A level change alone pairs by hash, and the pair carries `level_changed`. One promoted heading re-parents the sections after it (the 2,234 "moved" marks for 410 instances, 5.4 for each), which is a true change of structure but not a move of text. REC: expose `parent_changed` and `level_changed` as facts on the section pair, and group the marks by (old parent, new parent) with a count, so one edit gives one line.
- **A section moved under another heading:** the pair is found by hash (or votes if edited), and `moved` is set when the parent sections do not correspond. Order among siblings is `reordered` by the longest increasing run: 37 block pairs and 6 + 1 + 10 section pairs in the corpus.
- **Duplicate heading text:** the path key is the same for siblings with equal text. Pairing by hash, then by order (a queue each), keeps duplicates apart. 1,529 extra copies in public data. An ambiguous exact pair (8 in 2,055 file pairs, in 4 documents) is paired in document order and flagged `ambiguous`.
- **Empty heading:** key `""`, so empty headings under one parent share a path. They pair by order. 0 in the real data. The unit test covers it.
- **No headings:** one root section with the empty path. 62 of 2,167 documents. Moves between sections do not exist there. Everything else is the same.
- **Not handled:** a heading written in HTML (`<h2>`), a heading with an emoji or a link in it (the text includes the link target, so a target change renames the heading), setext versus ATX (both parse to the same section), headings inside block quotes and list items (they are sections in my walk; the nesting is by order, which can surprise).

---

## Q4. Bounds (work counters, not clocks)

### Counters

`Counters.work()` is the sum of: bytes hashed, bytes tokenized, postings visited, token compares in a score, DP cells, items sorted, and `scan_steps` (the pops in the duplicate queues). Every loop adds to one of them. A budget check runs after each big step and after each head block of the index pass.

### Cost model

| Step | Bound | Counter |
|---|---|---|
| parse and unit walk | linear in bytes, explicit stack (comrak cancel rule per ADR 0022) | |
| P0 | O(S log S) sort, one queue pop per section | `sort_items`, `scan_steps` |
| P1 | O(B log B) | `hash_bytes`, `sort_items` |
| S (votes, path, children) | O(P log P), at most 8 rounds | `sort_items` |
| P2 | at most B * (all-pairs 1,024 per section pair, or 9 window, plus 6 index) candidates, each scored in O(k) with k = 128 (a bottom-128 sketch beyond 128 distinct tokens) | `score_ops`, `post_visits` |
| P3 | O(S) with a queue per hash, 24 index candidates per sentence | |
| `align_pair` | O(sentences) exact, all pairs in a gap only if at most 256 | |

Levenshtein is the one measure that is not linear in the block: 194 M DP cells for the 1 MiB case of 1,500 blocks. It is rejected.

### Adversarial cases (release and debug, macOS arm64; "capped" = the proposed bounds)

`adv.rs` builds both documents of a pair. Several are over the 1 MiB parse side cap (ADR 0022), where the file would never reach this code. I ran them anyway to find the shape of the cost. Times are parse + match + sentence pass. The "work" column is the counter at the end, uncapped, before the fixes (4 G stop) where it matters.

| Case | Bytes | Blocks / sections | Work (units) | Verdict at the proposed caps | Release (s) | Debug (s) | RSS release (MiB) |
|---|---|---|---|---|---|---|---|
| 100,000 identical sentences in one paragraph, one added | 700,000 | 1 / 1 | 3,200,036 | matched | 0.006 + 0.019 | 0.152 + 0.181 | 16 |
| 100,000 identical paragraphs, one added | 800,000 | 100,000 / 1 | 1,500,031 (uncapped) | `clause_budget_exceeded` (blocks) | 0.084 | 1.070 | 66 |
| 100,000 sentences each unique by one word, every word changed (one paragraph) | 2,588,890 | 1 / 1 | 11,778,033 | block pair 0, sentences over the 50,000 cap | 0.020 + 0.058 + 0.023 | 0.535 + 0.816 + 0.221 | 53 |
| 100,000 paragraphs each unique by one word, every word changed | 2,688,890 | 100,000 / 1 | 21,377,561 (uncapped) | `clause_budget_exceeded` (blocks) | 0.096 | 1.798 | 70 |
| the same, one paragraph changed | 2,688,890 | 100,000 / 1 | 5,277,855 (uncapped) | `clause_budget_exceeded` | 0.099 | 1.402 | 72 |
| one 1 MiB paragraph of random words, one word edited | 1,048,003 | 1 / 1 | 4,554,977 | matched | 0.010 + 0.026 | 0.222 + 0.394 | 17 |
| one 1 MiB paragraph of short sentences | 1,048,009 | 1 / 1 | 4,567,045 | matched | 0.008 + 0.024 | 0.217 + 0.414 | 17 |
| 50,000 unique headings, no body | 538,890 | 0 / 50,001 | 0 | matched (sections are only a path pairing) | 0.043 + 0.008 | 0.567 + 0.054 | 43 |
| 50,000 headings with the same text | 300,000 | 0 / 50,001 | 0 | matched | 0.040 + 0.006 | 0.445 + 0.045 | 42 |
| 30,000 nested headings (levels cycle), a same paragraph under each | 585,000 | 30,000 / 30,001 | 60,148 (uncapped) | `clause_budget_exceeded` (clauses 60,001) | 0.054 | 0.598 | 50 |
| 30,000 sections renamed, the same body in each | 678,890 | 30,000 / 30,001 | 690,001 (uncapped) | `clause_budget_exceeded` | 0.054 | 0.739 | 49 |
| 500,000 nested block quotes | 1,000,002 | 1 / 1 | 17 | matched | 0.085 | 0.884 | 88 |
| list nested 1,000 deep (indent grows 2 each line, 1 MiB) | 1,009,890 | 50 / 1 | 21,641 | matched | 0.005 | 0.093 | 5 |
| the same 165-byte section duplicated 1,000 times | 165,000 | 4,000 / 1,001 | 6,008 | matched | 0.006 + 0.001 | 0.080 + 0.004 | 8 |
| the same, each copy edited | 168,890 | 4,000 / 1,001 | 450,781 | matched | 0.006 + 0.003 | 0.081 + 0.030 | 9 |
| 100,000 distinct paragraphs, one inserted on top | 3,988,890 | 100,000 / 1 | 7,877,843 (uncapped) | `clause_budget_exceeded` | 0.107 | 1.699 | 86 |
| 20,000 paragraphs sharing a 12-word frame, 2 unique words each, all changed | 1,597,780 | 20,000 / 1 | 12,470,509 | matched (at the cap) | 0.027 + 0.110 | 0.468 + 0.686 | 58 |
| 100,000 list items, all changed | 1,788,890 | 100,000 / 1 | 13,377,641 (uncapped) | `clause_budget_exceeded` | 0.161 | 1.375 | 88 |
| a 1 MiB table (51,111 rows), all changed | 1,000,000 | 51,111 / 1 | 5,584,276 (uncapped) | `clause_budget_exceeded` | 0.096 | 1.370 | 62 |
| 1,500 blocks of 120 tokens, one token changed in each | 978,509 | 1,500 / 1 | 7,513,959 | matched | 0.009 + 0.036 | 0.179 + 0.271 | 19 |
| 30,000 identical sections, one added | 540,000 | 30,000 / 30,001 | 90,008 after the fix (60,008 and 0.239 s match time before it) | `clause_budget_exceeded` | 0.056 | 0.603 | 46 |
| 30,000 sections, each parent renamed, a same child | 828,890 | 30,000 / 60,001 | 90,001 (uncapped) | `clause_budget_exceeded` | 0.084 | 0.920 | 66 |
| a 100,000-sentence paragraph, half replaced (nothing matches at block level) | 700,000 | 1 / 1 | 6,027,907 | block unmatched; sentence pass over 50,000 sentences | 0.011 + 0.030 + 0.009 | 0.271 + 0.349 + 0.098 | 29 |
| 30,000 sections, the same paragraph under each, a unique one beside it | 1,267,780 | 60,000 / 30,001 | 1,899,153 (uncapped) | `clause_budget_exceeded` | 0.081 | 1.074 | 70 |

### Where it went quadratic

Two places, both in "find the next unclaimed partner in a list that grows more claimed":

1. **P0, equal subtree hash.** I scanned the list of head sections with the same hash from the front for an unclaimed one. 30,000 identical sections took 0.239 s uncapped (4.5 x 10^8 loop steps, uncounted). Fix: a queue for each (hash, path) with one pop per claim. After: 0.011 s, `scan_steps` 30,000.
2. **P3, equal sentence hash.** The same scan over a list of 100,000 identical sentences took 2.2 s. Fix: the same queue. After: 0.076 s.

The counter did not show either, because the loop counted nothing. Rule for the ADR: every loop adds to a counter, and a test builds the case at the bound and checks the counter against a linear formula, which is what ADR 0024 did for its hostile tests.

Unreached by any case I built: the candidate bound. The index skips a token with more than 32 postings, so a document where every token is common finds no candidates, and a pair that differs in the one rare token (every sentence unique by one word, every word changed) is left unmatched. That is bounded work and a missed match. It is the price of the cap, and the only case where the cap cost a real match.

### Proposed numbers (REC)

| Bound | Value | Reason |
|---|---|---|
| input | the existing 1 MiB parse side cap (ADR 0022) and the 8 MiB aggregate | already there |
| `MAX_CLAUSES_PER_SIDE` | **20,000** (leaf blocks plus sections) | Real max 966 blocks, 544 sections (not in the same document). A typical 1 MiB document has 8 to 10 blocks a KiB, so 8,000 to 10,000; the cap is about 2x that and 13x the real max. Hostile cases of 30,000 to 100,000 blocks stop here. Count while walking and stop the walk at the cap, so RSS stays near 20 MiB and not 88. |
| `MAX_SENTENCES_PER_SIDE` (P3 and `align_pair` input) | **50,000** | Real max 1,403 a document. A block with more than 4,096 sentences is one atom. |
| `MAX_CLAUSE_WORK` | **67,108,864 (64 Mi) units per file pair**, and **268,435,456 (256 Mi) per model** | The real max is about 150,000 (0.2 percent). The worst hostile case at the clause cap is 12.5 M (frame paragraphs). A round bound, not a measured limit, like ADR 0024's numbers. The work check is a backstop: no case I built reaches it. |
| candidates | 6 from the index, window 4 each side, all pairs only if at most 1,024 for a section pair, tokens with more than 32 postings skipped | bounds the scores a head block can ask for to about 15 plus the 1,024 per section pair |
| sketch | 128 values per block (bottom-k) | a 1 MiB paragraph costs 256 units a score, not 200,000 |
| rounds | 8 for the children rule | ATX depth is 6 |
| reason | `clause_budget_exceeded`, with the file's plain diff kept and listed (R59 style: it hides nothing) | like ADR 0022's `parse_budget_exceeded` |

Not decided: one reason or two (`clause_budget_exceeded` for clauses and work, another for sentences). One reason is simpler, and a file over the sentence cap is so odd that a second code adds nothing.

---

## Q5. Output shape (a sketch, not final)

The model gains `clause` nodes and a `clause_matches` edge kind. It reuses what ADR 0024 set: a node is `{kind, id, path, path_bytes_hex, state}` plus the new fields, an edge is `{kind, from, to, provenance, evidence, evidence_total, scope}`, evidence spans are `{file, side, start, len}` with a 0-based line offset, and `Edge::new` is the only door.

**Which clauses are nodes.** Only a clause whose span touches a changed line: the old-side span of a base clause meets the old range of some hunk, or the new-side span of a head clause meets the new range of some hunk. An unchanged clause gets no node, and the 531,029 clauses that P0 claims cost nothing. The size over this corpus: about 3,000 fuzzy pairs, 4,047 unmatched blocks and 600 moves, which is about 5 nodes a file pair. A deleted clause has only a base node, an added clause only a head node.

```json
{
  "kind": "clause",
  "id": "<sha256 over domain 'gov2', path bytes, side, section key chain, normalized-text digest, occurrence index; each part framed by its length>",
  "path": "docs/adr/0024-the-change-graph.md",
  "path_bytes_hex": "...",
  "side": "new",
  "unit": "block",
  "block_kind": "paragraph",
  "container": ["list_item"],
  "label": "R70, group edges.",
  "heading_path": ["The change graph (nodes, edges, ...)", "Decision"],
  "heading_path_hex": ["..."],
  "section": "<id of the section node>",
  "span": { "file": 3, "side": "new", "start": 80, "len": 1 },
  "text_digest": "<sha256 of the normalized text>",
  "state": "added" | "removed" | "changed" | "moved"
}
```

- A node id has no line number and no offset (ADR 0024 R68). The occurrence index (the k-th clause with the same section key chain and text digest, in document order) separates duplicates. A changed text is a new id, so the edge below ties the versions.
- `unit` is `section` or `block`. A section node has `level`, `heading_text` and the heading line as its span. Heading text and labels are untrusted bytes: escaped in text output (I3).
- Sentences are not nodes.

**The edge.**

```json
{
  "kind": "clause_matches",
  "from": "<head clause id>",
  "to": "<base clause id>",
  "provenance": "deterministic" | "approximate",
  "via": "section_exact" | "block_exact" | "label" | "block_similar" | "sentence_exact" | "sentence_similar",
  "similarity_milli": 1000,
  "text_equal": true,
  "relation": "in_place" | "moved" | "reordered",
  "path_changed": false,
  "level_changed": false,
  "ambiguous": false,
  "evidence": [ { "file": 3, "side": "old", "start": 79, "len": 1 }, { "file": 3, "side": "new", "start": 80, "len": 1 } ],
  "evidence_total": 2,
  "sentences": [ { "old": [0, 54], "new": [0, 54], "how": "exact" }, { "old": [55, 120], "new": [55, 131], "how": "similar", "similarity_milli": 702 } ]
}
```

- **Provenance.** `deterministic` for equal text and equal subtree hash (a statement about bytes, like `moved_from`). `approximate` for similarity and labels, where `similarity_milli` is required. `inferred` is not used. `Edge::new` refuses `approximate` without a similarity and `deterministic` with one below 1000.
- **A pure move and an edit.** An edit has `text_equal: false`. A pure move has `text_equal: true` and `relation: moved` (the sections do not correspond) or `reordered` (the same section pair, off the longest run). `in_place` with `text_equal: true` is a clause the line diff touched but whose text is equal after normalization: a re-wrap, a re-indent, a changed list marker. That is the useful label for whitespace noise, and it must not become a collapse (P4, ADR 0023's note). A moved and edited clause is `text_equal: false`, `relation: moved`.
- **Section edges** use the same kind between `unit: section` nodes. `path_changed` and `level_changed` are facts. A section edge's `relation` is `moved` if the parents do not correspond. A re-parent caused by one other heading is grouped: one record for each (old parent, new parent) with `evidence_total` = the count, evidence capped at 32 spans (ADR 0024's cap).
- **No edge for an unchanged clause.** A missing edge is not proof (ADR 0024): `clause_budget_exceeded` in `not_analyzed` says the engine did not finish that file.
- **Sorting.** Nodes by (kind rank, id) with `clause` after `doc`. Edges by (kind rank, `from`, `to`) with `clause_matches` at rank 4. Evidence by (side, start). `sentences` by (old start, new start). A pair has at most one edge of a kind. Every list comes from a sorted vector, and a `HashMap` is only looked up. The prototype's sort keys are total (score, section, distance, ids), so ties cannot reorder.
- **Size caps.** Evidence 2 spans for a block edge (an old and a new), 32 for a grouped section edge. At most 256 sentence records for a block pair (past that, none and `sentences_total`). The verifier needs: edges at most the clause nodes, `from` a head-side node and `to` a base-side one, spans inside a hunk, ids equal to the hash of the parts.
- **The verifier.** The recompute rebuilds the whole clause graph from the two blobs, as ADR 0024 does for edges. A model-only check can test order, endpoints, provenance and span ranges. It cannot test that a pair should exist.

**What must stay out (P3).**

- No strengthened, weakened, rescoped, stricter, looser or any word that says the change is better or worse. M3's clause classes come later, from a lexicon, with the rule that fired, and they label wording and never value.
- No score called `risk`, `importance`, `confidence that the change is safe` or `impact`. `similarity_milli` is token overlap between two texts and nothing else.
- No `unchanged`, `equivalent`, `redundant`, `duplicate of` or `conflicts with` about meaning. `text_equal` says the normalized text is equal. It does not say the rule is in the same force. A rule moved from "Hard rules" to "Examples" changes its weight, and the tool must raise it (the `moved` and `path_changed` facts add attention) and never lower it.
- No hidden hunk. A clause edge does not remove a hunk from any list. Clauses with `text_equal` and `in_place` are listed, and labeled.
- No `ok`, `fine`, `approved` or `no impact` on a section or a document. An empty edge list means "the engine found none", and with `clause_budget_exceeded` it means it did not look.
- No guess at who wrote it or why.

---

## Q6. Recommendation

**Algorithm (REC).** The passes of Q2 in that order: section hash (largest first), exact blocks (same path, then unique), section correspondence (votes, path, children), duplicates in corresponding sections, labels, similar blocks with token-set Dice at 0.5 (inside corresponding sections, then anywhere through a rare-token index and a window), then moves and reorders by section correspondence and the longest increasing run, then sentences on what is left. One text-like kind class (paragraph, HTML, link definition, code). Block is the clause. Sentence is evidence. Heading path is a hint kept for display and for the first candidate set.

**Numbers (REC).** Dice 0.5 with the label pass at 0.15, 6 index candidates, window 4, df cap 32, sketch 128, all pairs at most 1,024 for a section pair, 20,000 clauses and 50,000 sentences a side, 64 Mi work a file pair and 256 Mi a model. Reason `clause_budget_exceeded`.

**What I would not do.** Levenshtein (26x the work for a worse recall on grown clauses). 3-gram Jaccard (too strict). A literal heading-path rule (8,518 false cross-path pairs here). A sentence node. A far threshold. A containment measure before data asks for it.

**What is uncertain.**

- Threshold: 0.5 sits where about 5 of 26 pairs below it are wrong and 2 of 59 above. The interval is wide. The cost of both errors is a label on lines that stay visible, so the choice is a taste: 0.6 gives fewer false pairs and about 150 fewer true ones in the 2,055 file pairs (the mutant `EditMed` column: 410 to 387 of 414, and `EditHeavy` 397 to 265).
- The data has few governance documents of other people. Real `AGENTS.md` and `CLAUDE.md` files are short, bullet-heavy and edited by agents in large rewrites. This repo's ADRs are tables and bold lead-ins, which is why the label pass worked. Other styles may give fewer labels and more look-alike bullets (the 19 percent below 0.5 would then be 40 percent).
- Whether a list item should be its own clause with its nested items (a re-indent or a nested list move). Not measured.
- Section moves: the 418-section rich CHANGELOG commit shows that a re-nesting of headings floods the move list. The grouping rule is proposed and not built.
- Sentence offsets. P6 wants a path to lines. A sentence's character range is in the normalized text, and a map back to source bytes (through the inline source positions of comrak) is not built. Block line spans are exact.

**What a larger sample would have to show before the numbers are frozen.**

1. At least 300 matched pairs and 300 unmatched near-misses read by two people, with a stated rule for "same clause", split by document kind (AGENTS.md or CLAUDE.md, ADR, spec, README, CHANGELOG). The false rate at 0.5 needs an interval under 5 percent; mine is 0.9 to 11.7.
2. The corpus of the owner (M1.7 runner). It must report only counts, as ADR 0029 requires.
3. At least one Linux x86_64 run for the counters (they are platform-free, and the clock is not).
4. Documents with real nesting (lists three levels deep, quotes, tables), and agent rewrites that touch most of a file.
5. A repeat of the false-pair mutants with look-alike neighbors (a list of 30 similar items, one deleted and one inserted).

## Risks

- A wrong pair reads as a confident "changed from" line. The pair carries `provenance: approximate` and the similarity, and the UI must show both sides in full.
- The label pass assumes a label names one clause. Two paragraphs that start with the same bold lead-in in the same section never pair (the rule needs a unique label on both sides), so it fails closed.
- `block_exact_unique` pairs a block that exists once on each side anywhere. A common line (`Unreleased changes. Release notes have not yet been written.`) can pair across sections that are unrelated. The pair is `moved`, the text is equal, and nothing is hidden. That can read as a move that is a coincidence (ADR 0024's twin remark).
- The heading key lower-cases with Rust's `to_lowercase` and does not fold width, punctuation or emoji. A reworded heading is a rename.
- The queue fix keeps the first free duplicate. Two documents with the same set of duplicates in a different order pair by order, which can differ from a human's pairing (flagged `ambiguous`).
- `unicode-segmentation` sentence rules are generic. They split `e.g.` correctly in the unit test and not abbreviations such as `Dr.` before a capital letter. Not measured against a hand count.
- `comrak` pulls 19 crates here with `unicode-segmentation` (`cargo tree`: caseless, fearless_simd, fearless_simd_macros, finl_unicode, memchr-n, phf, phf_shared, proc-macro2, quote, rustc-hash, siphasher, smallvec, syn, tinyvec, typed-arena, unicode-ident, unicode-normalization, unicode-segmentation, comrak). ADR 0022 said 14. The dependency PR must say what each adds. Another spike covers comrak's cost.

## What I did not measure

- Linux, x86_64, a stack other than the default 8 MiB main stack (my walk uses the heap), and any run of the matcher inside the real engine, with the real model, the real `verify` or the real config.
- A second reader, inter-rater agreement, or a ground truth that is not my reading.
- Documents over 1 MiB in the real data (none exist in it). The adversarial cases over 1 MiB stress the shape, but the parse cap stops them first.
- comrak's own cost and memory on hostile input (another spike). I saw 85 ms and 88 MiB for 500,000 nested quotes, and 66 to 88 MiB for 100,000 blocks, and no stack overflow in either build.
- The mapping from a sentence to source bytes, and the line spans of a sentence inside a multi-line paragraph.
- Nested lists as units, HTML headings, setext edge cases, a document that mixes CRLF and LF, tabs, and a front matter block that is not YAML.
- The M3 lexicon, the clause classes, the reference checks and the "rule edited with the code it governs" flag. This spike is about matching only.
- Renames of Markdown files (a file the rename tracker pairs). My pairs are blob to blob at the same path. A renamed document with an edit is two plain files here.
- Any effect of the matcher on `analyzer_version`, and its place in the verifier.
- Speed of the whole model with the clause pass on a big range. The matcher took 0.1 to 0.16 ms for a file pair, and the parse was 6 to 10 times that.

## Commands

Run from `/private/tmp/claude-501/s/263053970510/scratchpad/m3-spikes/b-work` with `CARGO_TARGET_DIR=$PWD/target`. The repo was copied there (`repo/`, no `target`, no `.git`) and its history cloned (`hist/`) so the real repo stayed untouched (`git status` clean at `26d6214` at the end). The clones of the six public repositories are in `../repos/`.

```sh
# six public repos, Markdown history only
git clone --filter=blob:none --no-tags https://github.com/<owner>/<name>.git ../repos/<name>
git -C ../repos/<name> sparse-checkout set --no-cone '*.md' && git -C ../repos/<name> backfill
# ranges and blobs (python3 -I)
python3 -I scripts/extract.py            # data/manifest.tsv, data/blobs/<oid>.md
# prototype crate: m3b (lib.rs, bin/{stats,run,dump,mutants,headmut,secdump,adv}.rs, tests/units.rs)
cargo build --release --manifest-path m3b/Cargo.toml
target/release/stats data                 # Q1 tables
target/release/run data dice 500          # Q2 pass counts; ONLY=gov|pub|rt filters; prints the digest
target/release/dump data 300 > dump300.tsv; python3 -I scripts/sample.py 3,4,5 4   # samples to read
target/release/mutants data 150 3         # mutants, three measures, six thetas
target/release/headmut data 200 3         # heading mutations
target/release/secdump data               # section pairs, renames, unpaired
target/release/adv <case> cap|nocap [dice|lev|jac3]   # adversarial; /usr/bin/time -l for RSS
cargo test --manifest-path m3b/Cargo.toml # 14 unit tests
```
