# ADR 0020: Config schema, tiers and the rules union

Status: Accepted, 2026-12-25 (M1.1)

## Context
ADR 0005 puts the built-in top-tier paths in the tool and leaves "tiers below the top" and the replace-or-extend rule to this ADR. ADR 0007 fixes the file (`.review-tool/config.toml`, TOML, its own `version` key). ADR 0010 says top-tier globs from the merge-base and the parent are added to the rules commit's, and that a change to the config is a top-tier hunk with a "rules changed" flag. M0b only recorded the config blob id (R26, R34). The config is read from a commit an agent may have influenced, so it is hostile input: its size, its glob count and its matching time need bounds.

## Options
Schema:
1. Flat arrays of globs per tier. Small, easy to review in a diff.
2. A list of `{ glob, tier }` rules. More room to grow, longer to read.

Replace or extend:
1. A config replaces the built-ins. An empty or wrong config would remove governance from the top tier.
2. A config extends the built-ins and can raise any path, but can lower only a path no built-in glob matches.
3. A config can only raise. It could not mark `vendor/**` or generated output as low attention.

## Decision
Schema option 1, extend option 2. The rulings are in ADR 0018.
- **R39 schema.** `version = 1` (integer, required). `[tiers]` with optional string arrays `t0`, `t1`, `t2`, `t3`. `generated = [...]`. `[[governs]]` with `doc` (a path) and `paths` (globs). Any other key at any level is `unknown_key`. A `version` that is an integer other than 1 is `unknown_version` and is checked before keys. A missing or non-integer `version` is `parse_error`.
- **R40 tiers.** `t0` is the most attention and `t3` the least. A path takes the highest tier any glob gives it, from the built-ins and from every rule source. A path no glob matches is `t2`. The built-in `t0` list is ADR 0005, and the built-in `t3` list is the known lockfile names. The built-in match is a floor: a config glob can raise any path, and can lower only a path no built-in glob matches. The built-in `t0` globs match with ASCII case folded, because macOS and Windows checkouts are case-insensitive and `agents.md` is `AGENTS.md` there, so a head could add a governance file under another spelling (the fold is ASCII only, as `gix-glob` folds; a Unicode case pair such as the Kelvin sign is not covered). Globs from a config and the built-in `t3` lockfile names stay case-sensitive: the user chose that spelling, and a config can only add attention through `t0` to `t2`. On a rename the hunk takes the higher tier of the old and the new path.
- **R41 union.** `rules.oids` lists the rules commit, the merge-base and, when `--rules` is explicit, the `--base` commit, in that order and without repeats. Each commit's config is read with the same cap and parser. The rules commit's config gives the full rule set. The other two add `t0` globs only, because union only adds attention (ADR 0010). The model's `config` describes the rules commit's config.
- **R42 config errors.** A config that exists at the rules commit but is unusable (`parse_error`, `unknown_version`, `unknown_key`, `invalid_glob`, `negated_glob`, `too_many_globs`, or the existing `too_large`) is not applied, and the built-ins apply. `config.error` carries the code (absent when fine; `too_large` stays in `config.reason`, R26). Every hunk then carries the flag `config_error`, because classification is degraded for the whole model. A bad config at the merge-base or `--base` commit adds nothing and sets no error.
- **R43 rules changed.** A hunk whose file has an old or new path under `.review-tool/` has tier `t0` and the flag `rules_changed`.
- **Glob dialect.** Gitignore style, matched by `gix-glob` against the repo-relative path, case-sensitive for config globs (the built-in `t0` globs fold case, R40). A pattern with no slash matches the file name at any depth. A pattern with a slash is anchored at the root. `*` and `?` do not cross `/`; `**` does, as in git. A leading `!` is refused (`negated_glob`). An empty glob, a glob of only white space and a glob ending in `/` are `invalid_glob` (a trailing slash names a directory, and a file path never is one: write `dir/**`).
- **Built-in additions to ADR 0005's list** (all `t0`): `.github/actions/**` (composite actions run in CI like workflows), `.github/dependabot.yml`, `renovate.json` and `.github/renovate.json` (dependency bots decide what is updated). `.github/CODEOWNERS` is covered by the `CODEOWNERS` glob. Not all of `.github/**`: issue templates would be noise. The built-in list also holds nested forms, `**/.claude/**`, `**/.cursor/**` and `**/.cargo/config.toml`, so a directory below the root counts.
- **Bounds**, constants in `config.rs`: `MAX_CONFIG_GLOBS = 2048` (tiers, `generated` and `governs` paths together), `MAX_GLOB_BYTES = 256`, `MAX_GLOB_WILDCARDS = 8` (each `*`, `?` and `[`). Past the count is `too_many_globs`; past a length or a wildcard count is `invalid_glob`. The check runs before any glob is compiled. The whole config is refused, not the one glob, so a config never applies in part.
- **Matching time.** The `gix-glob` 0.30 matcher is git's wildmatch: a recursion limit of 64 and abort-all pruning. At these bounds it is not exponential. Measured (release build, 4,095-byte paths): the slowest designed shape, four `**` groups against 2,047 one-letter directories, takes about 0.12 ms, and a search over shapes of at most eight wildcards found nothing past 0.7 ms. The time is polynomial, growing with the path length and with the number of `**`. The bounds limit one glob. They do not limit the product of globs, paths and files: 2,048 such globs cost about 0.25 s of one 4,096-byte path (4.2 s in a debug build), and there are up to `max_changed_files` paths. That product is not bounded here. See the open issue for a work budget.

## Consequences
A repo can mark generated and vendored paths as `t3` and raise its own paths, and cannot weaken a built-in top-tier path. A broken config makes the whole model say so on every hunk. The glob bounds are small beside any real config.

## Undo
Change the schema with a new `version`. Reading `version = 1` stays supported or becomes `unknown_version`, never a silent reinterpretation.
