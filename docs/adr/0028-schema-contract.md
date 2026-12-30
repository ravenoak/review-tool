# ADR 0028: The schema contract

Status: Accepted, 2026-12-27 (M1.7)

Amended 2026-12-29 (M3.1, ADR 0030, R98): M3 adds node, edge and reason values in four parts. It bumps `schema_version` once, to 2 in M3.1, and keeps it unstable until the M3.5 freeze, so version 2 is the first version this ADR freezes after M1. Nobody outside this repo reads version 1. The rules below hold from the M3.5 freeze.

## Context
ADR 0012 says the model JSON carries `schema_version`, that it is `0` until M2 consumes it, and that after the freeze "the schema only grows by adding fields". M1 is done when the engine's shape is final, so M1.7 freezes it: `schema_version` becomes 1, and `review-tool schema` prints a JSON Schema that says the shape. Spike M1.7 (`docs/superpowers/spikes/2026-12-27-m1-7-schema.md`, macOS arm64, debug builds, public data only) measured schemars 1.2.3 on the real types, the other ways to check a model against a schema, and what a reader of the schema trips on. This ADR holds the decisions and the rulings R93 and R94 (rows in ADR 0018). The rename of `coverage` to `test_links` (#122) is R94 and is part of the freeze: after version 1 it would be a break.

The schema says what the engine writes. It has no reader: nothing in this repository parses a model back.

## Options
How to make the schema:
1. Write it by hand. Rejected: 27 types and 77 descriptions would drift from the code. A derive cannot.
2. Derive it with schemars. Chosen.

How to check a model against the schema in the tests (Task 46):
1. `jsonschema` 0.68. Rejected. With default features it adds 108 packages, among them reqwest, hyper, rustls and tokio, which `deny.toml` bans (I7). With no default features it adds 27, and `cargo deny` still fails: a `MIT-0` license, and `tokio` through `js-sys`, `getrandom` and `ahash` for a target other than the host (`cargo deny` reads every target). It is a 0.x crate with three releases in 14 days.
2. `boon` 0.6.1. Rejected. It adds 36 packages, including the ICU data crates, and fails `cargo deny` in the same two ways. Its last release was 2025-01-07.
3. Our own validator in `review-testkit`, about 120 lines. Chosen. The schema uses 11 keywords (`type`, `const`, `enum`, `minimum`, `maximum`, `required`, `properties`, `additionalProperties`, `items`, `oneOf`, `$ref`). The validator errors on any other keyword and on a `$ref` it cannot resolve, so a schemars upgrade that starts to emit `anyOf` or `format` fails a test and does not pass unseen. The spike's prototype agreed with both crates on 81 files (68 valid models and 13 corrupted ones). Task 46 built it: `crates/review-testkit/src/schema_check.rs`, about 250 lines with comments. It is test support. No product code calls it, and `review-testkit` is a dev-dependency only. The one new edge is `serde_json` in `review-testkit`, with the features `review-core` already asks for, so `Cargo.lock` gains a line and no package.

Key order:
1. Turn on schemars `preserve_order`. Rejected. `properties` would come out in declaration order, the same as the model, but it adds `indexmap`, turns on `serde_json/preserve_order` for every crate, and makes the schema bytes depend on a feature that another dependency could turn on. The diff against the sorted file is 1,064 lines. The model JSON has no map and would not change. Without it, `properties` and `$defs` come out sorted by name, and `required` and `enum` keep the declaration order.

Which schema is printed:
1. Print a closed schema (`additionalProperties: false` on every object). Rejected. A consumer that saved the schema of version 1 would then reject a later model of the same version that only added a field, which ADR 0012 allows.
2. Print an open schema, and close a copy in the tests. Chosen.

Where the derive lives:
1. Behind a cargo feature. Rejected. It saves six packages only for a build without the CLI, and the CLI command and the tests both need it.
2. In `review-core`, always on. Chosen. The orphan rule means the impls live in `review-core` or in a crate that mirrors all 27 types.

