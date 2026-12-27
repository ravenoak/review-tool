//! Scenario for `uses` edges from unchanged files (M1.5b, R79). Builders only:
//! the tests that use it live in `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// A Python package whose file `pantry/rates.py` changes: `convert` has a new
/// body. The other entries of `pantry/` are the same in both commits:
/// * `report.py` calls `convert` and has no change of its own: an unchanged
///   caller in the same directory.
/// * `legacy.py` defines a second `convert`, so the use in `report.py` cannot
///   be tied to one definition and is inferred.
/// * `linked.py` is a symlink named like a source file. It is never read.
/// * `broken.py` mentions `convert` and does not parse, so it is counted as
///   unparsed and the scan goes on.
pub fn uses() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("pantry/__init__.py", b"\"\"\"Pantry helpers.\"\"\"\n");
    repo.write(
        "pantry/rates.py",
        b"def convert(value):\n    return value * 2\n\n\ndef label(value):\n    return str(value)\n",
    );
    repo.write(
        "pantry/report.py",
        b"from .rates import convert\n\n\ndef summary(values):\n    return [convert(v) for v in values]\n",
    );
    repo.write(
        "pantry/legacy.py",
        b"def convert(value):\n    return value\n",
    );
    repo.symlink("pantry/linked.py", "rates.py");
    repo.write("pantry/broken.py", b"def broken(:\n    convert(1\n");
    let base = repo.commit("base");
    repo.write(
        "pantry/rates.py",
        b"def convert(value):\n    return value * 3\n\n\ndef label(value):\n    return str(value)\n",
    );
    let head = repo.commit("head");
    Scenario { repo, base, head }
}
