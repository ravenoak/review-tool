# M1.4 spike: whitespace-only, moved, mechanical (findings)

Measured with a scratch crate that is not kept (pins: tree-sitter =0.27.3, python =0.25.0, rust =0.24.2, gix-imara-diff =0.3.4 for the same histogram diff as `linediff.rs`, sha2 0.11.3). `#![forbid(unsafe_code)]`. It parsed files and never executed one. Release builds, macOS arm64, 10 cores.

Data, all public: 5,289 Rust files from public crates in the cargo registry (24 do not parse clean, 5,265 do); 3,282 Python files (the Python 3.15 standard library and site-packages); this repo's git history; 10 pairs of versions of public crates; Python standard library pairs from 3.11 to 3.15 (the 3.9 to 3.10 and 3.10 to 3.11 pairs were not available). Randomness is a seeded splitmix64 (deterministic). S2 same-file Rust used all 5,289 files. The other S2 scenarios used a stride sample of 2,000 files, because the full run would have taken over 20 minutes.

"Measured" below means the scratch crate ran it and printed the number. Recommendations are marked REC.

---------------------------------------------------------------------

## S1 Whitespace-only on Rust tokens

### S1a Token sequence and tiling (measured)

Rule implemented: iterative `TreeCursor` walk. `line_comment`, `block_comment`, `raw_string_literal`, `string_literal`, `char_literal` are atomic tokens (kind id + exact bytes). Every other leaf is a token. Zero-width nodes are skipped. A tree with ERROR or MISSING fails closed. A non-whitespace run between nodes (ASCII whitespace is ` \t\r\n`) becomes a `GAP` token (one per maximal run). A token is `(kind u16, flags u8, start u32, end u32)`.

- 5,265 of 5,289 files parse clean. **5,137 of 5,265 (97.57 %) tile strictly** (every inter-node byte is ASCII whitespace). The 128 others have 1,058 non-whitespace gap runs, **all inside `token_*` nodes** (macro token trees): `,` 644, `.` 210, `::` 112, `-` 58, `;` 11, `|` 9, `&&` 4, `else` 3, `||` 3, `and` 2, `or` 2. None has a byte over 0x7F.
- Non-atomic leaves that contain ASCII whitespace: none.
- 16.3 M tokens over 93.7 MB = 0.174 tokens per byte. Walk visits at most 1.00 node per byte on real files; max tree depth 741.
- Facts I had not seen in the 1.3 spike: a plain `// x` comment token does **not** include its newline, but under CRLF it ends with `\r` (`"// a\r"`, 0..5). A `///` doc comment token **includes** its line ending (`"/// d\r\n"`).

### S1b Hunk-level rule (implemented in `hunk_whitespace_only`)

1. Both file trees parse clean under the M1.3 policy (else no label).
2. Map the hunk to byte ranges: `[line_start[s], line_start[s+n])` on each side (empty for n = 0).
3. Tokens that intersect a non-empty range (binary search on the sorted token array; a straddling token is included whole). An empty range gives no tokens.
4. Whitespace-only iff both sequences have the same length and every pair is equal, and (fail-closed mode) no `GAP` token lies in either range.

Token equality has three variants (all measured):
- **A**: kind and exact bytes.
- **B (REC)**: A, plus for a token inside a `token_*` node (macro token tree, attribute arguments) the "no byte between this token and the previous one" bit must match, and the in-macro flag must match. Reason: macros observe adjacency. Measured with rustc 1.100.1: `stringify!(a+b)` prints `a+b` and `stringify!(a + b)` prints `a + b`.
- **C**: B, and inside a token a `\r` directly before `\n` is ignored. Reason: rustc normalizes CRLF to LF before lexing, even inside string literals (a program with CRLF line endings and one with LF endings both print 3). This contradicts the ADR 0011 wording "literal bytes compared exactly", so it needs an owner decision.

### S1c Ground truth (measured)

