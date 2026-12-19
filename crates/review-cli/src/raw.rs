//! The `raw` view: a unified diff of the model, with every byte from the
//! repository escaped (I3).
//!
//! Where it comes from: the hunks are the ones `build_model` produced (engine
//! output) and nothing else. This module does not diff anything itself. It
//! reads the two blobs of each file that has line hunks, by the ids in the
//! model, and prints the lines the hunks name. It does not run the
//! conservation check (that is `check`).
//!
//! Format, per file in the model's order:
//!
//! ```text
//! --- a/<old path>          or  --- /dev/null
//! +++ b/<new path>          or  +++ /dev/null
//! # renamed (similarity 87%)        notes, each a line that starts with "# "
//! # mode 100644 -> 100755
//! Binary files differ               or  # not analyzed: <reason>
//! @@ -3,1 +3,1 @@                  1-based, the count always printed
//! -removed line
//! +added line
//! \ No newline at end of file       after a last line without a line feed
//! ```
//!
//! A range with no lines is written like git does: the start is the line
//! before it (0 at the top of the file). A file with no line changes gets a
//! note and no `@@` line.

use std::path::Path;

use review_core::model::{Model, ModelFile, ModelHunk, NotAnalyzed, Reason};
use review_core::{Error, Options, Repo, split_lines};

use crate::Stop;
use crate::show::show;

/// The name of a reason, as the model JSON writes it. No catch-all arm: a new
/// reason breaks the build until it is described here.
fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Binary => "binary",
        Reason::Submodule => "submodule",
        Reason::Symlink => "symlink",
        Reason::TooLarge => "too_large",
        Reason::LfsPointer => "lfs_pointer",
        Reason::NonUtf8 => "non_utf8",
        Reason::RenameLimitExceeded => "rename_limit_exceeded",
        Reason::HunkCapExceeded => "hunk_cap_exceeded",
        Reason::DiffBudgetExceeded => "diff_budget_exceeded",
    }
}

/// Lowercase hex to bytes. The model writes its raw paths this way.
fn unhex(hex: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes()
        .chunks(2)
        .map(|pair| Some(digit(pair[0])? * 16 + digit(pair[1])?))
        .collect()
}

fn model_error(what: &str) -> Error {
    Error::Conservation(format!("raw: {what}"))
}

/// The escaped path of one side of a file, from the exact bytes in the model.
fn path_text(hex: Option<&str>) -> Result<Option<String>, Error> {
    hex.map(|h| {
        unhex(h)
            .map(|bytes| show(&bytes))
            .ok_or_else(|| model_error("a path is not hex"))
    })
    .transpose()
}

fn is_zero(h: &ModelHunk) -> bool {
    (h.old_start, h.old_len, h.new_start, h.new_len) == (0, 0, 0, 0)
}

/// `start,len` of a range for a hunk header. `start` is 0-based in the model.
fn range(start: usize, len: usize) -> String {
    let first = if len == 0 { start } else { start + 1 };
    format!("{first},{len}")
}

fn push(buf: &mut String, line: &str) {
    buf.push_str(line);
    buf.push('\n');
}

/// Each line behind `prefix`. The terminator is not part of the text shown.
fn push_lines(buf: &mut String, prefix: char, lines: &[&[u8]]) {
    for line in lines {
        let (body, ended) = match line.strip_suffix(b"\n") {
            Some(body) => (body, true),
            None => (*line, false),
        };
        buf.push(prefix);
        buf.push_str(&show(body));
        buf.push('\n');
        if !ended {
            push(buf, "\\ No newline at end of file");
        }
    }
}

/// Notes about the file as a whole: a rename or copy, a type change, a mode.
fn file_notes(file: &ModelFile) -> Vec<String> {
    let mut notes = Vec::new();
    let percent = file.similarity_percent.unwrap_or(100);
    match file.status.as_str() {
        status @ ("renamed" | "copied") => {
            notes.push(format!("# {status} (similarity {percent}%)"));
        }
        "type_change" => notes.push("# type change".to_owned()),
        _ => {}
    }
    match (file.old_mode.as_deref(), file.new_mode.as_deref()) {
        (Some(old), Some(new)) if old != new => {
            notes.push(format!(
                "# mode {} -> {}",
                show(old.as_bytes()),
                show(new.as_bytes())
            ));
        }
        (None, Some(new)) => notes.push(format!("# new file mode {}", show(new.as_bytes()))),
        (Some(old), None) => notes.push(format!("# deleted file mode {}", show(old.as_bytes()))),
        _ => {}
    }
    notes
}

