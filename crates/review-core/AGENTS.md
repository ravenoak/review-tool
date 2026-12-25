# AGENTS.md for review-core

Read the root `AGENTS.md` and `CONSTITUTION.md` first. This file adds the rules that protect the invariants inside this crate. Each rule names the ADR that explains it.

## Reading a repository (I2, ADR 0008)

- Open a repository only through `Repo::open`. It uses `hardened_options()`: isolated, repo-local config sections rejected, replace refs off, commit-graph off. Do not call `gix::open`, `gix::open_opts` or `gix::discover` anywhere else.
- Never read a repo-local config value. `config_snapshot().string(key)` is not filtered, so it would return one.
- `Repo::open` refuses alternates, shallow, grafts, reftable and sha256 repositories. Do not weaken a refusal to make a fixture open.
- Never call gix's diff or merge resource caches, `diff_tree_to_tree` or `Tree::changes()`, and call no API that reads attributes. They read the index and `.gitattributes`. Use `file_changes`, which builds its own attribute-free `blob::Platform`.
- The rename search must never read a blob over `max_blob_bytes` (R29, ADR 0008). Do not call `gix_diff::tree_with_rewrites`: its pipeline skips the size threshold for renames. `changes.rs` drives `gix_diff::rewrites::Tracker` itself and keeps over-cap blobs out of it, by header size. A change to that code needs a test that reads no blob above the cap, using `DiffStats::largest_rename_read`.
- Read a blob's size from its object header (`Repo::blob_size`) and compare it with the cap before `read_blob`. A gitlink oid is not in the object store: check the mode before any lookup.
- Treat tree modes as data that can lie. Use the fallible gix conversions, never one that panics on a wrong kind.
- Never panic on repository or model content: no `unwrap`, `expect`, unchecked indexing or unchecked arithmetic on values that came from either. Use checked or saturating arithmetic.
- No `std::process::Command` and no `unsafe` in this crate. clippy and `unsafe_code = "forbid"` enforce both. Do not add `#[allow]` to get around them.
- No network (I7). `cargo deny` bans the HTTP crates. Do not add a dependency that pulls one in.

## Output (I3, I5, ADR 0012)

- Every string that carries repository bytes goes through `escape_text`: paths, names, revision text, object text. Error text is built with `shown` (clips and escapes) or `git_error`, which uses it.
- Serialized values are ordered and deterministic. No `HashMap` or `HashSet` in anything that is serialized or whose iteration order reaches output. Use `Vec` or `BTreeMap`.
- A change to anything under `src/` changes `analyzer_version` through `build.rs`. That is intended.

## Rules and config (I4, ADR 0010)

- Read rules and config only from the rules commit's tree, never from `head` or the work tree.

## The verifier (I1, ADR 0009, ADR 0017)

- Treat a model as hostile in `check_conservation`: checked arithmetic, no panic, no allocation sized by model values.
- `apply_hunks` clamps and is never a validator. Call `validate_hunks` first.
- A new check gets a stable error code and a test that fails without it.

## Identity (ADR 0013)

- Fingerprint and id inputs are length-framed. Do not use separator bytes. Build `file_identity` only with `line_file_identity` and `empty_hunk_file_identity`. A change to the layout changes every stored id, so it needs an ADR update.

## Tests

- Write the failing test first and commit it alone.
- Never weaken, skip or delete a test to make code pass. If a test looks wrong, stop and ask.
- Run system `git` on a scenario only if `review-testkit::git_safe_scenarios()` lists it. Trap scenarios (`review-testkit::trap_scenario_names()`: `config_trap`, `poisoned`, `hostile_tree`) never get a git call after their config write. A new scenario goes in `git_safe_scenarios` or in that list.
- Fixtures are synthetic, with invented names.
