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
- Rules come from the base-branch tip (the trunk root for a stack). If the merge-base or a parent holds a different config, its top-tier globs are added. Both oids are recorded in the model.
- Union only adds attention. A deliberate relaxation on trunk may show extra noise while an older config still lists the glob.
- A change to the config path is a top-tier hunk with a "rules changed" flag.

## Consequences
The config oid is part of the cache key and of every review-state record.

## Undo
Use the diff base only. Do that only if the noise proves worse than the risk.
