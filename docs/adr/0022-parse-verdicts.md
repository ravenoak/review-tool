# ADR 0022: Parse verdicts (tree-sitter, Python and Rust)

Status: Accepted, 2026-12-25 (M1.3)

## Context
M1.3 decides whether each Python and Rust file parses, and says so in `not_analyzed`. It keeps no tree: M1.4 adds the code that reads one. The spec says "tree-sitter budgets use the progress callback". The spike (`docs/superpowers/spikes/2026-12-25-m1-3-parsers.md`, measured on macOS arm64, release builds) shows that a callback budget alone does not bound a parse. A 4 KiB Python file of repeated `\t=~` ran 3.8 s with 68 callbacks, and an 8 KiB one ran 15 s with 136. A callback fires about every 100 parser actions, and error recovery is quadratic inside them. A Rust file of repeated `r#"` is quadratic inside one token: 128 KiB ran 12 s with 2,626 callbacks, so 1 MiB would take about 770 s. The rulings are R54 to R60 in ADR 0018. This ADR holds the detail.

## Options
The bound on one parse:
1. The progress callback only (the spec text). Rejected: no budget is both safe for hostile input and large enough for real files (the p99 real file needs 1,113 to 1,615 callbacks, and 68 already cost 3.8 s).
2. A cap of a few KiB per file. Rejected: it drops most real files, and a hostile 4 KiB file already costs 3.8 s.
3. The recovery rule. Chosen. Stop at the first sign of error recovery (the C core logs it), with a read budget and a callback cap as backstops.

Markdown (comrak):
1. Add it in M1.3. Rejected: it would add 14 crates, two licenses (`BSD-2-Clause`, `Unicode-DFS-2016`) and an 8 MiB budget spent on a verdict that cannot fail, because comrak accepts any UTF-8.
2. Defer it to the first part that reads a Markdown tree (M1.4 or M3). Chosen.

## Decision
- **The bound (R54).** One function parses one side of one file. It serves the input in 4,096-byte chunks and counts the bytes it serves: a lexer that re-scans calls the reader again, so served bytes measure lexer work. A logger installed with `Parser::set_logger` sets a flag when the C core logs `skip_token`, `recover_to_previous`, `recover_with_missing` or `skip_unrecognized_character`. The logger cannot cancel a parse, so the progress callback returns `Break` once the flag is set (at most 100 parser actions later). The stops are: served bytes over `8 * len + 4 MiB`, callbacks over `len / 8 + 1024`, and any of the four messages. `recover_eof` and `detect_error` are not in the rule: they are logged for valid files (a valid 90 KB Python file logs `detect_error` 14 times, and a valid `x = [[[...]]]` 1,000 deep logs `recover_eof`). After any cancelled parse the parser is reset, because without `reset()` the next parse resumes the cancelled one and returns the wrong document's tree. Everything is a counter: no clock (I5). The tree-sitter crates are pinned with `=`, because the rule reads the text of log messages, which is not an API.
- **The verdict (R55).** The order is: served-bytes cap, then callback cap (both `parse_budget_exceeded`), then a recovery stop, then `root_node().has_error()` (both `parse_error`), else clean. A file has at most one parse reason. The old side is parsed first, then the new side, and the file stops at the first side that is not clean.
- **The aggregate (R56).** `Options::max_total_parse_bytes`, default 8 MiB, must be above 0. For each side parsed, the charge is the larger of the side's length and the bytes served for it (R54's counter), once per (blob pair, language). Before a pair is parsed, the side lengths are checked against what is left. After each side the charge is topped up to the bytes served, and if the total then passes the budget, this file keeps its verdict and every later file gets `parse_budget_exceeded` and no parse, in file order (as R36). A (pair, language) seen again reuses its first answer and is free. **The first text charged the length only.** A security review showed that this does not bound the work: a 4 KiB Rust file of `r#"` makes the lexer re-scan about 2.8 MB (700 times its length), so many small hostile files fit in 8 MiB of input and cost minutes, and the per-file cap `8 * len + 4 MiB` is a ceiling for one file, not a bound on the sum. Charging the served bytes bounds the lexer work and, through the callback cap, the parse actions of the whole model, with counters only. A normal file serves close to its length, so the capacity for honest source stays about 8 MiB. At the measured worst rate of 2.4 us/byte, 8 MiB bounds the parsing of one model at about 19 s, and typical code (0.33 us/byte) at about 2.7 s. The default is a guess to calibrate on the corpus in M1.7. One file can end past the budget, by at most its own per-file cap.
- **What is parsed (R57).** A file with line hunks after every diff bound, whose language is known and whose content kind is not `generated` or `lockfile`. The language comes from the new path (the old path for a deleted file), with the ASCII fold and the folded-spelling map of `content.rs`: `py` and `pyi` are Python, `rs` is Rust. Only the sides that exist are parsed. A binary file, an LFS pointer, a symlink, a gitlink and a file that is `too_large`, `bad_object` or `non_utf8` is never parsed.
- **`unsupported_language` (R58).** A file with line hunks, valid UTF-8, no known language, and content kind `code` or `test`. `.json`, `.toml`, `.md`, `.txt` and lockfiles are classified by path (ADR 0004) and never get it. A file the grammar cannot parse is `parse_error`: about 0.4 percent of real files on the spike machine (24 of 5,289 Rust files and 78 of 19,653 Python files). It keeps its plain diff and stays listed.
- **The three reasons hide nothing (R59).** `unsupported_language`, `parse_error` and `parse_budget_exceeded` leave the file its line hunks, as `non_utf8` does (R27). None of them excuses a file that has no line hunks (P4, I1).
- **No tree escapes, no recursion (R60).** `parse.rs` returns a verdict and never a tree. Every later walk over a tree must be iterative (`TreeCursor`): a 1 MiB file reaches tree depth 524,289, and a recursive walk overflows an 8 MiB stack at about 58,000.
- **The verifier.** It adds `parse_reason_mismatch` for an `unsupported_language` entry that the file's path, content kind and hunks do not allow, decided from the model alone with the engine's own function. It accepts the three reasons next to line hunks. It leaves `parse_error` and `parse_budget_exceeded` to the recompute, because they hide nothing (R59): a forged or missing one changes no line, so the only check that can catch it is the rebuild (`recompute`). This is deliberate.
- **Dependencies.** `tree-sitter` `=0.27.3` (default features off), `tree-sitter-python` `=0.25.0` and `tree-sitter-rust` `=0.24.2`, all MIT. They add 9 crates. `cc` runs the C compiler at build time, so **a C compiler is now a build requirement**. The C core reads no environment variable, opens no file and loads no library at run time (read from the sources, not traced).

