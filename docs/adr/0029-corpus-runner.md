# ADR 0029: The corpus runner

Status: Accepted, 2026-12-27 (M1.7)

## Context
ADR 0003 says the changes the tool is meant for come from private repositories, so real changes are listed in a manifest outside this repo and labeled C1, C2 and so on. Public evidence from them is limited to whether all of them pass conservation without a crash. Until M1.7 nothing read that manifest. The spec ("Corpus") and the M1.7 addendum say the runner is `task corpus`, that it runs on the owner's machine only, and that it is not part of `task ci`.

This repository is public. A line of output from a run can end up in a PR comment or an issue. So the design question is what the runner may print, and what a hostile manifest or repository can make it do. The rest follows from that. This ADR holds the decisions and the ruling R95 (a row in ADR 0018, with the `schema` subcommand of ADR 0028).

## Options
Where the runner lives:
1. A shell script that calls `review-tool check` for each change. Rejected. It needs a process for each change, it prints the error text of the tool (which holds paths and revisions), and a shell script would parse a manifest that may hold anything.
2. A subcommand of `review-tool` (`review-tool corpus`). Rejected. It would ship in the product a command that only the owner can use, and the CLI would then read a file in `~/.config`.
3. A bin in `review-testkit`, with the logic in a library module so tests call it. Chosen. It is test support, like `fixture`. The module is `review_testkit::corpus` and the bin is `corpus`. `review-testkit` gains a path edge to `review-core`. `review-core` already dev-depends on `review-testkit`, and Cargo allows a dev-dependency cycle. The unit tests inside `review-core` then link the library twice (once as the crate under test), and no type crosses between the two.

What the output holds:
1. A report file or JSON with the numbers (files, hunks, time). Rejected. Counts, sizes and times fingerprint a pull request (ADR 0003), and a file is something to leak. Calibration needs numbers, and it is not done here (see "What it does not do").
2. The error message of each failure. Rejected. Messages from `review-core` and gix hold paths, revisions and names from the private repository.
3. A label, `ok` or `FAILED` and a short fixed code, and one last line. Chosen.

How a manifest is read:
1. Parse it into `toml::Table` and read the keys by hand. Rejected. A typo in a key would be ignored.
2. `serde` with `deny_unknown_fields` into structs. Chosen. `toml` and `serde` are in the tree through `review-core`, with the same version and features, so `Cargo.lock` gains two lines in the `review-testkit` entry and no package.