Per file, one mutant per family, reparsed under the policy, histogram line diff, every hunk classified under 6 configs (A, B, C, each fail-closed or keeping gap runs as tokens). Reflow edits only touch existing whitespace-only gaps (never inside an atomic token, never before a `//` comment's end, adjacency preserved). A reflow mutant whose whole-file token sequence changed is discarded as invalid, and so is a semantic mutant whose sequence did not change (reported as `invalid`).

Reflow families (indent, blank line, break line, trailing ws, tabs, join lines, CRLF in gaps, add a space between adjacent tokens outside macros): 41,318 mutants, **113,600 hunks**.

| config | labelled whitespace-only | not labelled |
|---|---|---|
| A, B or C, fail-closed | 113,419 (99.84 %) | 181 |
| A, B or C, keep gaps | 113,534 (99.94 %) | 66 |

The 181 misses: 115 are `GAP` tokens in range (fail closed); 66 are token sequences that differ because the line diff moved tokens between hunks (a repeated line such as `#[error(transparent)]` or `}` got matched to another occurrence, or lines were joined). These are the safe direction. Mixed reflow (several families in one file, 72,983 hunks): 71,510 labelled (97.98 %); misses 1,385 differ + 88 gap, again tokens moving between hunks after joins and breaks.

Semantic families (rename identifier, change a number, append to a line comment, append to a block comment, insert `x` or a space or a newline or `\`-newline or CRLF after a string's opening quote, delete a space inside a string, insert a newline in a raw string or after `/*`, join a line into a `//` comment so it swallows the next token, delete a token, merge two tokens): about 44.5 k hunks. Mixed (one semantic edit plus up to 6 reflow edits 7 or more lines away): 3,357 mutants, 63,377 hunks.

- **False positives under B and C: 0** (also 0 in mixed files, where I checked every labelled hunk that touches the semantic site; also 0 for the whole-file proof: no file had all hunks labelled while its whole-file sequences differ).
- Under A: **4,504 false positives (fail-closed) and 4,523 (keep gaps), all from one family**: `a+b` to `a + b` inside a macro token tree (4,523 mutants). B and C label 0 of them.
- Single-family reruns after fixing my `comment_swallow` generator (the first version could not swallow across blank lines): 3,794 mutants, 3,127 hunks, all not whitespace-only.
- Specific cases, all measured with 0 labelled: blank line inserted inside a string literal (3,868 of 3,869 hunks differ, the last is a `GAP` fail-closed); inside a raw string (204 of 204); after `/*` of a block comment (788 of 788); `\`-newline inside a string (all differ, though the value is unchanged: by definition not whitespace-only); a space added or removed inside a string; a changed comment text.
- Pure insertion or deletion of blank lines (empty range on one side): 15,291 of 15,291 labelled.
- Tabs for spaces: 12,717 of 12,747 labelled (30 misses: 28 gap + 2 differ). Trailing whitespace: 14,495 of 14,520. CRLF applied only in gaps: 14,334 of 14,351 (the rest gap or moved tokens).
- **Whole-file CRLF conversion** (`crlf_file`, 5,248 files, one hunk each): A and B label 1,395 (26.6 %); **C labels 5,121 (97.6 %) fail-closed, 5,248 (100 %) keeping gaps**. The loss under A/B is the `\r` inside every line comment and the `\r\n` inside every doc comment.
- Not labelled by definition and a likely real-world miss: re-indenting the continuation lines of a block comment or a multi-line string changes bytes inside an atomic token.
- Gap handling: of the 2.4 % of files with macro gaps, fail-closed loses 115 of 113,600 hunks (0.10 %). Keeping gap runs as tokens (with the adjacency bit) recovered all of them with 0 false positives in this test. REC: keep gap runs as tokens, with B or C.

### S1 cost (measured)

- Parse under the M1.3 policy: 300 to 307 ms (3 runs), peak RSS 33.7 MiB, served 1,571,025 B, callbacks 7,650.
- Parse plus token extraction in the same closure: 316 to 320 ms, peak RSS 35.8 MiB. Extraction costs about 12 to 20 ms and 2.0 MiB (173,251 tokens x 12 B). 245,398 nodes visited.
- Item extraction (root children, hashing 2,066 items): within noise (about +5 ms, +0.9 MiB).
- **A second parse is not needed and is not done**: the served and callback counters are identical (1,571,025 / 7,650) with or without the closure. A real second parse doubles the time (297 to 593 ms) and would double the charge `max(len, served)` against `max_total_parse_bytes`.
- Triples vs bytes: yes. `(kind id, start, end)` plus the 2 flag bits compares correctly as long as both blobs are in hand (they are: `Diffed.old/new`). Equal bytes are compared by slicing. A stored hash of the bytes is only needed if the sequences must outlive the blobs. Kind ids are valid only for the pinned grammar; do not persist them.
- Per-hunk lookup (1 M random hunks, 173 k tokens): range to tokens 67 ns; full hunk compare 435 ns (avg 25 tokens per hunk).

---------------------------------------------------------------------

## S2 Moves

### S2a Item line range (measured)

Top-level items are the named children of `source_file` / `module`. Rust attributes and `///` docs are sibling nodes; Python decorators are inside `decorated_definition`. Three range rules were compared against three ways of cutting (cut = item node only; item + adjacent attributes/outer docs; item + any adjacent comments):

- **Does the diff's removed hunk equal the item's line range exactly?** Rust same-file (4,103 moves where a hunk sits at the item; cut = attributes/docs, rule = attributes/docs): exact 1,022 (24.9 %), item plus a blank separator line 2,509 (61.2 %), slid by shared lines 63 (1.5 %), subset 27 (0.7 %), different block 482 (11.7 %). Added side: exact 1 of 4,103 (the insertion always carries a separator blank), blank-trimmed 3,593 (87.6 %). Cross-file (2,545): removed exact 610 (24.0 %), +blank 1,908 (75.0 %), slid 27 (1.1 %), **100 % hit with blank trim and slide**; added side 2,541 (99.8 %). Python cross-file (3,076): exact 326 (10.6 %), blank-trimmed 2,750, 100 % total; Python same-file: exact 203, blank-trimmed 2,018, 0 slid.
- **REC rule: the range excludes the separator; compare after trimming whitespace-only lines at both ends of the hunk.** Strict equality hits only about 25 % because the net text removed or added includes one separator blank, on whichever side the diff puts it. Sliding (the hunk moves up or down while the lines it passes are equal) adds about 1 %: Rust only (`}` and blank shared), none in Python. The slide search is bounded to 2,000 steps in the experiment.
- **Attachments**: cutting the item without its attributes/docs and matching "attributes/docs" ranges misses (rule 1 vs cut 0: exact+blank 2,172 of 4,080 only). **REC: do not match against a fixed per-item range at all. Match a hunk by tiling**: after blank-trim, the hunk's first and last non-whitespace bytes must coincide with the start of one root child and the end of a later (or the same) root child, root children inside separated by whitespace only, and at least one child must be a real item (not a comment, attribute or import). Comments and attributes count as root children, so a cut with or without attached comments tiles. Measured tile + byte-equal on both sides (the pairing key): Rust same-file 3,824 of 4,757 attempts (80.4 %; 3,827 with slide), cross-file 2,514 of 2,545 (98.8 %), **two adjacent items moved together 2,226 of 2,265 (98.3 %)**, Python same-file 2,367 of 2,970 (79.7 %), cross-file 3,076 of 3,077 (100 %), two adjacent 1,851 of 1,852 (99.9 %).
- Where the same-file misses fall (Rust, 4,757 attempts): hunks tile and pair 3,824; **the diff shows a different (shorter, in-between) block moving instead**, 654 (13.7 %), of which 412 are still whole items and byte-equal (a true exact move, of another item) and 242 are not whole items (usually the in-between lines are imports and attributes); 276 more found a hunk at the item that did not tile (item split, `Subset` 27; the neighbour block `Overlap`). Swapping with the neighbour (`same_adjacent`): 1,263 of 2,469 pair as the item (51 %), 801 pair as the neighbour (32 %). Python same-file: 164 not tiling, 330 tiling as another item. A shared closing brace or blank line shifts the hunk by a line in 1.1 to 1.5 % of Rust cases. Two adjacent items moved together still tile (98.3 %). I did not build cases of an item next to a near-identical one on purpose.
- **Hunk with a moved item plus extra lines: do not label it.** One label per hunk, and the hunk's identity must not change (ADR 0013), so splitting is out. Real data (S2 real, below) shows these hunks are common, so item-level edges in M1.5 would carry what the hunk label cannot.

### S2c Pairing and ambiguity (measured)

- By definition an identical item removed in one place and added in another by unrelated edits is `moved`: the label is a statement about bytes, not intent. Say so in the docs.
- Identical bytes among different items (items = whole-line, non-import top-level items; Rust corpus is skewed by `linux-raw-sys`, so I give it with and without generated binding crates, and there are several versions of a few crates):
  - Rust without bindings (4,087 files, 58,836 items): 12.0 % have an identical twin anywhere in the corpus; in the same crate, other file: 1 line 8.1 %, 2 to 3 lines 7.0 %, 4 to 10 lines 3.2 %, 11+ lines 1.4 %; **none in the same file**. Definition kinds only, 4+ lines: 9.7 %. Most-copied: `fn main() {}` (63), `pub(crate) mod syscalls;` (32), `impl error::IntoError for Error {...}` (18).
  - Rust with all files (520 k items): 53 % (59 % of 1-line items are bindings `pub type __u16 = ...` x 344). Not representative.
  - Python (1,868 files without tests/encodings, 31,192 items): 4.3 % overall, driven by `if __name__ == "__main__":` (77), `logger = logging.getLogger(__name__)` (77), `TYPE_CHECKING = False` (72). Definitions only (function/class/decorated): 0.8 % (0.5 % for 4+ lines); same-file twins 1.3 % for 1-line items, 0 for larger.
- **REC pairing rule (deterministic, exact): sort by item bytes; a removed run pairs with an added run only if the same bytes occur exactly once among removed runs and exactly once among added runs in the whole model; otherwise no `moved` label (candidate with confidence 0 for M1.5).** Real diffs: ambiguous groups (>=2 on one side, >=1 on the other) were 0 of 0 at run level and 7, 1, 1, 0, 1, 0 at item level over the six real models below, so the ambiguity branch is rare but not empty. Restrict `moved` to definition kinds (Rust function, struct, enum, union, impl, trait, mod with body, type, const, static, macro_rules; Python function, class, decorated) and to 2 or more lines, which cuts the twin rate to about 10 % (Rust, anywhere) and 0.8 % (Python).

### S2 real diffs: how often does `moved` fire? (measured)

Hunks that tile into whole root children, then the exactly-once pairing, per model. "Run" = whole tiled hunk; "item" = each real item inside a tiled hunk (with its leading comments/attributes), exactly-once pairs.

| model | hunks | tiled removed / added | run pairs | item pairs (cross-file, in whole-file hunks) | hunks with all items paired (removed / added) | partly paired |
|---|---|---|---|---|---|---|
| 10 crate version pairs (Rust) | 3,377 | 122 / 267 | 0 | 86 (86, 86) | 0 / 2 | 15 |
| Python 3.11 to 3.12 | 2,559 | 206 / 177 | 1 | 191 (188, 188) | 4 / 3 | 7 |
| Python 3.12 to 3.13 | 4,080 | 117 / 214 | 2 | 64 (60, 59) | 4 / 2 | 13 |
| Python 3.13 to 3.14 | 3,536 | 104 / 200 | 0 | 46 (41, 39) | 5 / 2 | 11 |
| Python 3.14 to 3.15 | 2,122 | 78 / 155 | 0 | 9 (9, 9) | 1 / 1 | 0 |
| this repo, one model per merge (14) | 731 | 10 / 132 | 0 | 98 (98, 98) | 0 / 1 | 12 |

So: **about 16,400 real hunks, a handful (at most 14 removed, 11 added) would carry a whole-hunk `moved` label**. The real moves are file splits and merges (`datetime.py` to `_pydatetime.py`, `string.py` to `string/__init__.py`, `warnings.py` to `_py_warnings.py`, hashbrown `raw/bitmask.rs` to `control/bitmask.rs`, this repo's `scenarios.rs` into `scenarios/*.rs`): the moved items sit inside whole-file add or delete hunks, next to items that did not move. Item-level pairing finds them (86 / 191 / 64 / 46 / 9 / 98 pairs); a hunk-level label does not.

### S2d Rename plus move

`moved` is a statement about the bytes of two hunks and has no path input, so a file that rename detection pairs does not change it: the engine diffs the paired blobs exactly as in the same-file experiments (rows above), and any item that moves to or from another file pairs by bytes. A rename that rename detection does not pair (similarity below the threshold) shows as whole-file delete plus add, and the items inside pair only at item level (table above). A 100 % rename has no hunk to label (`renamed` stays). Not tested with the real `changes.rs` rename tracker.

### S2e Cost (measured)

Item extraction for the 1 MiB real file (root children only, one cursor level, hashing 2,066 items): about 5 ms inside the 300 ms parse; no measurable RSS change (+0.9 MiB). Hostile 1 MiB, run on a thread with a 256 KiB stack: 116,000 tiny `fn a(){}` items 24 ms; 1,048,576 `;` root children 176 ms (including line starts and hashing each). My `Item` stores the kind as a `String`; production should store the kind id (1 M allocations otherwise). Elements for tiling are the same root children; no deeper walk is needed.

---------------------------------------------------------------------

## S3 Mechanical groups

Edit key K1 = sha256 over (removed line count, removed byte length, removed bytes, added line count, added length, added bytes); no path, no context. Data: this repo (349 non-merge commits as models, and 14 merges = PR-sized models), 10 crate version pairs, synthetic cases. About 6,800 distinct real hunks (2,658 in the commit models, 4,105 in the crate pairs; the 965 merge-model hunks regroup the commits). No clock, no randomness.

Group-size histograms (size:count; 1 = no group):
- repo, per commit (2,658 hunks): 1:2,542 2:37 3:4 4:3 5:2 8:1. Per merge (965 hunks): 1:889 2:17 3:4 4:3 5:2 8:1.
- cargo pairs (4,105 hunks): 1:3,026 2:220 3:55 4:28 5:5 6:11 7:4 8:4 9:1 10:6 14:1 16:2 20:2 24:1 32:1.

Trivial noise vs content (by predicate, first match: Blank = all lines whitespace; Punct = only `{}()[];,`; Import = one line starting `use`/`import`/`from`/`mod`...; OneChar = 1:1 lines with edit distance <= 1; Tiny = fewer than 8 non-whitespace bytes):

| data | size >= 2 | size >= 3 | size >= 5 |
|---|---|---|---|
| repo per commit | 47 groups: 46 content, 1 tiny | 10: all content | 3: all content |
| repo per merge | 27: 25 content, 1 import, 1 tiny | 10: all content | 3: all content |
| cargo pairs | 341: 313 content, 14 one-char, 7 import, 3 tiny, 2 blank, 2 punct (8.2 % noise) | 121: 107 content, noise 14 (11.6 %) | 38: 36 content, 1 blank (10 hunks), 1 one-char (5.3 % noise) |

**Gate (REC): size >= 3 and at least 16 non-whitespace bytes in removed plus added and not whitespace-only and not punctuation-only.** On real data it passes 9 / 9 / 103 groups (repo commits / merges / cargo) and removes every noise-class group. I read 40-character previews of a systematic sample of 25 gate groups from the cargo pairs and all 9 from the repo: all looked like genuine repeated edits (doc examples rewritten, `unsafe` wrapper removed, repeated attribute change, `content_kind` field added in 3 snapshot files), but I have no independent ground truth; "meaningful" is my reading. The gate also drops 4 (cargo) and 1 (repo) real content groups that have under 16 bytes. Synthetic (A to E): license header x 40 passes, version bump x 12 + 12 passes as OneChar-class (do not use an edit-distance noise rule; `0.3.1` to `0.3.2` is one char), rename x 30 sites passes only for the 10 identical-line sites under K1, noise E (100 blank, 60 `}`, 30 `x = 1` to `x = 2`, 20 `use std::fmt;`) is removed by the gate (0 passes).

**K1 is weak for renames.** An identifier rename changes different lines, so K1 groups only identical lines (10 of 30 call sites in my synthetic case). A second key K2 for 1:1 line hunks (strip common prefix and suffix, extend to identifier boundaries, require a non-empty removed middle) found the 29-site group `old_name` to `new_name` and the real groups `MAX_LOCK_PARSE_BYTES` to `MAX_LOCK_BASELINE_BYTES` (9), `LockParseBudget` to `LockBaselineBudget` (8), `BuildHasherDefault::<AHasher>` to `DefaultHashBuilder` (36), `defmt10` to `defmt_macros` (15). K2 also forms noisy groups (`1` to `2` x 54 in my noise case) so it needs the same gate on the middle size (at least 8 bytes: 53 of 68 cargo groups, 6 of 10 repo-merge groups). REC for M1.4: ship K1 only (it is what ADR 0011 names); record K2 as a follow-up with its own measurement.

**Deviants.** Rule D1 (REC, exact): a hunk H not in group G (size >= 3) is a deviant of G if its removed bytes equal G's removed bytes and its added bytes differ. G is the largest group with that removed side; ties break on the smaller key bytes. Real: cargo 7 groups, 16 deviants (4 of them within edit distance max(2, len/8)); repo 0. Edit distance adds little (4 of 16), is quadratic, and must be capped (128 bytes in my test): keep it out of M1.4. For K2, a deviant is a hunk with the same removed middle and a different added middle: synthetic 1 of 1 found (`newer_name`), cargo 8 groups / 14 hunks, repo 0.

**Confidence formula (REC, integers, sorted tie-breaks, inputs only n = group size, c = non-whitespace bytes of removed plus added, f = distinct files):**
`size_pts = min(n,8) - 1` (1..7), `content_pts = min(c / 8, 8)` (0..8), `file_pts = min(f,4) - 1` (0..3), `confidence_milli = size_pts * content_pts * (4 + file_pts) * 1000 / 392`.
Examples: license header n=40, c=76, f=40: 1000. Version bump n=12, c=28, f=12: 375. Cargo doc-edit n=32, c=97, f=1: 571. Rename sites n=10 (identical lines), c=28, f=10: 375. `use std::fmt;` x 20: c=13, content_pts 1: 125 (and below the gate). The weights and any labels (high / medium / low) are my proposal, not calibrated: there is no ground truth to calibrate against. Group members are listed by (file path, line) for stable order; the group's label is `mechanical` for members and `edit` with a deviates-from relation for deviants.

**Cost** (measured): 5,000 hunks with one key: group 0.53 ms, deviant pass 0.91 ms, peak RSS 3.0 MiB. 5,000 distinct keys: 0.92 ms and 0.85 ms, 4.4 MiB. 64 hunks of 1 MiB each (a 64 MiB diff budget), distinct or identical: 34 to 47 ms to hash, deviant pass 32 to 65 ms. A 2,500-member group plus 2,500 deviants with 128-byte-capped edit distance: 28 ms. Hashing is O(bytes) like the existing fingerprint; memory is 32 bytes per hunk plus an index vector, if the engine hashes straight from the blobs (my test also held the 64 MiB, so 140 MiB RSS).

---------------------------------------------------------------------

## S4 Plumbing facts for the plan

### S4a Parse once, extract in the same parse

Smallest change (implemented and measured): add `Parsers::parse_with<R>(lang, src, limits, f: impl FnOnce(&Tree) -> R) -> (Verdict, Counters, Option<R>)`. It does what `check_with` does; after the `has_error` check, only on `Verdict::Clean`, it runs `f(&tree)`, then drops the tree. `check_with` becomes `parse_with(.., |_| ())`. `R` cannot borrow the tree (the type system enforces it), so facts are copied out: tokens as `Vec<Tok>`, root elements as `Vec<(kind id, start, end)>`.

- Accounting: no extra served bytes and no extra callbacks (identical 1,571,025 / 7,650 with and without `f`). `max_total_parse_bytes` stays charged `max(len, served)` per side, once. `work.parsed` caches `Option<Reason>` per (oid pair, language): add a parallel cache of the extracted facts per side so a pair seen again does no work.
- The walk needs its own deterministic counter. Measured nodes visited per input byte: real files at most 1.00; hostile 1 MiB valid inputs: `1+1+...` (depth 524,281) 1.5, 500,000 nested parentheses 1.5, `;` x 1,048,576 **2.0 (2,097,153 nodes)**. **REC: `max_walk_nodes = 3 * len + 4096` per side**, a counter, and on overflow return `Unproven::NodeBudget` (no label, not a parse error). It is redundant (the parse budget already bounds the tree) and costs nothing.
- Iterative walk measured on a thread with a **256 KiB stack** (release): depth 524,281 and 1.57 M nodes, full walk 127 ms, token extraction 158 ms (1,048,565 tokens, peak process RSS 769 MiB for the run of all five hostile inputs); 500,000-deep parentheses 80 / 125 ms; `;` x 1 MiB 156 / 190 ms. Debug builds not measured (M1.3 notes debug parse times up to 5.5 s).

### S4b Per-hunk lookup

Extraction is once per side per file. With the sorted token array, a hunk's range to tokens costs 67 ns and the full compare 435 ns (1 M random hunks, 173 k tokens, release). Not a concern.

### S4c Which hunks need extraction (measured)

Only a file with line hunks, text, content kind that parses, on a language with a grammar (the current `parse_reason` condition), both sides clean. For whitespace-only a **byte prefilter** removes most work: a hunk can be whitespace-only only if its removed and added bytes are equal after deleting ASCII whitespace. On 3,204 hunks of 121 changed Rust files (crate version pairs, a small sample), 25 hunks (0.78 %, 13 of them blank-line-only) pass, in 10 files (8.3 % of the files, 24.7 % of the bytes). So 91 % of files need no token extraction; the parse itself still happens for the verdict. Moved needs the root elements of the sides of every file with a removed or added line (cheap: 5 ms per MiB).

### S4d What the model records, and the internal relation

- `check_conservation` currently demands `h.change_kind == change_kind_of(file, zero_line)` (`verify.rs:234`): that must change, because `moved`, `whitespace_only` and `mechanical` depend on bytes. They can be verified only by the recompute, like `parse_error` (`verify.rs:100 to 115`). The recompute re-runs the engine and compares models, so a **label per hunk is enough for `check`** to catch a tampered label. A model-only check cannot tell a lying `moved` from a true one without a counterpart reference.
- The ADR says candidates show a confidence. M1.4 candidates are mechanical groups; so `ModelHunk` needs one new optional field (confidence in per-mille, mechanical members and deviants only). Exact `moved` and `whitespace_only` are proofs and need none. This is a schema change (`SCHEMA_VERSION`) and the hunk fingerprint and id stay unchanged (the label is not an input).
- REC internal relation type, kept by the engine next to the model (not serialized in M1.4, rebuilt by the recompute, consumed by M1.5 for `moved-from` and `same-edit-as` edges):

```rust
pub(crate) struct Relations {
    /// removed hunk -> added hunk; exact-bytes move, exactly once on each side
    pub moves: Vec<MovePair>,
    /// groups of hunks that made the same edit, sorted by (key bytes)
    pub groups: Vec<EditGroup>,
}
pub(crate) struct MovePair { pub from: HunkRef, pub to: HunkRef, pub bytes: u32 }
pub(crate) struct EditGroup {
    pub key: [u8; 32],            // K1
    pub members: Vec<HunkRef>,    // sorted by (file path, old_start, new_start)
    pub deviants: Vec<HunkRef>,   // same removed side, different added side
    pub files: u32, pub content_bytes: u32, pub confidence_milli: u16,
}
pub(crate) struct HunkRef { pub file: u32, pub hunk: u32 }  // index into Model.files / its hunks
```

An item-level move (a hunk whose items are only partly paired) has no representation in the hunk label; if M1.5 wants it, add `item_moves: Vec<{from: HunkRef, to: HunkRef, byte range}>` there, not in M1.4.

---------------------------------------------------------------------

## Recommendations (all in one place)

1. Whitespace-only: use rule B (adjacency bit inside `token_*` nodes) with gap runs kept as tokens. 0 false positives in about 49 k single-site semantic hunks (44.5 k plus 4.5 k adjacency) and 3,357 mixed files; 99.94 % of pure reflow hunks labelled. Rule A is unsafe (4,523 false positives, macro adjacency). Rule C (CRLF equal to LF) is provably safe for rustc but needs an ADR 0011 wording change; without it a whole-file CRLF conversion is 27 % labelled.
2. Moved: tile the blank-trimmed hunk into root children; pair by exact bytes exactly once on each side; definition kinds of 2+ lines. Expect it to fire rarely at hunk level in real diffs. Decide whether M1.5 gets item-level edges.
3. Mechanical: K1, gate `n >= 3 && content >= 16 bytes && not whitespace-only && not punctuation-only`, deviants by exact removed side, confidence as above. K2 for renames later.
4. Plumbing: `parse_with` closure; node cap `3 * len + 4096`; token prefilter by ASCII-whitespace-stripped bytes; relation type internal.

## What I did not measure

- Linux, x86_64, debug builds, small thread stacks other than 256 KiB (release only).
- Real rename detection (`changes.rs`) with moves. Rust `use` aliasing, `cfg` or macro-generated items.
- Prevalence of whitespace-only and mechanical hunks in real PRs beyond the data above (all data is public). Python 3.9 and 3.10 stdlib pairs were missing.
- Calibration of the confidence formula, and any ground truth for "meaningful" groups beyond my reading of 34 samples.
- Mutation coverage: no `#[cfg]`/shebang/`macro_rules` repeat-pattern specific edits, no non-ASCII whitespace in sources (0 non-ASCII gap bytes found), no multiple semantic edits in one hunk.
- The cross-file `moved` experiments append to the end of a second file; insertion in the middle of a second file was measured only for same-file.
- The 5 % of same-file moves that found a hunk but did not tile are only partly explained (alt block, subset).

## Files

The scratch crate is not kept. The results are the tables above.