## Decision
- **Dependency.** `schemars = "=1.2.3"` with `default-features = false` and `features = ["derive"]`, in `review-core`. Pinned with `=`, like the gix crates, so that a patch release cannot change the schema bytes. It adds six packages to `Cargo.lock`: `schemars`, `schemars_derive`, `serde_derive_internals`, `ref-cast`, `ref-cast-impl` and `dyn-clone`. All are MIT or Apache-2.0. Two are proc macros that read only our own source. `ref-cast` has a build script that runs `rustc --version`, as `serde_core` does. `deny.toml` is unchanged and `task deny` passes. `serde_json` gets the named feature `alloc` from schemars. It adds no code, because `std`, which `review-core` already asks for, turns on `serde_core/alloc`. `preserve_order` stays off.
- **Derive.** `#[derive(schemars::JsonSchema)]` on the 27 types that `Model` reaches. `Options` is not one of them. The derive compiled on all 27 with no attribute.
- **Settings.** `model_schema()` in `review-core` builds `SchemaSettings::draft2020_12().for_serialize()` with the `RestrictFormats` transform, and prints the root schema of `Model` as pretty JSON with two spaces of indent and one newline at the end.
  - `for_serialize()` describes what the engine writes. The default (`schema_for!`) describes what a type reads, and it drops 10 names from `required`: nine on `ModelFile` (`old_path`, `new_path`, the two `_bytes_hex`, the two modes, the two oids and `similarity_percent`) and `oid` on `Config`. They are `Option` fields that the engine always writes, as `null` when it has no value. A test guards this.
  - `RestrictFormats` removes the `format` names that schemars makes up for integers (`uint`, `uint16`, `uint32`, 16 in all). They are not standard.
  - The schema has `$schema` (the 2020-12 URI) and `title: "Model"` on the root, and no `$id`: an `$id` needs a stable URL, and there is none.
- **Six attributes**, written by hand. No other attribute was needed.

  | Field | Attribute | Why |
  |---|---|---|
  | `Model.schema_version` | `#[schemars(extend("const" = SCHEMA_VERSION))]` | The schema pins the number. A bump of `SCHEMA_VERSION` changes the schema, and the snapshot shows it. |
  | `Config.reason` | `#[schemars(with = "Reason")]` | Skipped when `None`. Derived alone it is `anyOf [Reason, null]`, and the engine never writes `null`. |
  | `Config.error` | `#[schemars(with = "String")]` | The same. |
  | `ModelFile.test_links` | `#[schemars(with = "graph::TestLinks")]` | The same. |
  | `ModelHunk.confidence_milli` | `#[schemars(with = "u16")]` | The same. |
  | `Edge.scope` | `#[schemars(with = "Scope")]` | The same. |

  A field that serde skips when `None` is not in `required`, so the `with` only removes the `null`. A new field of this kind needs the same attribute.
- **The printed schema is open.** It has no `additionalProperties: false`. The tests close a copy with a recursive transform (Task 46), so an emitted field that the schema lacks fails a test. Undo: apply the same transform to the printed schema.
- **`schema_version` is 1, and the shape is frozen.** In plain words: version 1 is the model JSON of M1.7. After it, the schema only grows by adding fields. The following keep the version:
  - Adding a field that is optional: absent from the JSON when it has no value, and not in `required`.
  - A change to a doc comment, which changes a `description` only.

  The following bump the version, and so need a new ADR (ADR 0009 says the same for the unit):
  - Removing a field.
  - Renaming a field.
  - Changing what a field means, its type or its range.
  - Adding a field that is always written, which is a `required` name that every older model lacks.
  - Adding a value to an enum. The printed schema lists every value, so a saved copy rejects a model that holds a new one. This is stricter than the reading of an open enum, and it is a decision of M1.7 (R93).

  The snapshot of the printed schema and the 14 snapshots of the model JSON show every such change as a reviewed diff. The snapshot of the printed schema shows a new enum value too.
- **The subcommand.** `review-tool schema` and `rvt schema` print `model_schema()` on stdout and nothing else, with exit 0. They take no argument. They read no repository and no stdin, build no model and print no provenance line. A write error gets the neutral text of the other subcommands (a closed pipe is quiet, with exit 2). R95, written with ADR 0029, records the command.

## Bounds
| Bound | Value | Reason |
|---|---|---|
| Output size | 24,774 bytes, 768 lines, measured. 25 `$defs`, 77 descriptions (9,774 bytes of the total). It grows with the types and with the doc comments. | The snapshot shows every change. |
| Input | None. The command reads no argument besides the program name, no stdin and no repository. | A hostile input has nowhere to enter. |
| Work | The schema is built from the types, in one pass. No clock, no hash map order, no random value. | I5. 20 runs in 20 processes gave one SHA-256 in the spike, and a test compares two processes. |
| Stack and memory | Fixed by the types, not by any input. | The recursion of schemars is over the type tree. |

