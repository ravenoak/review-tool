//! Builds a named fixture in a directory and prints `<base> <head>`.
//!
//! `fixture poisoned DIR` builds the never-execute fixture in DIR (created if
//! missing, empty if present) and prints the two commit ids, hex, on one line.
//! The `exec-check` task uses it to run the tool under `strace`. Test-support
//! code: it never runs anything from the fixture.
//!
//! Exit 0 on success and 2 on any failure, including a build step that
//! panics (the builder panics when git is missing or a directory cannot be
//! made). A failed build removes what it made: the directory itself if it did
//! not exist, its contents if it was empty. A directory that held files is
//! refused before anything is built and is left alone.

use std::any::Any;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use review_testkit::poisoned_in;

const USAGE: &str = "usage: fixture poisoned DIR";

fn run(args: &[OsString]) -> Result<String, String> {
    let [name, dir] = args else {
        return Err(USAGE.to_owned());
    };
    if name != "poisoned" {
        return Err(format!("unknown fixture {name:?}. {USAGE}"));
    }
    // A name that looks like an option is a mistake, never a directory.
    if dir.as_encoded_bytes().first() == Some(&b'-') {
        return Err(format!("{dir:?} looks like an option. {USAGE}"));
    }
    let dir = Path::new(dir);
    // `symlink_metadata`, so a dangling link counts as something that exists.
    let existed = fs::symlink_metadata(dir).is_ok();
    let ours = is_missing_or_empty(dir);
    // The builder panics on a missing git or a failed mkdir: a fixture that
    // cannot be built is a test bug there, and a plain error here.
    std::panic::set_hook(Box::new(|_| {}));
    let built =
        std::panic::catch_unwind(|| poisoned_in(dir)).unwrap_or_else(|p| Err(panic_text(&*p)));
    match built {
        Ok(scenario) => Ok(format!("{} {}", scenario.base, scenario.head)),
        Err(message) => {
            if ours {
                clean_up(dir, existed);
            }
            Err(message)
        }
    }
}

/// Whether `dir` is absent or holds nothing, so that whatever is in it after a
/// failed build is ours to remove.
fn is_missing_or_empty(dir: &Path) -> bool {
    match fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_none(),
        // A dangling symlink also reads as NotFound. It is not ours.
        Err(e) => e.kind() == std::io::ErrorKind::NotFound && fs::symlink_metadata(dir).is_err(),
    }
}

/// Removes what a failed build made in `dir`: the directory if it did not
/// exist before, else only its contents. Best effort: the build error is what
/// the caller needs to see.
fn clean_up(dir: &Path, existed: bool) {
    if !existed {
        let _ = fs::remove_dir_all(dir);
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
        }
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> String {
    let text = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic");
    format!("the build failed: {text}")
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&args) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("fixture: {message}");
            ExitCode::from(2)
        }
    }
}
