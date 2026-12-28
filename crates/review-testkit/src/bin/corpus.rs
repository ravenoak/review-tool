//! `corpus`: checks the owner's real changes, on the owner's machine (ADR 0029).
//!
//! `corpus [MANIFEST]` reads `MANIFEST`, or `$HOME/.config/review-tool/corpus.toml`,
//! and prints one line for each change and a last line. Exit 0 when every change
//! passed, 1 when one failed, 2 for a manifest error. It prints no path, no
//! revision and no error text, and writes no file. The logic is in
//! `review_testkit::corpus`.

use std::ffi::OsString;
use std::process::ExitCode;

use review_testkit::corpus::{check_change, main_with};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let home = std::env::var_os("HOME");
    ExitCode::from(main_with(
        &args,
        home,
        &check_change,
        &mut std::io::stdout().lock(),
    ))
}