## What the schema does not mean
- It says the shape of a model: the keys, their types, the values a key may have, and which keys are always there. It does not say that a model is correct.
- A model can fit the schema and not add up to its diff, or have a wrong id, or a hunk in two cohorts. `check` is the test of correctness (ADR 0017). The schema is not.
- A model that fits the schema can still be one that the engine would never write: the schema cannot say that a hunk id is the hash of its fingerprint, or that `file` indexes into `files`.
- It does not say which values the engine emits today. An enum lists every value of the type, including ones that no fixture reaches.
- The `description` texts are the doc comments of the types. They explain a field to a reviewer of this repository, and they name rulings (R42, R88). They are not a contract. The shape is.
- An open schema says an object may hold a key that it does not list. It does not say such a key is meaningful.

## Known limits
Each limit has an issue. The limits of the test-only validator are #153. A closed stdout that exits 0 is older than this ADR (#154).
- **The fixtures do not emit every enum value (#136).** No fixture emits `Config.reason`, 6 of the 14 `Reason` values (`diff_budget_exceeded`, `diff_work_exceeded`, `hunk_cap_exceeded`, `parse_budget_exceeded`, `rename_limit_exceeded`, `too_large`), 7 of the 11 `SymKind` values, `DocState::deleted` or `Scope::glob`. The schema has them, because it comes from the types. Unit tests in `crates/review-core/src/schema.rs` serialize each variant of the 13 enums alone and check that its subschema allows it, and that the `ALL` list next to the enum is the schema's list, so a new variant that is not listed fails. They also validate a `Config` with a `reason` and with an `error`, a `governs` edge with `Scope::glob`, and a deleted doc node.
- **`Node` loses the all-or-none rule of the seven symbol fields (#137).** The fields are `flatten`ed from an `Option`, so the schema lists seven optional keys. A symbol node with only `name` fits the schema. The Rust type holds the seven as one `Option`, so the engine cannot write a part of them, and the verifier (`graph_symbol`) checks the whole set when it is there.
- **The descriptions carry ruling numbers and hard line breaks (#138).** In the spike's count, 37 of 77 name a ruling and 40 hold a `\n` inside a sentence, because the comments are wrapped. A few say `NonUtf8` where the JSON says `non_utf8`, and a few tell history. A tool user reads this as noise. A clean-up needs edits to about 40 doc comments, or a transform that strips them.
- **The schema is for output only (#139).** Nothing reads a model back, and no type has `Deserialize`. A reader that wants one would need hand-written `Deserialize` impls, and the schema would then need a check against them.
- **Draft-07 consumers (#140).** Draft 2020-12 allows `description` next to `$ref`, and the schema uses it. A tool that knows draft-07 only ignores the siblings of a `$ref`. schemars has a `RemoveRefSiblings` transform. It was not tried.
- **A schemars upgrade may change the bytes (#141).** The version is pinned with `=`, and the snapshot `cli__schema` is a reviewed diff. A change that comes from a new transitive feature (such as `preserve_order`) shows up the same way. The spike ran on schemars 1.2.3 only.
- **A new enum value bumps the version (#142).** ADR 0012 says "only grows by adding fields" and does not mention enums. This ADR rules that a new value bumps `schema_version`, because a saved schema rejects a model that holds a value it does not list. The cost is a bump for each new `Reason` or symbol kind. Undo: say in the ADR that a consumer must treat an unknown value as unknown, and mark the enums open in the schema.
- **Numbers carry no range beyond the type (#143).** `confidence_milli` is 0 to 1000 in the doc comment, and the schema says `integer`, 0 to 65,535. `usize` fields have no maximum.
- **Five enums read oddly (#144).** `ChangeKind`, `DocState`, `EdgeKind`, `NodeKind` and `Reason` come out as a `oneOf` of one `enum` and several `const`s, because some variants have a doc comment. It is valid. It is hard to read.

## Consequences
- `schema_version` is 1, so the 14 CLI model snapshots changed on that one line. `analyzer_version` changes, because `build.rs` hashes `src/`, `Cargo.toml` and `Cargo.lock`. Both are said in the commits.
- `review-core` gains a dependency, six packages and one build script. A clean debug build of `review-core` took 0.9 s longer in the spike (14.6 s to 15.5 s).
- The doc comments of the model types are now public text. A change to one changes the schema snapshot.
- The validator is `review_testkit::schema_check` (`validate` and `close`). It is test-only. `crates/review-core/tests/schema.rs` runs it over the model of every fixture that has one (68 of 69, all but `unrelated`) against the closed schema, and over 13 corrupted models. Its own tests are `crates/review-testkit/tests/schema_check.rs`.

## Undo
Remove the dependency, the derive lines, the six attributes, `model_schema()` and the `schema` subcommand. `schema_version` cannot go back to 0 for a consumer that has already read 1, so a retreat from the freeze needs a new ADR. Each decision above names its own undo (the closed printed schema, `preserve_order`, `jsonschema` with `default-features = false` and an edited `deny.toml`).
