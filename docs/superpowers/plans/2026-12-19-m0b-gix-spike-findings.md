# gix 0.91.0 spike findings (appendix to the M0b plan)

Verified on 2026-12-19 on macOS arm64 with synthetic repos only. The spike code is not committed. Treat the signatures as facts and the gaps in the last section as open.


Date 2026-12-19, rustc/cargo 1.100.1, macOS (Apple Silicon), git 2.56.1 (fixtures only). Everything is synthetic.
Project: `the spike directory (throwaway, not committed)` (run `./make_fixtures.sh` once, then `cargo test`).
Fixtures are built with `env -i`, `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`, fixed author/committer and dates, `core.hooksPath=/dev/null`.

Test result lines from `cargo test` (all pass, 25 tests):

```
blob_diff.rs    test result: ok. 10 passed; 0 failed
objects.rs      test result: ok. 6 passed; 0 failed
open_config.rs  test result: ok. 3 passed; 0 failed
replace_refs.rs test result: ok. 1 passed; 0 failed
tree_diff.rs    test result: ok. 5 passed; 0 failed
```

## Headline facts and gotchas

1. `snapshot.string(key)` is NOT filtered. `Repository::config_snapshot().string("core.fsmonitor")` still returns the repo-local value even when `filter_config_section` rejects repo-local sections. Its doc says so: "takes the most recent value ... even if from a file with reduced trust". The filter only gates gix's own internal lookups, `Snapshot::trusted_program/trusted_path`, and `gix_config::File::string_filter(key, &mut filter)`. Config is loaded in full; the filter is applied at lookup, not at load. `Repository::filter_config_section()` is `pub(crate)`, so you must keep your own copy of the fn (`reject_repo_local`) to use with `plumbing().string_filter(...)`.
2. `filter_config_section` takes a plain fn pointer, `fn(&gix::config::file::Metadata) -> bool`. No captures.
3. `gix::diff::blob`, `Repository::diff_resource_cache`, `Repository::diff_tree_to_tree`, `Tree::changes()` all need gix feature `blob-diff` (which pulls `attributes`: gix-filter, gix-attributes, gix-pathspec, gix-submodule, gix-command, plus `excludes`/`index`). Even `Tree::changes()` builds its resource cache with `repo.diff_resource_cache(...)` when you pass none (gix-0.91.0/src/object/tree/diff/for_each.rs:50). `diff_resource_cache` calls `index_or_load_from_head_or_empty()` and `attributes_only(&index, Source::IdMapping | WorktreeThenIdMapping)`, so it reads the index and `.gitattributes` blobs from HEAD's tree (src/repository/diff.rs:18-35, from source reading; not run, because it is not compiled in my build).
4. Rename detection needs gix-diff feature `blob`, which unconditionally pulls gix-filter and gix-command (`gix_diff::tree_with_rewrites` takes a `&mut gix_diff::blob::Platform`). So gix-filter and gix-command ARE in the dependency tree. gix-command is also pulled by gix-transport (via gix-protocol, an unconditional gix dependency) even with no transport features. The spike avoids all attribute and driver lookup by building the `Platform` by hand (empty attribute stack, no drivers, `Mode::ToGit`).
5. `tree_with_rewrites` emits inferred DIRECTORY renames as `Rewrite` changes whose modes are `040000`, in addition to per-file renames. Filter out any change with a tree mode (done in the spike). Plain added/deleted directories are not emitted as entries.
6. Rewrite `similarity: None` means an exact (100%) match. Fuzzy matches carry `Some(Similarity)` with score 0..=60000 (`.score()`, `.percentage()` rounded down, `.fraction()`). `b.txt -> b2.txt` with 1 of 20 lines edited gave 56972, which is 94.95% (git prints R094).
7. gix-imara-diff `Diff::compute_with` has `assert!(len < i32::MAX)` on both token lists, so it panics on more than 2^31 lines. Not reachable in practice, but guard on input size anyway.
8. `rev_parse_single("v1")` on an annotated tag returns the TAG object id, and `rev_parse_single("HEAD:path")` returns a blob/tree id. Always peel (`.object()?.peel_to_commit()` or the `^{commit}` suffix).
9. `lookup_entry_by_path("base.txt/")` (trailing slash) returns the entry for `base.txt`; `..`, `/`, `.`, `""`, NUL return `Ok(None)` (no panic, no error). Use `lookup_entry([b"a".as_slice(), b"b"])` for byte-exact, non-UTF-8 paths.
10. `gix` with `default-features = false` and no `sha1` feature fails with `compile_error!("Please set either the sha1 or the sha256 feature flag")` (gix-hash). gix-diff's own `sha1` feature also satisfies it through feature unification, so `sha1` on either crate is enough; I kept both.

