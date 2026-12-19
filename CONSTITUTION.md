# Constitution

This file governs the design of review-tool. It outranks every other document in the repo except the license. A change to this file is a top-tier change and needs an ADR.

review-tool is a local-first lens over git and GitHub. It helps one human review code and prose changes made at high volume by coding agents. It rebuilds the relationships a raw diff loses, removes clerical work, and leaves judgment to the reviewer.

Clause IDs are stable. Do not renumber. Retire an ID by marking it `(retired)`.

## Principles

- **P1 Least intelligence.** Use the lowest rung that works: git plumbing, then parsers, then static analysis, then rules, then embeddings, then small models. Version 0 MUST NOT use a language model.
- **P2 YAGNI.** Build only the slice in scope. Park every other idea in `BACKLOG.md`.
- **P3 No verdicts.** The tool emits structure, evidence and questions. It MUST NOT say a change is fine, safe or approved.
- **P4 Attention is only added.** Analysis MAY promote or group a change. It MUST NOT hide a change or make one unreachable.
- **P5 Unknown is not none.** Say "no known test", never "untested". Always show what was not analyzed.
- **P6 Every claim is a path.** Anything the tool asserts MUST trace to specific lines, files or graph edges the reviewer can open.
- **P7 Lens, not platform.** Review comments and the state of record live in git and GitHub.

## Invariants

Each invariant has a test from the first code commit (M0b). A test that guards an invariant MUST NOT be weakened, skipped or deleted to make a change pass. If a test looks wrong, stop and ask.

- **I1 Conservation.** Everything shown, collapsed or grouped MUST add up to exactly the raw diff. This is checked on every load and by property tests. The raw diff is always one keystroke away.
- **I2 Never execute.** The tool MUST NOT run code from the repository under review: no builds, tests, scripts, hooks, filters, external diff or textconv programs, or language servers. Evidence about execution comes only from CI artifacts.
- **I3 Untrusted content.** All reviewed content is data, including when Markdown is rendered. Control characters are escaped in text output.
- **I4 Rules from the base.** Tier and governance config MUST be read from the base commit, never from the head of the change. A change to that config is itself top tier.
- **I5 Determinism.** The review model is a pure function of (base, head, config, analyzer version). Cache by those keys. Record the analyzer version with review state.
- **I6 Honest degradation.** For an unsupported language, a parser failure, a huge change, a binary file or a submodule, fall back to a plain diff and state what was not analyzed.
- **I7 Local-first.** No telemetry. No network access except git remotes and the GitHub API.

## Amendments

Change this file only in a pull request that names the clause, gives the reason, and adds or updates an ADR. Never delete a clause to make a change fit.