## Decision
- **Where it runs.** On the owner's machine, by `task corpus`. `task corpus` runs `cargo run --release -q -p review-testkit --bin corpus -- {{.CLI_ARGS}}`. It is not part of `task ci`, and no hosted workflow runs it. AGENTS.md says agents and CI never run it and never read the manifest.
- **The path.** One optional argument, the manifest path. Without it the path is `$HOME/.config/review-tool/corpus.toml`. If `HOME` is unset or empty and there is no argument, the runner refuses (`home_not_set`). More than one argument is a refusal (`usage`). The library takes `HOME` as a parameter and reads no environment, so a test cannot reach the real file.
- **The layout.** An array of tables, `[[change]]`, with exactly six keys (the owner's first manifest kept a short text in `late_find`, and the runner accepts it, see the table):

  | Key | Type | Rule |
  |---|---|---|
  | `label` | string | `C` and one or more ASCII digits, at most 16 bytes, unique in the file (as text: `C1` and `C01` are two labels) |
  | `repo` | string | An absolute path, at most 4,096 bytes, no NUL. A relative path, or one that starts with `~`, is refused and is not expanded |
  | `base`, `head` | string | 1 to 256 bytes each |
  | `shape` | string | At most 200 bytes, no control character (C0, DEL or C1) |
  | `late_find` | bool, or a string | A string is for older manifests: at most 200 bytes, no control character, not kept. The runner does not read this key, so a string reads as not marked. Undo: make it a bool only |

  An unknown key (also at the top level), a missing key, a wrong type, a bad or repeated label, a refused `repo`, `base`, `head` or `shape`, a file over 1 MiB, more than 1,000 tables, or no table at all is an error before any repository is opened. `corpus/manifest.example.toml` shows the layout with invented names, and a test parses it.
- **Reading the file.** `metadata` first (the file must be a regular file, at most 1 MiB), then a read that stops at 1 MiB and one byte. `metadata` comes before `open` because opening a named pipe waits for a writer. The text must be UTF-8. The size is checked before the bytes are read, so a 1 GiB file costs nothing.
- **The check of one change.** In manifest order, all in process: `Repo::open` (the isolated gix options of ADR 0008), then `resolve_commit` for `base` and `head` and `merge_base`, then `build_model` with `Options::default()` and no `--rules` (so rules come from the base, I4), then `check_conservation`, the call that `review-tool check` makes. The repository is opened three times (the first only to tell an open failure from a revision failure). No program is run: the module has no process API, a lint denies one, and a test reads the source for it (I2).
- **The output.** In order, on stdout, one line per change and then one last line:

  ```
  <label>: ok
  <label>: FAILED <code>
  corpus: every change passed
  corpus: some change failed
  ```

  `<label>` is `C` and digits, the only manifest text ever printed. `<code>` matches `[a-z][a-z0-9_]*` and is at most 40 bytes. It is the verifier's stable code for a conservation failure (`recompute`, `graph_cohort`, `hunk_count` and so on: the first word of the message of `Error::Conservation`), or one of four fixed words:

  | Code | Meaning |
  |---|---|
  | `open` | `Repo::open` failed: no such directory, not a repository, or a layout that is refused |
  | `revision` | `base` or `head` is not one commit, or the two have no merge base |
  | `build` | Any other failure of `build_model`, or an error of `check_conservation` that is not a conservation failure |
  | `panic` | The check of this change panicked |

  A code from the verifier that does not match the pattern prints as `conservation`. A manifest error is one line, `corpus: manifest error (<class>)`, with a class from a fixed list: `home_not_set`, `usage`, `unreadable`, `too_large`, `not_utf8`, `invalid`, `no_changes`, `too_many`, `label`, `duplicate_label`, `repo`, `base_or_head`, `shape`. A manifest error prints no change line.
- **Exit codes.** 0 when every change passed, 1 when any failed, 2 for a manifest error or an output that could not be written.
- **Why no count, no time.** A line per change gives the labels, and the reader of the output knows how many there are only by counting lines, which the owner can choose not to paste. The runner prints no total, no number of files or hunks, no clock time and no size (ADR 0003). A test checks the whole output against a strict grammar, so a digit anywhere but in a label fails.
- **A panic does not stop the run.** Each check runs inside `catch_unwind`, so a panic in one change is `panic` for that label and the next change runs. The binary also installs a panic hook that prints nothing, because the default hook writes the panic message to stderr and the message can hold repository text. A test runs the library in a child process with `--nocapture` and a check that panics with a marker text, and requires that the marker is not on stderr.
- **Stderr.** The runner prints nothing there. What the OS or the Rust runtime prints on its own (an abort on stack overflow or on out-of-memory) is not under its control. A stack overflow message holds the thread name and id. An out-of-memory abort prints the size of the allocation that failed ("memory allocation of N bytes failed"), a number that repository content can drive, and stable Rust cannot replace that hook; ADR 0003 treats sizes as private. Neither holds manifest or repository text.
- **No file is written.** The runner opens the manifest for reading and the repository through gix. A test compares the listing of the manifest directory, the repository and the working directory before and after a run.
- **A symlinked `repo` is followed.** The path is the owner's own and gix opens a directory through a symlink. The runner does not look at the target. A test shows that a link to a fixture repository gives `ok`.
- **What `ok` says.** The model was built from the repository with the default options, and the verifier found it accounts for the diff. It does not say the model is a good one, that no budget ran out, or that a flag is right. A model that stopped on `max_total_parse_bytes` still passes.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| Manifest file | 1 MiB, a regular file, UTF-8 | Checked with `metadata` before the read, and by a read that stops at 1 MiB and one byte. |
| `[[change]]` tables | 1,000 | Refused after the parse, before any repository. The parse is bounded by the file size. |
| Nesting | The limit of the `toml` crate | A test with 1 MiB of `[`, of `{a=` and of `[[a]]` gets a refusal and not a stack overflow. |
| Label | `C` and digits, 16 bytes | The label is printed, so its size is bounded. |
| `repo` | 4,096 bytes, absolute, no NUL | Never printed. |
| `base`, `head` | 1 to 256 bytes | Never printed. |
| `shape` | 200 bytes, no control character | Never printed or used. A text for the owner. |
| Failure code | 40 bytes, `[a-z][a-z0-9_]*` | Printed, so it is checked again at the print. |
| Output | one line for each change and one last line | About 20 bytes a line. |
| Time and memory of one change | Not bounded by the runner | See Known limits. |
| Timing in the output | None | ADR 0003. |

## What it does not do
- **It makes no calibration report.** The runner prints no numbers. It does not calibrate `max_total_parse_bytes` (#71) or the confidence weights of `mechanical` (R65, ADR 0023). Both need numbers from the corpus, and numbers are what ADR 0003 keeps out of this repository. If a run shows a model that stops on the parse budget, that is a finding for an issue with no numbers in it.
- It does not run `raw` or `model`, compare two runs, or keep state between runs.
- It does not read `late_find` or `shape`. They are for the owner.
- It does not check that a repository is the one the manifest means, or that a revision still exists next week.
- It never reads a manifest in a test: every test gives a synthetic manifest in a temp dir, and every run of the binary in a test starts from an empty environment.

## Known limits
Each limit has an issue.
- **No calibration (#145).** #71 and the weights of R65 stay uncalibrated. See above.
- **A stack overflow aborts the whole run (#146).** The checks run in the main thread of one process. `catch_unwind` does not catch a stack overflow, an abort or an out-of-memory. The labels printed before it stay on stdout. The engine is written not to recurse on input, and its tests cover that in places (ADR 0027 for cohorts), so this is a defense in depth that is not built. A thread for each change would not help: an overflow in any thread aborts the process.
- **A symlinked `repo` is followed (#147).** Said above. A manifest that lists a symlink to a repository the owner did not mean would run on that repository. The owner writes the manifest.
- **The time and memory of one very large repository are not bounded by the runner (#148).** The engine's own bounds apply (ADR 0009, ADR 0022), and a change over 250,000 entries is `build`. The runner has no timeout and no memory cap.
- **The manifest cannot pick options (#149).** Every change runs with `Options::default()` and rules from the base. A change that the owner reviews with a flag cannot be run that way.
- **`build` is a coarse category (#150).** A refused change (too many entries, a path over the bound) and an unexpected error give the same word. To see the message, the owner runs `review-tool check` on that change by hand, which prints text for the owner's eyes.
- **The code of a conservation failure is not a closed list in the runner (#151).** It is the first word of the verifier's message, checked only for its shape. A new code in `review-core` shows up as it is. A word that is not shaped like a code prints as `conservation`.
- **The size check has two layers and a test sees one (#152).** A mutation that drops only the `metadata` size check passes every test, because the bounded read refuses the file at once. The `metadata` check is there so a huge file is not read at all. A test that a refused file is not read would need an I/O counter.
- **`task` echoes its command line.** `task corpus -- PATH` shows `PATH` in the terminal, as every shell does. Run it without an argument, or without pasting the terminal, when the path is private.

## Consequences
- `review-testkit` gains `review-core` as a dependency, and `serde` and `toml` with the features `review-core` uses. `Cargo.lock` gains three lines in the `review-testkit` entry (`review-core`, `serde`, `toml`) and no package. No build-time code runs that did not run before.
- `review-core`'s unit tests now link the library twice: as the crate under test, and through `review-testkit`, which depends on it. No type crosses, because the testkit's public functions that the unit tests call (the scenarios) name no `review-core` type.
- `AGENTS.md`, the spec ("Corpus") and `corpus/manifest.example.toml` say what the runner is.
- The tests are in `crates/review-testkit/tests/corpus.rs`: the parser (each refusal), the runs of the real binary on fixture repositories, the poisoned fixture (the sentinel does not exist after the run, with the positive control in `review-core/tests/never_execute.rs`), a hostile manifest, a panic, and a strict grammar for every stdout. They use no real manifest.
- The step that runs `task corpus` on the real manifest is the owner's. What goes into a PR from it is `corpus: every change passed`, or the failure class, with no names and no counts.

## Undo
Remove `corpus.rs`, the `corpus` bin, the `corpus` task, the two dependencies and the dependency on `review-core` in `review-testkit`. The ruling R95 loses its second half. Each decision above names what to change: print more (a decision for ADR 0003 first), add a subcommand, add a thread for each change.