## 1. Minimal feature set

Exact `[dependencies]` block (also `[dev-dependencies] proptest = "1"`, `similar = "3.3"`):

```toml
[dependencies]
gix = { version = "=0.91.0", default-features = false, features = ["sha1", "revision"] }

gix-diff = { version = "=0.71.0", default-features = false, features = ["blob", "sha1"] }
gix-filter = { version = "=0.37.0", default-features = false }
gix-worktree = { version = "=0.60.0", default-features = false, features = ["attributes"] }
```

Why each entry (verified by removing it):
- `gix` `revision`: removing it gives `no method named rev_parse_single` and `no method named merge_base` on `gix::Repository` (both are `#[cfg(feature = "revision")]`). `revision` also enables `index` (gix-index).
- `gix` `sha1`: see fact 10.
- `gix-diff` `blob`: required for `gix_diff::tree_with_rewrites`, `Rewrites`, `blob::Platform`, and the `gix-imara-diff` re-export (`gix::diff::blob::{Algorithm, Diff, InternedInput, Hunk}`; `gix::diff` is `pub use gix_diff::*`, so it appears once gix-diff has `blob`, with no separate imara-diff dependency).
- `gix-filter`, `gix-worktree` (+`attributes`): direct dependencies are needed only to construct `gix_diff::blob::Platform::new(.., gix_filter::Pipeline, .., gix_worktree::Stack)`; gix re-exports neither without its `attributes` feature. `gix_worktree::glob` (re-export of gix-glob) supplies `pattern::Case`.
- Alternative: gix feature `blob-diff` instead of the three direct entries gives `repo.diff_resource_cache`/`diff_tree_to_tree`, but those read the index and `.gitattributes` (fact 3). I checked its tree with `cargo tree`: 103 unique crates vs 101, adding gix-pathspec and gix-submodule. Not built.

Dependency tree (`cargo tree -e normal`; 389 lines, 101 unique crates including the spike itself; 421 lines with dev-deps). gix-* crates present:

```
gix gix-actor gix-attributes gix-bitmap gix-chunk gix-command gix-commitgraph gix-config gix-config-value gix-date
gix-diff gix-discover gix-encoding gix-error gix-filter gix-fs gix-glob gix-hash gix-hashtable gix-ignore
gix-imara-diff gix-index gix-lock gix-macros gix-object gix-odb gix-pack gix-packetline gix-parallel gix-path
gix-protocol gix-quote gix-ref gix-refspec gix-revision gix-revwalk gix-sec gix-shallow gix-tempfile gix-trace
gix-transport gix-traverse gix-url gix-utils gix-validate gix-worktree gix-zlib
```

Absent (0 matches in `cargo tree -e normal`): reqwest, curl, curl-sys, hyper, openssl, rustls, native-tls, tokio, ssh2, gix-credentials, gix-prompt, gix-negotiate, gix-merge, gix-fsmonitor, gix-pathspec, gix-submodule, gix-dir, gix-status, gix-blame.

Present, with why:
- gix-filter: only via gix-diff `blob` (`cargo tree -e normal -i gix-filter` shows gix-diff and my direct dependency). It can spawn clean/smudge/process drivers, but only when an attribute selects a driver. My `Platform` has an empty attribute stack, so none is ever selected.
- gix-command: via gix-diff, gix-filter, and gix-transport (via gix-protocol, unconditional for gix 0.91). Cannot be removed.
- gix-transport and gix-protocol: compiled, but gix-transport's features are only `default`. `client::blocking_io` (where `gix_command::prepare` is used for ssh and file transport, src/client/blocking_io/file.rs) is behind `blocking-client`, which is off. No network client code is compiled.
- gix-attributes, gix-ignore: via gix-worktree `attributes` (needed for the `Stack` type).

Where this gix build can spawn processes (from source grep, not exhaustive proof): gix-diff `blob/pipeline.rs:578` (textconv, needs a driver and a Mode that converts) and `blob/platform.rs:653` (external diff, only via `prepare_diff_command`, which I never call); gix-filter drivers; in gix itself `gix_command::prepare` appears only in `repository/config/mod.rs:153` (`editor_command`, feature `command`, off) and `commit/sign.rs:80` (gpg signing, I never call it).

### Execution-safety proof for the diff path
Fixture `trap`: `.gitattributes` = `* diff=evil filter=evil` committed in the base commit, and repo config with `filter.evil.{clean,smudge,process}`, `diff.evil.{textconv,command}`, `core.fsmonitor`, `core.hooksPath` all pointing at `evil.sh`, which does `touch MARKER_EXECUTED`. Control: `git diff --textconv -M base head` in that fixture DID create the marker (so the trap is armed). `file_changes_with` on the same repo, opened with only `Options::isolated()` (no filter, so gix config sees the drivers), found the rename and did NOT create the marker (test `nothing_is_executed_even_with_attributes_and_drivers_present`).

