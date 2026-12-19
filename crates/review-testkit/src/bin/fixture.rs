//! Builds a named fixture in a directory and prints `<base> <head>`.
//!
//! `fixture poisoned DIR` builds the never-execute fixture in DIR (created if
//! missing, empty if present) and prints the two commit ids, hex, on one line.
//! The `exec-check` task uses it to run the tool under `strace`. Test-support
//! code: it never runs anything from the fixture.

use std::ffi::OsString;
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
    let scenario = poisoned_in(Path::new(dir))?;
    Ok(format!("{} {}", scenario.base, scenario.head))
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
