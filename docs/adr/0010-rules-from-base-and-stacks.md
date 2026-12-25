# ADR 0010: Where rules and diff ranges come from

Status: Accepted, 2026-12-19

## Context
I4 says rules come from the base. Two cases need a precise answer. In a stacked change, the base is the parent's head, which is itself under review: a parent that relaxes the config would change how the child is classified, silently. For a branch, the base-branch tip and the merge-base can hold different configs.

## Options
1. Read config from the diff base only.
2. Read from the trunk root of the stack and the base-branch tip, and add the merge-base and parent globs on top.

## Decision
Option 2.
- Diff range is merge-base..head (GitHub's three-dot form). For a stacked change it is parent-head..head.
- Rules come from a rules source: `--rules REV`, which defaults to the `--base` value. The reviewer names the trusted tip, which is the trunk root for a stack. If `--base` is a stack parent or an agent branch, the reviewer must pass `--rules`, because that content is under review. If the merge-base or a parent holds a different config, its top-tier globs are added. The model records every rule-source commit oid and whether `--rules` was explicit, and the CLI prints them on every run. A later tool-held default (M2) may name a trusted ref per repo.
- Union only adds attention. A deliberate relaxation on trunk may show extra noise while an older config still lists the glob.
- A change to the config path is a top-tier hunk with a "rules changed" flag.

## Consequences
The ordered list of rule-source commit oids is part of the cache key and of every review-state record.

## Undo
Use the diff base only. Do that only if the noise proves worse than the risk.

## Update
Updated: 2026-12-19, M0b. Implemented as written, with these limits and details:
- **One rules commit.** `rules.oids` has exactly one entry in M0b. The union with the merge-base and parent configs, and the "rules changed" flag, are M1. The config file is not parsed: the model records its blob oid only.
- **Default is recorded.** Without `--rules`, the rules commit is the one `--base` resolves to (not the merge-base), the model says `rules.explicit: false`, and the CLI prints `(from --base)` on stderr. With `--rules`, it prints `(explicit)`. `model` and `check` take `--rules`. `raw` has no `--rules` and prints `(from --base)`.
- **`config` field.** `config.source` is `rules` if the rules commit has `.review-tool/config.toml`, else `builtin`, and `config.oid` is the blob id. A config over `max_blob_bytes` is read as `builtin` with `config.reason: "too_large"` (the field is absent otherwise). It is not a file of the diff, so it is not in `not_analyzed`. Config in `head` or in the work tree is never read. `source` is `rules` whether the commit came from `--rules` or defaulted to `--base`, so it never names a different commit than the one that supplied the file (#9, renamed from `base` before the schema was frozen; `schema_version` stays 0).

Updated: 2026-12-25, M1.1. The union is R41 (ADR 0020). `rules.oids` becomes the rules commit, the merge-base and, when `--rules` is explicit, the `--base` commit, in that order and without repeats. The rules commit's config is the full rule set. The other two add `t0` globs only, and a bad one adds nothing. The "rules changed" flag is R43. The config is parsed from M1.1, so the "not parsed" and "exactly one entry" limits above end with Task 4 and Task 5 of the M1 plan.
