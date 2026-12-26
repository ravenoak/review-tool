//! Scenarios for the parse verdicts (ADR 0022, R54 to R60). Builders only: the
//! tests that use them live in `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// One file for each parse outcome, all changed from base to head.
///
/// * `src/ok.py` and `src/ok.rs`: valid before and after. No parse reason.
/// * `src/bad.py`: head breaks a def (`def b(:`). `parse_error`.
/// * `src/bad.rs`: head breaks a function (`fn a( {`). `parse_error`.
/// * `src/hostile.py`: head is 64 KiB of `~in `, the shape that made error
///   recovery quadratic. `parse_error`, stopped by the recovery rule.
/// * `tools/extra.go` and `Makefile`: code with no grammar. `unsupported_language`.
/// * `docs/notes.md` and `data/rows.json`: prose and config, never listed for a
///   language.
///
/// Every file keeps its line hunks (R59).
pub fn parse_reasons() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/ok.py", b"def a():\n    return 1\n");
    repo.write("src/ok.rs", b"fn a() -> u32 {\n    1\n}\n");
    repo.write("src/bad.py", b"def b():\n    pass\n");
    repo.write("src/bad.rs", b"fn a() {}\n");
    repo.write("src/hostile.py", b"x = 1\n");
    repo.write("tools/extra.go", b"package extra\n");
    repo.write("Makefile", b"all:\n\ttrue\n");
    repo.write("docs/notes.md", b"intro\n");
    repo.write("data/rows.json", b"{}\n");
    let base = repo.commit("base");
    repo.write("src/ok.py", b"def a():\n    return 2\n");
    repo.write("src/ok.rs", b"fn a() -> u32 {\n    2\n}\n");
    repo.write("src/bad.py", b"def b(:\n    pass\n");
    repo.write("src/bad.rs", b"fn a( {\nfn c() {}\n");
    repo.write("src/hostile.py", "~in ".repeat(16 * 1024).as_bytes());
    repo.write("tools/extra.go", b"package extra\n\nvar X = 1\n");
    repo.write("Makefile", b"all:\n\ttrue\n\ttrue\n");
    repo.write("docs/notes.md", b"intro\nmore\n");
    repo.write("data/rows.json", b"{\"a\": 1}\n");
    let head = repo.commit("change every kind of file");
    Scenario { repo, base, head }
}
