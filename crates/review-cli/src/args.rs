//! The command line, as clap sees it.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::exit::EXIT_CODES_HELP;

/// A revision is passed to the repository only if it cannot be read as an
/// option: a value that starts with `-` is refused here, before core sees it
/// (argument injection hygiene). Core refuses it as well.
fn revision(value: &str) -> Result<String, String> {
    if value.is_empty() {
        Err("a revision cannot be empty".into())
    } else if value.starts_with('-') {
        Err("a revision cannot start with '-'".into())
    } else {
        Ok(value.to_owned())
    }
}

/// The repository and the two revisions that every command takes.
#[derive(Args, Debug)]
pub struct Revs {
    /// The repository: a work tree or a git directory
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub repo: PathBuf,
    /// The diff base: the diff is merge-base(BASE, HEAD)..HEAD
    #[arg(long, value_name = "REV", value_parser = revision)]
    pub base: String,
    /// The head of the change
    #[arg(long, value_name = "REV", value_parser = revision)]
    pub head: String,
}

/// Where the rules are read from (ADR 0010).
#[derive(Args, Debug)]
pub struct Rules {
    /// Where the rules are read from. Default: BASE (printed as "from --base").
    /// For a stack, name the trunk, because the base is under review
    #[arg(long, value_name = "REV", value_parser = revision)]
    pub rules: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Print the review model as JSON
    #[command(after_help = after_help())]
    Model {
        #[command(flatten)]
        revs: Revs,
        #[command(flatten)]
        rules: Rules,
    },
    /// Print the raw diff, with control characters escaped
    #[command(after_help = after_help())]
    Raw {
        #[command(flatten)]
        revs: Revs,
    },
    /// Build the model and verify that it accounts for the whole diff
    #[command(after_help = after_help())]
    Check {
        #[command(flatten)]
        revs: Revs,
        #[command(flatten)]
        rules: Rules,
    },
    /// Print the JSON Schema of the model JSON
    #[command(after_help = schema_help())]
    Schema,
}

#[derive(Parser, Debug)]
#[command(
    name = "review-tool",
    version,
    about = "Review a change as a conserved model of its diff",
    after_help = after_help()
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

/// The notes under `schema --help`: the exit codes it can give, and what the
/// schema is. It reads no repository, resolves no revision and checks nothing,
/// so it has no exit 1 and none of the notes of the other subcommands.
fn schema_help() -> String {
    "\
Exit codes:
  0  success
  2  usage or environment error: bad arguments, or the output could not be
     written (a closed pipe is quiet)

Prints the JSON Schema (draft 2020-12) of the model JSON that `model` prints,\n\
as JSON, and nothing else. It reads no repository and no input. The schema\n\
says the shape of a model: the keys, their types and the values a key may\n\
have. It does not say that a model is correct: `check` does that.\n\
`schema_version` is a constant in the schema. From version 1 the model only\n\
grows by adding fields, so the schema is open: an object may hold a key that\n\
it does not list (ADR 0012, ADR 0028)."
        .to_owned()
}

/// The notes under the options of `--help` and `-h`.
fn after_help() -> String {
    format!(
        "{EXIT_CODES_HELP}\n\n\
Each revision is resolved once, to a full object id. The ids, not the names\n\
you typed, are recorded in the model and printed on stderr as\n\
\"base=<oid> head=<oid> merge_base=<oid> rules=<oids> (explicit|from --base)\".\n\
A rules config that exists but is not applied adds \"config: <code> (built-in\n\
rules apply)\" (<code> is the config error, or too_large for a config over the\n\
size cap). A spent glob work budget adds \"config: glob_work_exceeded (later\n\
files are t0)\".\n\
stdout holds only data (the model, the raw diff, the check line, the\n\
schema), and nothing\n\
is printed there until the model is complete. `raw` shows a symlink, an LFS\n\
pointer or a file past a cap as a plain diff marked \"# not analyzed\". Text\n\
from the repository is escaped on both streams. The tool never runs git or any program."
    )
}