## 2. Hardened open

Types: `gix::open::Options::isolated() -> Options`; `.filter_config_section(self, fn(&gix::config::file::Metadata) -> bool) -> Self`; `.config_overrides(self, impl IntoIterator<Item = impl Into<BString>>) -> Self` (stored as `Source::Api`); `gix::open_opts(dir: impl Into<PathBuf>, Options) -> gix::Result<gix::Repository>` and `gix::ThreadSafeRepository::open_opts(..) -> gix::Result<ThreadSafeRepository>`. Errors are `gix::Error` (= `gix_error::Error`); there is no `gix::open::Error` in 0.91. `Metadata { path: Option<PathBuf>, source: gix::config::Source, level: u8, trust: gix::sec::Trust }`; `Source::kind() -> gix::config::source::Kind` (`GitInstallation, System, Global, Repository, Override`); `Kind::Repository` is exactly `Source::Local` and `Source::Worktree`. gix's default filter is `meta.trust == Full || meta.source.kind() != Kind::Repository`, so by default a repo owned by you has its local config honored.

`isolated()` sets `Permissions::isolated()`: config `{git_binary, system, git, user, env, includes: all false}`, attributes all false, every environment variable denied. So `[include] path` is NOT followed, and the user/global/system config is not read.

Source (`src/open.rs`):

```rust
use std::path::Path;

/// Reject every section that comes from a repository-local config file (`.git/config`,
/// `.git/config.worktree`). `Source::kind()` is `Kind::Repository` exactly for `Source::Local`
/// and `Source::Worktree`.
///
/// NOTE: must be a plain `fn` item (the option stores `fn(&gix::config::file::Metadata) -> bool`),
/// so it cannot capture anything.
pub fn reject_repo_local(meta: &gix::config::file::Metadata) -> bool {
    meta.source.kind() != gix::config::source::Kind::Repository
}

/// Hardened open. Returns a `gix::Repository` (not thread safe, `Send` only).
pub fn open_isolated(path: &Path) -> Result<gix::Repository, gix::Error> {
    let opts = gix::open::Options::isolated()
        .filter_config_section(reject_repo_local)
        .config_overrides(["core.useReplaceRefs=false"]);
    gix::open_opts(path, opts)
}

/// Same, but returns the `Sync` flavour.
pub fn open_isolated_threadsafe(path: &Path) -> Result<gix::ThreadSafeRepository, gix::Error> {
    let opts = gix::open::Options::isolated()
        .filter_config_section(reject_repo_local)
        .config_overrides(["core.useReplaceRefs=false"]);
    gix::ThreadSafeRepository::open_opts(path, opts)
}
```

Results (tests in `tests/open_config.rs`, fixture `hard` has `[core] fsmonitor/hooksPath/editor`, `[diff "x"] textconv`, `[filter "y"] smudge`, `[include] path`, `[user] name = RepoLocalName`):

| Lookup on hardened repo | Result |
|---|---|
| `snap.string("core.fsmonitor")`, `diff.x.textconv`, `filter.y.smudge`, `core.hooksPath`, `core.editor`, `user.name` | STILL VISIBLE (unfiltered accessor) |
| `snap.plumbing().string_filter(key, &mut reject_repo_local)` for the same keys | `None` for all |
| `snap.trusted_program("core.fsmonitor")`, `("core.editor")` | `Ok(None)` |
| `snap.string("inc.key")` (value only reachable through `[include]`) | `None` (isolated disables includes) |
| `snap.string("leak.marker")` where `GIT_CONFIG_GLOBAL` file defines it | `None` |
| `snap.boolean("core.useReplaceRefs")` | `Some(false)` |
| Same keys, `isolated()` only (no filter) | all visible; `trusted_program("core.editor")` is `Some` |
| Non-isolated `gix::open` | sees `leak.marker = from-global` and follows `[include]` (`inc.key = from-include`), so the leak test is meaningful |

"Real user config": the leak test uses a fake global file via `GIT_CONFIG_GLOBAL` set in `.cargo/config.toml`. I did not read the real `~/.gitconfig`.

## 3. Replace refs

`git replace <orig-blob> <other-blob>` writes `.git/refs/replace/<orig>`. `core.useReplaceRefs` is gix's `Core::USE_REPLACE_REFS` (env override `GIT_NO_REPLACE_OBJECTS`).
- Hardened open (`.config_overrides(["core.useReplaceRefs=false"])`): `find_object(orig)` returns `original bytes\n`; tree-entry lookup of `f.txt` returns the original bytes.
- `Options::isolated()` without the override: `find_object(orig)` returns `REPLACED bytes\n` and the tree-entry lookup returns the replacement as well. So replacement applies by default and the override works. Test: `tests/replace_refs.rs`. (Weak check: both blobs are 15 bytes, so a header-size comparison cannot tell them apart; I rely on the data compare.)

