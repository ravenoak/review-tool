# AGENTS.md

Operational rules for agents and humans working in this repo. The design lives in `CONSTITUTION.md` and `docs/adr/`.

## Commands

- `task ci`: the merge gate. Run it before every PR. Hosted CI runs the same task on Linux and macOS.
- `task privacy`: local only. Scans tracked files and branch commit messages against a denylist kept outside the repo. Run it before every PR.
- `task corpus`: local only, on the owner's machine. Runs the real changes listed in `~/.config/review-tool/corpus.toml` (ADR 0029). Agents and CI never run it and never read that file. The output is pass or fail only: a label and `ok` or `FAILED <code>` for each change, then one line. Tests use synthetic manifests in temp dirs.
- Do not add a hosted-CI step that the local gate lacks, except the Linux `strace` exec check (ADR 0015).

## Hard rules

- **Public repo.** Never name a private repository, path, PR or file from the user's other work. Corpus changes are labeled C1, C2 and so on. Never state how many there are. Fixtures are synthetic, with invented names.
- **Never execute reviewed code** (I2). No `std::process::Command` in our crates, except test-support code that builds fixtures and, in M5, the one `gh auth token` call in `review-github` (ADR 0008). Open repositories with the isolated gix options from ADR 0008, and never shell out to `git` on a reviewed repo.
- **No network** in `review-core` (I7).
- **Rules from the base** (I4). Never read tier or governance config from head or the worktree.
- **Attention is only added** (P4). A classifier may add a flag. It may not hide a hunk.

## Workflow

- Test first. Commit the failing test, then the code that passes it. Do not change a test and the code it covers in one commit without saying so in the commit message and the PR.
- Never weaken, skip or delete a test to make it pass. If a test or invariant looks wrong, stop and ask.
- Small commits, signed off (`git commit -s`). Commit email is the repo-local noreply address. Do not change global git config.
- Explain every new dependency in the PR that adds it: what it is for, license, maintenance status, build-time code it runs.
- Record each design decision as a short ADR in `docs/adr/`. Park ideas in `BACKLOG.md`.
- Number each review ruling (R34 and up) and add it to `docs/adr/0018-m0b-rulings.md` in the PR that cites it. Name review findings F1, F2: C1 and I1 are taken.
- File a GitHub issue for each gap or deferred finding when you find it. `BACKLOG.md` is for ideas.
- Each commit builds (`cargo check --all-targets`). A RED stub fails closed.
- Never ask for a token in chat. Read credentials from the environment, or from `gh auth token` in M5.
- Report evidence with each milestone: what was tested, what was not, known gaps, deviations. Say "works" only for what you ran.

## Layout

`crates/` code (created per milestone; `crates/review-core/AGENTS.md` has the engine rules) · `docs/adr/` decisions · `docs/superpowers/` specs and plans · `crates/review-testkit/` synthetic repos for tests (fixtures are built by code, not stored) · `corpus/` corpus manifest example only.
