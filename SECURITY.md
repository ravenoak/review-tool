# Security

## Threat model in short

review-tool opens repositories it did not write, including ones an agent or an attacker shaped. It treats the repository, its config, its attributes, its refs and every file as untrusted data.

- It never runs code from a reviewed repo. That covers hooks, filters, textconv and external diff programs, merge drivers, fsmonitor, credential helpers, ssh commands from repo config, builds, tests and language servers.
- It opens repos with git config from the repo ignored, replace refs off, and no attribute lookups from the repo.
- It escapes control characters in text output, flags bidirectional and zero-width characters, and never renders reviewed HTML.
- It makes no network calls except git remotes and the GitHub API, and takes remote URLs from its own state, never from the reviewed repo.

Trusted by design: the user's own global git and ssh config, including `ProxyCommand` in `~/.ssh/config`. That is the user's code, not the reviewed repo's.

## Reporting

Use GitHub private vulnerability reporting on this repository. Do not open a public issue for a vulnerability. Include the repo state, the command, and what ran or leaked.