## 4. Tree-to-tree diff

Lowest-level path used: `gix_diff::tree_with_rewrites(lhs: TreeRefIter, rhs: TreeRefIter, resource_cache: &mut blob::Platform, tree_diff_state: &mut gix_diff::tree::State, objects: &impl gix_object::FindObjectOrHeader, for_each: impl FnMut(ChangeRef<'_>) -> gix::Result<Action>, options: tree_with_rewrites::Options) -> Result<Option<rewrites::Outcome>, gix_diff::tree::Error>`. `&repo.objects` satisfies `FindObjectOrHeader`. It touches no index and reads no attributes by itself; the only attribute access is through the `Platform` you hand it (mine is empty). `gix_diff::tree(lhs, rhs, state, objects, delegate)` is the no-rewrite variant and needs no `Platform` (and no `blob` feature), but cannot detect renames.

Rewrites: `gix_diff::Rewrites { copies: Option<rewrites::Copies>, percentage: Option<f32> /* default Some(0.5); None = exact only */, limit: usize /* default 1000; 0 = unlimited */, track_empty: bool }`; `Copies { source: rewrites::CopySource, percentage: Option<f32> }`; `CopySource::{FromSetOfModifiedFiles (default), FromSetOfModifiedFilesAndAllSources}`.
Limit exceeded: the return value `Option<rewrites::Outcome>` (Some when rewrites were enabled) has `num_similarity_checks_skipped_for_rename_tracking_due_to_limit` and `num_similarity_checks_skipped_for_copy_tracking_due_to_limit`; non-zero means the limit was hit. Verified: 6 deleted x 6 added fuzzy-rename candidates: `limit=1000` gives 36 checks and 6 renames; `limit=2` gives 0 checks, `skipped_for_rename = 36`, 0 renames; `limit=0` has nothing skipped; `percentage=None` gives 0 renames (fuzzy off). The doc comment says exact-match passes run before the limit applies; my limit fixture had only fuzzy renames, so I did not verify that part.
Copies: `git diff -C` semantics. With `copies` on and `FromSetOfModifiedFiles`, an unchanged `c.txt` copied to `c_copy.txt` is reported as Added; with `FromSetOfModifiedFilesAndAllSources` it is `Copied` from `c.txt` (verified).

Source (`src/treediff.rs`):