/// What the model says about a file that is not fully analyzed.
fn reason_lines(reasons: &[Reason]) -> Vec<String> {
    reasons
        .iter()
        .map(|reason| match reason {
            Reason::Binary => "Binary files differ".to_owned(),
            // These two keep their line hunks, so they are notes.
            Reason::NonUtf8 | Reason::RenameLimitExceeded => {
                format!("# note: {}", reason_name(*reason))
            }
            other => format!("# not analyzed: {}", reason_name(*other)),
        })
        .collect()
}

/// The lines `start..start+len` of `lines`, or an error if the hunk does not
/// fit the blob (the engine never makes such a hunk).
fn slice<'a, 'b>(lines: &'b [&'a [u8]], start: usize, len: usize) -> Result<&'b [&'a [u8]], Error> {
    start
        .checked_add(len)
        .and_then(|end| lines.get(start..end))
        .ok_or_else(|| model_error("a hunk lies outside its blob"))
}

/// The raw diff of `model`, read from the repository at `repo_path`. Nothing
/// is returned unless the whole diff could be built, so a failure leaves
/// stdout empty.
pub fn render(
    repo_path: &Path,
    model: &Model,
    opts: &Options,
    out: &mut dyn std::io::Write,
) -> Result<(), Stop> {
    let text = build(repo_path, model, opts)?;
    out.write_all(text.as_bytes()).map_err(Stop::write)
}

/// The whole diff as one string.
fn build(repo_path: &Path, model: &Model, opts: &Options) -> Result<String, Error> {
    let repo = Repo::open(repo_path)?;
    let mut by_file: Vec<Vec<&ModelHunk>> = vec![Vec::new(); model.files.len()];
    for hunk in &model.hunks {
        by_file
            .get_mut(hunk.file)
            .ok_or_else(|| model_error("a hunk names a file that is not there"))?
            .push(hunk);
    }
    let read = |hex: Option<&str>| -> Result<Vec<u8>, Error> {
        match hex {
            Some(hex) => repo.read_blob_capped(hex, opts.max_blob_bytes),
            None => Ok(Vec::new()),
        }
    };

    let mut buf = String::new();
    for (file, hunks) in model.files.iter().zip(&by_file) {
        let old = path_text(file.old_path_bytes_hex.as_deref())?;
        let new = path_text(file.new_path_bytes_hex.as_deref())?;
        let side = |prefix: &str, path: &Option<String>| match path {
            Some(path) => format!(
                "{prefix} {}/{path}",
                if prefix == "---" { 'a' } else { 'b' }
            ),
            None => format!("{prefix} /dev/null"),
        };
        push(&mut buf, &side("---", &old));
        push(&mut buf, &side("+++", &new));
        for note in file_notes(file) {
            push(&mut buf, &note);
        }
        // `not_analyzed` names a file by the same escaped text as the model.
        let display = file.new_path.as_ref().or(file.old_path.as_ref());
        let reasons: Vec<Reason> = model
            .not_analyzed
            .iter()
            .filter(|n: &&NotAnalyzed| Some(&n.path) == display)
            .map(|n| n.reason)
            .collect();
        for line in reason_lines(&reasons) {
            push(&mut buf, &line);
        }

        if hunks.iter().all(|h| is_zero(h)) {
            if reasons.is_empty() {
                let empty = matches!(file.status.as_str(), "added" | "deleted");
                push(
                    &mut buf,
                    if empty {
                        "# empty file"
                    } else {
                        "# no line changes"
                    },
                );
            }
            continue;
        }
        let old_bytes = read(file.old_oid.as_deref())?;
        let new_bytes = read(file.new_oid.as_deref())?;
        let (old_lines, new_lines) = (split_lines(&old_bytes), split_lines(&new_bytes));
        for h in hunks {
            push(
                &mut buf,
                &format!(
                    "@@ -{} +{} @@",
                    range(h.old_start, h.old_len),
                    range(h.new_start, h.new_len)
                ),
            );
            push_lines(&mut buf, '-', slice(&old_lines, h.old_start, h.old_len)?);
            push_lines(&mut buf, '+', slice(&new_lines, h.new_start, h.new_len)?);
        }
    }
    Ok(buf)
}
