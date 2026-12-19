//! Hashes every file under `src/` and hands the result to the crate as the
//! compile-time environment value `REVIEW_CORE_SRC_HASH`. The analyzer version
//! (ADR 0012) includes it, so an edit to the engine changes the version even
//! when no dependency moved.
//!
//! This script runs at build time. It reads only this crate's own `src/`
//! directory, writes nothing, spawns nothing and uses no network.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Every file below `dir`, as paths relative to `root`, with `/` between parts.
fn collect(root: &Path, dir: &Path, out: &mut Vec<(Vec<u8>, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, out)?;
        } else {
            let relative = path.strip_prefix(root).expect("a path below the root");
            let mut name = Vec::new();
            for part in relative.components() {
                if !name.is_empty() {
                    name.push(b'/');
                }
                name.extend_from_slice(part.as_os_str().as_encoded_bytes());
            }
            out.push((name, path));
        }
    }
    Ok(())
}

/// A length (8 bytes, little endian) and then the bytes, so that no two
/// different lists of files hash to the same input.
fn put(sha: &mut Sha256, bytes: &[u8]) {
    sha.update((bytes.len() as u64).to_le_bytes());
    sha.update(bytes);
}

fn main() -> io::Result<()> {
    let root = PathBuf::from("src");
    let mut files = Vec::new();
    collect(&root, &root, &mut files)?;
    files.sort();

    let mut sha = Sha256::new();
    for (name, path) in &files {
        put(&mut sha, name);
        put(&mut sha, &fs::read(path)?);
    }
    let hex: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=REVIEW_CORE_SRC_HASH={hex}");
    println!("cargo:rerun-if-changed=src");
    Ok(())
}