```rust
//! Tree-to-tree diff with rename detection and NO attribute lookup, NO index, NO config-driven drivers.
use gix::bstr::BString;
use gix_diff::{
    Rewrites,
    blob::{Platform, Pipeline, pipeline, platform},
    rewrites::Copies,
    tree_with_rewrites::{self, Change},
};
use gix_worktree::stack::{State, state::{Attributes, attributes}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    TypeChange,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub status: Status,
    pub old_path: Option<BString>,
    pub new_path: Option<BString>,
    pub old_mode: Option<u16>,
    pub new_mode: Option<u16>,
    pub old_oid: Option<gix::ObjectId>,
    pub new_oid: Option<gix::ObjectId>,
    /// Git score 0..=60000 for fuzzy renames/copies. `None` means an exact (100%) match (verified).
    pub similarity: Option<u16>,
}

#[derive(Debug, Clone, Copy)]
pub struct DiffOptions {
    /// 0.0..=1.0 ; `None` = only exact renames
    pub percentage: Option<f32>,
    /// max N such that N*N similarity checks are allowed; 0 = unlimited
    pub limit: usize,
    pub copies: bool,
    /// only with `copies`: also consider unmodified files as copy sources (`git diff -C -C`), expensive
    pub copy_all_sources: bool,
}
impl Default for DiffOptions {
    fn default() -> Self {
        Self { percentage: Some(0.5), limit: 1000, copies: false, copy_all_sources: false }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub similarity_checks: usize,
    pub skipped_rename_due_to_limit: usize,
    pub skipped_copy_due_to_limit: usize,
}
impl DiffStats {
    pub fn limit_exceeded(&self) -> bool {
        self.skipped_rename_due_to_limit > 0 || self.skipped_copy_due_to_limit > 0
    }
}

/// Resource cache that cannot see any attribute: empty globals, no `info/attributes`, and an
/// empty `id_mappings` list so no `.gitattributes` blob from any index/tree is ever read.
/// No drivers (`Vec::new()`) so textconv / external diff commands cannot be configured.
/// `Mode::ToGit` means blobs are used as stored (no worktree/smudge/textconv conversion).
pub fn attribute_free_platform(object_hash: gix::hash::Kind) -> Platform {
    let attrs = Attributes::new(
        Default::default(), // gix_attributes::Search (globals)
        None,               // info/attributes path
        attributes::Source::IdMapping,
        Default::default(), // MetadataCollection
    );
    let stack = gix_worktree::Stack::new(
        "", // virtual root: never touched, source is IdMapping and id_mappings is empty
        State::AttributesStack(attrs),
        gix_worktree::glob::pattern::Case::Sensitive,
        Vec::new(),
        Vec::new(), // id_mappings: nothing -> `.gitattributes` never looked up
    );
    Platform::new(
        platform::Options { algorithm: None, skip_internal_diff_if_external_is_configured: false },
        Pipeline::new(
            pipeline::WorktreeRoots::default(), // no worktree reads
            gix_filter::Pipeline::new(Default::default(), object_hash, Default::default()),
            Vec::new(), // no drivers
            pipeline::Options::default(),
        ),
        pipeline::Mode::ToGit,
        stack,
    )
}

fn mode(m: gix::objs::tree::EntryMode) -> u16 {
    m.value()
}

/// `base`/`head` may be commit (or tree) ids; they are peeled to trees with `Object::peel_to_tree()`.
pub fn file_changes_with(
    repo: &gix::Repository,
    base: gix::ObjectId,
    head: gix::ObjectId,
    opts: DiffOptions,
) -> gix::Result<(Vec<FileChange>, DiffStats)> {
    use gix::prelude::ObjectIdExt;
    let lhs = base.attach(repo).object()?.peel_to_tree()?;
    let rhs = head.attach(repo).object()?.peel_to_tree()?;

    let mut cache = attribute_free_platform(repo.object_hash());
    let mut out = Vec::new();
    let rewrites = Rewrites {
        copies: opts.copies.then(|| Copies {
            source: if opts.copy_all_sources {
                gix_diff::rewrites::CopySource::FromSetOfModifiedFilesAndAllSources
            } else {
                gix_diff::rewrites::CopySource::FromSetOfModifiedFiles
            },
            percentage: opts.percentage,
        }),
        percentage: opts.percentage,
        limit: opts.limit,
        track_empty: false,
    };
    let outcome = gix_diff::tree_with_rewrites(
        gix::objs::TreeRefIter::from_bytes(&lhs.data, lhs.id.kind()),
        gix::objs::TreeRefIter::from_bytes(&rhs.data, rhs.id.kind()),
        &mut cache,
        &mut Default::default(),
        &repo.objects,
        |change| -> gix::Result<_> {
            let c: Change = change.into_owned();
            // Directory entries: gix emits *inferred directory renames* as `Rewrite` with tree modes
            // (e.g. `movedme` -> `moved_dir`, mode 040000) in addition to the per-file renames.
            // They are redundant for a file-level review, so drop every change whose mode is a tree.
            let is_tree = match &c {
                Change::Addition { entry_mode, .. } | Change::Deletion { entry_mode, .. } => entry_mode.is_tree(),
                Change::Modification { entry_mode, previous_entry_mode, .. } => entry_mode.is_tree() || previous_entry_mode.is_tree(),
                Change::Rewrite { entry_mode, source_entry_mode, .. } => entry_mode.is_tree() || source_entry_mode.is_tree(),
            };
            if is_tree {
                return Ok(std::ops::ControlFlow::Continue(()));
            }
            out.push(match c {
                Change::Addition { location, entry_mode, id, .. } => FileChange {
                    status: Status::Added,
                    old_path: None,
                    new_path: Some(location),
                    old_mode: None,
                    new_mode: Some(mode(entry_mode)),
                    old_oid: None,
                    new_oid: Some(id),
                    similarity: None,
                },
                Change::Deletion { location, entry_mode, id, .. } => FileChange {
                    status: Status::Deleted,
                    old_path: Some(location),
                    new_path: None,
                    old_mode: Some(mode(entry_mode)),
                    new_mode: None,
                    old_oid: Some(id),
                    new_oid: None,
                    similarity: None,
                },
                Change::Modification { location, previous_entry_mode, previous_id, entry_mode, id } => {
                    // classes: regular file (644/755 are the same class), symlink, gitlink
                    let class = |m: gix::objs::tree::EntryMode| match m.kind() {
                        gix::objs::tree::EntryKind::Blob | gix::objs::tree::EntryKind::BlobExecutable => 0,
                        gix::objs::tree::EntryKind::Link => 1,
                        gix::objs::tree::EntryKind::Commit => 2,
                        gix::objs::tree::EntryKind::Tree => 3,
                    };
                    let type_changed = class(previous_entry_mode) != class(entry_mode);
                    FileChange {
                        status: if type_changed { Status::TypeChange } else { Status::Modified },
                        old_path: Some(location.clone()),
                        new_path: Some(location),
                        old_mode: Some(mode(previous_entry_mode)),
                        new_mode: Some(mode(entry_mode)),
                        old_oid: Some(previous_id),
                        new_oid: Some(id),
                        similarity: None,
                    }
                }
                Change::Rewrite { source_location, source_entry_mode, source_id, similarity, entry_mode, id, location, copy, .. } => {
                    FileChange {
                        status: if copy { Status::Copied } else { Status::Renamed },
                        old_path: Some(source_location),
                        new_path: Some(location),
                        old_mode: Some(mode(source_entry_mode)),
                        new_mode: Some(mode(entry_mode)),
                        old_oid: Some(source_id),
                        new_oid: Some(id),
                        similarity: similarity.map(|s| s.score()),
                    }
                }
            });
            Ok(std::ops::ControlFlow::Continue(()))
        },
        tree_with_rewrites::Options {
            location: Some(gix_diff::tree::recorder::Location::Path),
            rewrites: Some(rewrites),
        },
    )
    .map_err(gix::error::ErrorExt::raise)?; // gix_diff::tree::Error -> gix::Error
    let stats = outcome
        .map(|o| DiffStats {
            similarity_checks: o.num_similarity_checks,
            skipped_rename_due_to_limit: o.num_similarity_checks_skipped_for_rename_tracking_due_to_limit,
            skipped_copy_due_to_limit: o.num_similarity_checks_skipped_for_copy_tracking_due_to_limit,
        })
        .unwrap_or_default();
    Ok((out, stats))
}

pub fn file_changes(repo: &gix::Repository, base: gix::ObjectId, head: gix::ObjectId) -> Vec<FileChange> {
    file_changes_with(repo, base, head, DiffOptions::default()).expect("diff").0
}
```