### Measured (spike, macOS arm64, release, 1 MiB inputs)
- Under the policy, the worst `Recovery` stop took 1.48 s (Rust `1+1+...` on one line), the worst `TreeError` 1.66 s (Rust `m!{` repeated), and the worst valid, deep input 2.42 s (Python `x = [[[...]]]`, 524,288 deep) and 649 MiB peak (Rust `-` repeated).
- Python `~in ` at 1 MiB stops in 0.3 ms (it ran for hours unbounded), `\t=~` at 8 KiB in 2.6 ms (15 s unbounded), and Rust `r#"` at 1 MiB is bounded by the read cap (0.86 s).
- Zero false rejects and zero false accepts on 5,289 Rust and 19,653 Python real files.
- The logger makes valid parses about four times slower: 0.31 us/byte against 0.077 us/byte.
- Markdown (comrak 1.4.0), kept for the later part: every 1 MiB adversarial case finished under 100 ms, with up to 265 MiB peak. `try_parse_document` cancels after `len / 16 + 1024` steps (the highest real use is 20 calls per KiB), and block quotes reach depth 1,048,577, so walks must be iterative there too.

## Consequences
Every Python and Rust file gets a verdict, and a file that does not parse is a plain diff that stays listed. The model gains three reasons. A new build requirement (a C compiler) and nine crates come with it. Parsing runs twice in `check` (the engine, then the recompute), so the cost of a check is two bounded parses per file.

Risks:
- The message text is not an API. A tree-sitter bump can change it without a compile error. The exact pin, the test `recovery_rule_fires_on_the_four_messages` and one hostile test per input are the guard. An issue asks upstream for a work counter or a timeout API.
- `tree-sitter-python` is 15 months old, so new syntax is `parse_error` (a plain diff, never a hidden hunk).
- The C code runs on hostile input, and one 1 MiB parse can use up to 649 MiB. Files are parsed one at a time, and no tree is kept.
- Not measured: Linux, x86_64, gcc, and debug-profile times (recorded in the code comments of `parse.rs` once measured).

## Undo
Drop the three reasons and the three crates, and keep the R54 rule as the design for a later try. The spec line "Tree-sitter budgets use the progress callback" is replaced by the recovery rule in this ADR.