How each fixture case appears (printed by `tests/tree_diff.rs::fixture_matrix`):

| Case | FileChange |
|---|---|
| pure rename `a.txt -> renamed_a.txt` | `Renamed`, similarity `None` (exact), same oid, modes equal |
| rename + 1 line edit `b.txt -> b2.txt` | `Renamed`, `Some(56972)`, old/new oids differ |
| mode-only `mode.sh` 100644 -> 100755 | `Modified`, same old/new oid, modes differ |
| mode + edit `modeedit.sh` | `Modified`, modes differ, oids differ |
| empty file added | `Added`, new oid `e69de29...`, mode 100644 |
| binary modified / added | `Modified` / `Added`; tree diff does not classify binary, you must do that on blob bytes |
| symlink added | `Added`, mode 120000 |
| file replaced by symlink | `TypeChange` (reported by gix as a `Modification` with differing mode class; my classifier maps it) |
| gitlink (`160000`) | `Added`, mode 160000, oid `1111...`, which does NOT exist in the odb: `find_object` and `find_header` on it return Err, so check the mode first |
| deleted file | `Deleted` |
| removed directory | one `Deleted` per file (no directory entry) |
| added nested directory | one `Added` for the file |
| `git mv dir moved_dir` | per-file `Renamed` plus a tree-mode `Rewrite` for the directory, which my code drops |

Mode helper: `gix::objs::tree::EntryMode::value() -> u16`; `.kind() -> EntryKind::{Tree, Blob, BlobExecutable, Link, Commit}`; `.is_tree()/.is_blob()/.is_link()/.is_commit()`.

## 5. Own blob diff, no attributes

`gix_diff::blob::Platform` CAN be built without attributes (see `attribute_free_platform` above: `Attributes::new(Default::default(), None, Source::IdMapping, Default::default())`, `Stack::new("", State::AttributesStack(attrs), Case::Sensitive, vec![], vec![])`, `Pipeline::new(WorktreeRoots::default(), gix_filter::Pipeline::new(Default::default(), hash, Default::default()), vec![], pipeline::Options::default())`). For line hunks it is not needed: use the imara-diff API directly, re-exported at `gix::diff::blob` (no extra dependency).

API: `InternedInput::new(old: &[u8], new: &[u8])` (`impl TokenSource for &[u8]`: lines split at `\n`, terminator kept, so `a\r\n` != `a\n` and `a` != `a\n`); `Diff::compute(Algorithm::Histogram, &input) -> Diff`; optional `diff.postprocess_lines(&input)` (git-like slider heuristics) or `postprocess_no_heuristic`; `diff.hunks() -> HunkIter` yielding `imara_diff::Hunk { before: Range<u32>, after: Range<u32> }`. Also `gix::diff::blob::diff_with_slider_heuristics(Algorithm, &InternedInput<T>) -> Diff`. `Algorithm::{Histogram, Myers, MyersMinimal}`. Note the `sources::lines(&str)` source drops terminators; the byte version keeps them.

Source (`src/blobdiff.rs`):

```rust
//! Attribute-free line diff over raw bytes using gix's re-export of gix-imara-diff.
//! `gix::diff::blob::{Algorithm, Diff, InternedInput, Hunk}` are all reachable through `gix` because
//! `gix::diff` is `pub use gix_diff::*` and gix-diff's `blob` feature is on.
use gix::diff::blob::{Algorithm, Diff, InternedInput};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
}

/// Zero-context hunks, histogram, 0-based line indexes. Lines are split on `\n` and KEEP their
/// terminator (that is how `impl TokenSource for &[u8]` tokenizes), so `a\r\n` != `a\n` and `a` != `a\n`.
/// `slider_heuristics = true` applies git-like post-processing (`Diff::postprocess_lines`).
pub fn diff_lines_with(old: &[u8], new: &[u8], slider_heuristics: bool) -> Vec<Hunk> {
    let input = InternedInput::new(old, new); // &[u8]: TokenSource, Token = &[u8]
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    if slider_heuristics {
        diff.postprocess_lines(&input);
    }
    diff.hunks()
        .map(|h| Hunk {
            old_start: h.before.start as usize,
            old_len: (h.before.end - h.before.start) as usize,
            new_start: h.after.start as usize,
            new_len: (h.after.end - h.after.start) as usize,
        })
        .collect()
}

pub fn diff_lines(old: &[u8], new: &[u8]) -> Vec<Hunk> {
    diff_lines_with(old, new, true)
}

/// Lines with terminators, same tokenization as the diff.
pub fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let n = rest.iter().position(|&b| b == b'\n').map_or(rest.len(), |p| p + 1);
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    out
}

/// Apply zero-context hunks to `old`, taking replacement lines from `new`.
pub fn apply(old: &[u8], new: &[u8], hunks: &[Hunk]) -> Vec<u8> {
    let (o, n) = (split_lines(old), split_lines(new));
    let mut out = Vec::new();
    let mut cur = 0usize;
    for h in hunks {
        assert!(h.old_start >= cur, "hunks must be sorted and non-overlapping");
        for l in &o[cur..h.old_start] {
            out.extend_from_slice(l);
        }
        for l in &n[h.new_start..h.new_start + h.new_len] {
            out.extend_from_slice(l);
        }
        cur = h.old_start + h.old_len;
    }
    for l in &o[cur..] {
        out.extend_from_slice(l);
    }
    out
}
```

Tests (`tests/blob_diff.rs`, 10 pass): simple edit, CRLF->LF (hunk 0..2 vs 0..2), missing final newline added and removed, empty->content, content->empty, identical (no hunks), non-UTF-8 bytes (`\xff\xfe\x00`), 10,000 lines with an edit every 997th line (11 hunks), proptest `reconstruction` (2000 cases, random line-based byte vectors over alphabet `a b x 0xff \r \0`, optional terminator, asserts byte-exact rebuild, sorted non-overlapping in-range hunks, with and without sliders) and `identical_is_empty`. Every reconstruction check runs with sliders on and off.

`similar` 3.3 (dev-dependency only): it works and has `Algorithm::Histogram` (also Myers, RawMyers, Patience, Lcs, Hunt). It is not simpler for this job: you tokenize lines yourself and map `DiffOp::{Equal, Delete, Insert, Replace}` to hunks. Verified snippet:

```rust
let (o, n) = (split_lines(old), split_lines(new));
let hunks: Vec<Hunk> = similar::capture_diff_slices(similar::Algorithm::Histogram, &o, &n)
    .into_iter()
    .filter_map(|op| match op {
        DiffOp::Equal { .. } => None,
        DiffOp::Delete { old_index, old_len, new_index } => Some(Hunk { old_start: old_index, old_len, new_start: new_index, new_len: 0 }),
        DiffOp::Insert { old_index, new_index, new_len } => Some(Hunk { old_start: old_index, old_len: 0, new_start: new_index, new_len }),
        DiffOp::Replace { old_index, old_len, new_index, new_len } => Some(Hunk { old_start: old_index, old_len, new_start: new_index, new_len }),
    }).collect();
```

## 6. Object access

All in `tests/objects.rs` (6 tests pass).
- `Repository::find_header(&self, id: impl Into<ObjectId>) -> gix::Result<gix_odb::find::Header>`; `Header::{Loose{kind,size}, Packed(..)}` with `.kind() -> gix::objs::Kind` and `.size() -> u64`. A 51,893-byte blob reported `Loose { kind: Blob, size: 51893 }` and matched `find_object(id).data.len()`. Doc: cheaper than `find_object` but still walks delta chains for packed objects; empty tree and empty blob are always reported as existing. A missing id is `Err`, not a panic. `repo.has_object(id) -> bool`. I did not measure that no blob bytes are inflated, and my fixtures have only loose objects.
- `Repository::find_object(id) -> gix::Result<Object<'_>>`; `Object { id, kind, data: Vec<u8>, .. }`; `.into_blob()`, `.peel_to_commit()`, `repo.find_commit(id)`; `commit.tree()?`.
- `Repository::rev_parse_single<'repo,'a>(&'repo self, spec: impl Into<&'a BStr>) -> gix::Result<Id<'repo>>`; needs feature `revision`. Resolved: `HEAD`, `main`, `feature`, `refs/heads/feature`, `feature~1`, `@`, `@{-1}` (reads the HEAD reflog), `HEAD:base.txt`, `v1`, `v1^{commit}`, `v1^{}`. Errors (no panic): `""`, `" "`, `"\0"`, `-h`, `--upload-pack=x`, `HEAD@{upstream}` (no upstream), `:/base` and `:/` (text search needs `revparse-regex`, off), `HEAD..feature` and `HEAD...feature` (not single). Nothing executes: the revision parser has no process spawning; gix_command is not referenced outside the two sites listed in section 1. `Id::detach() -> ObjectId`.
- `Repository::merge_base(&self, one: impl Into<ObjectId>, two: impl Into<ObjectId>) -> gix::Result<Option<Id<'_>>>`; needs `revision`. `merge_base(main, feature)` returned the root commit. Also `merge_base_with_graph(one, two, &mut Graph)` for repeated calls.
- File by path: `Tree::lookup_entry_by_path(&self, impl AsRef<Path>) -> gix::Result<Option<Entry<'repo>>>`; `Entry::mode()`, `.object_id()`, `.object()`, `.filename()`. `.review-tool/config.toml` on `feature` returned `[tiers]\nx = 1\n`; on `main` it is `Ok(None)`. Byte-exact variant: `Tree::lookup_entry(impl IntoIterator<Item = impl PartialEq<BStr>>)`. Check `entry.mode()` (blob, link, commit) before `.object()`: for a gitlink, `.object()` fails with "An object with id 1111... could not be found".
- Alternates: detect with `repo_path/.git/objects/info/alternates` (a file; I did not test the bare-repo layout `objects/info/alternates` at the repo root). gix FOLLOWS it silently, even under `isolated()` plus the filter: a repo with an empty odb whose alternates file points at another repo's `objects` dir answered `has_object(feature) == true` and `find_header` worked. Refs are not shared (`rev_parse_single("feature")` is Err). Recommendation: if the file exists, read it and refuse or allow-list the paths; gix will otherwise read objects from any path in it. I did not test relative paths or chained alternates.

## 7. Timing and size
- Cold `cargo build` (dev, after `cargo clean`, crates already downloaded): 8.3 s wall (35.7 s user). Release: 12.5 s wall (87.6 s user). `cargo test --no-run` cold: 9.4 s wall. Debug target dir after tests: about 940 MB.
- `cargo tree | wc -l` = 421 (all edges incl. dev-deps); `cargo tree -e normal | wc -l` = 389; 101 unique crates in the normal tree.

## Could NOT verify
- Linux and Windows behavior (macOS arm64 only).
- Reduced-trust repositories (directory owned by another user); `repo.git_dir_trust()` was `Full` for every fixture.
- Bare repos, linked worktrees, `.git` file pointers, submodule repos, shallow/grafted repos, partial clones, sha256 repos, commit-graph files, packed objects with deltas (all fixtures are loose-object repos), `info/attributes`.
- That `find_header` avoids inflating blob data in packs (docs only).
- Real `~/.gitconfig` non-leakage (a fake `GIT_CONFIG_GLOBAL` file was used).
- That no other gix code path executes repo-controlled code: I audited `gix_command::prepare` call sites in gix 0.91.0, gix-diff and gix-transport by grep, and ran the trap fixture through the diff path. I did not audit gix-filter/gix-index/gix-odb internals.
- Override precedence of `core.useReplaceRefs=false` against a repo-local `useReplaceRefs = true` (the filter hides local sections anyway).
- Exact-rename pass running before an exceeded limit (doc claim only), the copy-limit counter, `track_empty`, and `large_file_threshold_bytes`.
- Binary-file detection (not done by tree diff; the spike has no NUL-scan helper).
- Behavior of `repo.diff_resource_cache`/`diff_tree_to_tree` at runtime: they are not compiled into this build; facts about them come from reading the source.
- Windows-style paths in `lookup_entry_by_path` (`Path::components` semantics).
