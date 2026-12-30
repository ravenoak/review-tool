//! The `raw` view: a unified diff of the model, with every byte from the
//! repository escaped (I3).
//!
//! Where it comes from: for a file with line hunks, the hunks are the ones
//! `build_model` produced (engine output). This module reads the two blobs by
//! the ids in the model and prints the lines the hunks name. It does not run
//! the conservation check (that is `check`). The validation pass reads the
//! blobs of a file with hunks and keeps them for the stream pass, up to
//! `Options::max_total_diff_bytes`, so raw reads each once (R37).
//!
//! The one place it diffs is the fallback for a file the model did not
//! line-diff (a symlink, an LFS pointer, a file past the hunk cap or the diff
//! budget): it runs the same line diff on the two blobs and prints it under
//! `# not analyzed: <reason>, plain diff` (I6, R28). Those plain diffs have
//! their own byte budget (R32) and
//! their own line bound (R36), and a file left out is marked and makes the
//! run exit 2.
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

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use review_core::model::{Model, ModelFile, ModelHunk, Reason};
use review_core::{
    Error, LineHunk, Options, Repo, diff_lines, line_count, split_lines, validate_hunks,
};

use crate::Stop;
use crate::show::{core_text, show};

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
        Reason::BadObject => "bad_object",
        Reason::DiffWorkExceeded => "diff_work_exceeded",
        Reason::UnsupportedLanguage => "unsupported_language",
        Reason::ParseError => "parse_error",
        Reason::ParseBudgetExceeded => "parse_budget_exceeded",
        Reason::ClauseBudgetExceeded => "clause_budget_exceeded",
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

/// A reason that is a note: the file keeps its line hunks and the reason
/// degrades nothing (R27, R59).
fn is_note(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::NonUtf8
            | Reason::RenameLimitExceeded
            | Reason::UnsupportedLanguage
            | Reason::ParseError
            | Reason::ParseBudgetExceeded
            | Reason::ClauseBudgetExceeded
    )
}

/// The reason that made a file one zero-line unit, if any. The notes are not
/// one: those files keep their line hunks.
fn degraded(reasons: &[Reason]) -> Option<Reason> {
    reasons.iter().copied().find(|r| !is_note(*r))
}

/// The lines `start..start+len` of `lines`, or an error if the hunk does not
/// fit the blob (the engine never makes such a hunk).
fn slice<'a, 'b>(lines: &'b [&'a [u8]], start: usize, len: usize) -> Result<&'b [&'a [u8]], Error> {
    start
        .checked_add(len)
        .and_then(|end| lines.get(start..end))
        .ok_or_else(|| model_error("a hunk lies outside its blob"))
}

/// One `@@` block of a range pair, then its removed and added lines.
fn push_hunk(
    buf: &mut String,
    old_lines: &[&[u8]],
    new_lines: &[&[u8]],
    h: &LineHunk,
) -> Result<(), Error> {
    push(
        buf,
        &format!(
            "@@ -{} +{} @@",
            range(h.old_start, h.old_len),
            range(h.new_start, h.new_len)
        ),
    );
    push_lines(buf, '-', slice(old_lines, h.old_start, h.old_len)?);
    push_lines(buf, '+', slice(new_lines, h.new_start, h.new_len)?);
    Ok(())
}

/// The two blob ids of a file, as the model writes them.
type PairKey = (Option<String>, Option<String>);

/// What the plain diffs of one `raw` run have used. They are the fallback for
/// files the model did not analyze (R28), and they have their own bound
/// (R32): the bytes they write stay near `Options::max_total_diff_bytes`.
///
/// * Every degraded file is charged what it prints, a pair of blobs seen at
///   several paths included, so many paths on one pair cannot multiply the
///   output past the budget.
/// * The decision is made before a blob is read: from the header sizes (old
///   plus new bytes) for a pair not seen yet, from the length of its earlier
///   rendering for one that was. After the file is printed, the real length
///   is charged, so a rendering that is longer than its estimate (escapes
///   grow a line) can overshoot by at most one file.
/// * A pair is diffed once.
///
/// They have a second bound, on the work and not on the output (R36): the
/// lines the plain diffs read, old plus new, against
/// `Options::max_total_diff_lines`. A diff is cheap or dear by its input, and a
/// file can read a million lines and print ten. The lines of a pair are counted
/// after its blobs are read and before the diff runs, by newline bytes, and a
/// pair seen again is charged again, as the bytes are, from the count of its
/// first reading and before anything is read. A file left out is marked and
/// counted as not shown, like the byte bound's.
#[derive(Default)]
struct Plain {
    used: u64,
    lines_used: u64,
    /// For each pair shown: its hunks, the bytes its rendering took, and the
    /// lines of the two blobs.
    pairs: HashMap<PairKey, (Rc<Vec<LineHunk>>, u64, u64)>,
}

/// The two blobs of a file with hunks, kept between the validation pass and
/// the stream pass (R37).
struct Held {
    old: Vec<u8>,
    new: Vec<u8>,
}

/// The oid of one side for a `#` line, escaped.
fn oid_text(oid: Option<&str>) -> String {
    oid.map_or_else(|| "none".to_owned(), |o| show(o.as_bytes()))
}

/// `# old <oid> <size> bytes` and `# new ...` for the sides a file has, with
/// the size from the object header. A side whose header cannot be read gets
/// the error in place of the size, and counts as not shown.
fn push_sizes(buf: &mut String, repo: &Repo, file: &ModelFile) -> usize {
    let mut unreadable = 0;
    for (name, oid) in [("old", &file.old_oid), ("new", &file.new_oid)] {
        let Some(oid) = oid else { continue };
        match repo.blob_size_by_hex(oid) {
            Ok(size) => push(
                buf,
                &format!("# {name} {} {size} bytes", show(oid.as_bytes())),
            ),
            Err(e) => {
                unreadable = 1;
                push(
                    buf,
                    &format!(
                        "# {name} {} size unavailable: {}",
                        show(oid.as_bytes()),
                        core_text(&e.to_string())
                    ),
                );
            }
        }
    }
    unreadable
}

/// The fallback for a file that is one zero-line unit because of `reason`
/// (I6: when the analysis cannot be trusted or did not run, show a plain
/// diff). Returns 1 if the file could not be shown in full, else 0.
///
/// * `submodule`: the two commit ids, never looked up.
/// * `too_large`: the ids and the sizes from the headers, nothing read.
/// * `bad_object`: the ids the tree names, nothing read. The object is not the
///   kind its mode says, so there is no size or text to show (R34). The modes
///   are in the notes above.
/// * `binary`: `Binary files differ`.
/// * `symlink`, `lfs_pointer`, `hunk_cap_exceeded`, `diff_budget_exceeded`,
///   `diff_work_exceeded`:
///   both blobs through the capped reader and a line diff, marked with
///   `# not analyzed: <reason>, plain diff`. A symlink's blob is its target,
///   shown as a text line. A blob over the cap or unreadable is a marked
///   line, never silence.
fn push_degraded(
    buf: &mut String,
    repo: &Repo,
    file: &ModelFile,
    reason: Reason,
    opts: &Options,
    read: ReadSide,
    plain: &mut Plain,
) -> Result<usize, Error> {
    let name = reason_name(reason);
    match reason {
        Reason::Binary => {
            // Equal ids are equal bytes: the model's rename or mode note is
            // all there is to say (m1).
            if file.old_oid != file.new_oid {
                push(buf, "Binary files differ");
            }
            return Ok(0);
        }
        Reason::Submodule => {
            push(buf, &format!("# not analyzed: {name}"));
            push(
                buf,
                &format!(
                    "# submodule {} -> {}",
                    oid_text(file.old_oid.as_deref()),
                    oid_text(file.new_oid.as_deref())
                ),
            );
            return Ok(0);
        }
        Reason::TooLarge => {
            push(buf, &format!("# not analyzed: {name}"));
            return Ok(push_sizes(buf, repo, file));
        }
        Reason::NonUtf8
        | Reason::RenameLimitExceeded
        | Reason::UnsupportedLanguage
        | Reason::ParseError
        | Reason::ParseBudgetExceeded
        | Reason::ClauseBudgetExceeded => return Ok(0),
        Reason::BadObject => {
            push(buf, &format!("# not analyzed: {name}"));
            for (side, oid) in [("old", &file.old_oid), ("new", &file.new_oid)] {
                if let Some(oid) = oid {
                    push(buf, &format!("# {side} {}", oid_text(Some(oid))));
                }
            }
            return Ok(0);
        }
        Reason::Symlink
        | Reason::LfsPointer
        | Reason::HunkCapExceeded
        | Reason::DiffBudgetExceeded
        | Reason::DiffWorkExceeded => {}
    }
    let key = (file.old_oid.clone(), file.new_oid.clone());
    // Decide before any read. A header that cannot be read is a read failure.
    let cost = match plain.pairs.get(&key) {
        Some((_, rendered, _)) => *rendered,
        None => {
            let mut total: u64 = 0;
            for oid in [&file.old_oid, &file.new_oid].into_iter().flatten() {
                match repo.blob_size_by_hex(oid) {
                    // A blob over the cap is never read. Only a symlink gets
                    // here that way (the model classes it by mode, before its
                    // size): show the ids and sizes like a too_large file. It
                    // is a degraded file shown as far as the cap allows, not a
                    // read failure.
                    Ok(size) if size > opts.max_blob_bytes => {
                        push(buf, &format!("# not analyzed: {name}"));
                        return Ok(push_sizes(buf, repo, file));
                    }
                    Ok(size) => total = total.saturating_add(size),
                    Err(e) => return Ok(unavailable(buf, name, &e)),
                }
            }
            total
        }
    };
    if plain.used.saturating_add(cost) > opts.max_total_diff_bytes {
        push(
            buf,
            &format!("# not analyzed: {name}, plain diff skipped: the raw diff budget is spent"),
        );
        push_sizes(buf, repo, file);
        // Not shown, like a read failure: the run says so and exits nonzero.
        return Ok(1);
    }
    // A pair seen again has its line count already: decide before any read.
    let seen_lines = plain.pairs.get(&key).map(|(_, _, lines)| *lines);
    if seen_lines.is_some_and(|lines| over_work(plain, lines, opts)) {
        return Ok(skipped_for_work(buf, repo, file, name));
    }
    let (old, new) = match (read(file.old_oid.as_deref()), read(file.new_oid.as_deref())) {
        (Ok(old), Ok(new)) => (old, new),
        (Err(e), _) | (_, Err(e)) => return Ok(unavailable(buf, name, &e)),
    };
    // A new pair is counted after its blobs are read and before it is diffed.
    let lines = seen_lines.unwrap_or_else(|| line_count(&old).saturating_add(line_count(&new)));
    if seen_lines.is_none() && over_work(plain, lines, opts) {
        return Ok(skipped_for_work(buf, repo, file, name));
    }
    plain.lines_used = plain.lines_used.saturating_add(lines);
    let hunks = match plain.pairs.get(&key) {
        Some((done, _, _)) => Rc::clone(done),
        None => Rc::new(diff_lines(&old, &new)),
    };
    let before = buf.len();
    push(buf, &format!("# not analyzed: {name}, plain diff"));
    let (old_lines, new_lines) = (split_lines(&old), split_lines(&new));
    for h in hunks.iter() {
        push_hunk(buf, &old_lines, &new_lines, h)?;
    }
    let rendered = (buf.len() - before) as u64;
    plain.used = plain.used.saturating_add(rendered);
    plain.pairs.entry(key).or_insert((hunks, rendered, lines));
    Ok(0)
}

/// Whether charging `lines` more would pass the line bound of the plain diffs.
fn over_work(plain: &Plain, lines: u64, opts: &Options) -> bool {
    plain.lines_used.saturating_add(lines) > opts.max_total_diff_lines
}

/// The marker for a plain diff left out because the line bound is spent. Like
/// the byte bound's: the blobs are named, the file counts as not shown, and the
/// run exits 2.
fn skipped_for_work(buf: &mut String, repo: &Repo, file: &ModelFile, name: &str) -> usize {
    push(
        buf,
        &format!("# not analyzed: {name}, plain diff skipped: the diff work budget is spent"),
    );
    push_sizes(buf, repo, file);
    1
}

/// The line for a file whose plain diff could not be read. It counts as not
/// shown.
fn unavailable(buf: &mut String, name: &str, e: &Error) -> usize {
    push(
        buf,
        &format!(
            "# not analyzed: {name}, plain diff unavailable: {}",
            core_text(&e.to_string())
        ),
    );
    1
}

/// The raw diff of `model`, read from the repository at `repo_path`, written
/// to `out`. Returns how many files could not be shown (their blobs could not
/// be read after output started); they are marked in the output.
pub fn render(
    repo_path: &Path,
    model: &Model,
    opts: &Options,
    out: &mut dyn std::io::Write,
) -> Result<usize, Stop> {
    render_with(repo_path, model, opts, out, &|repo, hex, cap| {
        repo.read_blob_capped(hex, cap)
    })
}

/// Reads one side of a file: the blob a model oid names, or nothing for an
/// absent side.
type ReadSide<'a> = &'a dyn Fn(Option<&str>) -> Result<Vec<u8>, Error>;

/// How `render` reads a blob: by id, under a cap. A seam, so that a test can
/// make a read fail after output started.
type ReadBlob<'a> = &'a dyn Fn(&Repo, &str, u64) -> Result<Vec<u8>, Error>;

fn render_with(
    repo_path: &Path,
    model: &Model,
    opts: &Options,
    out: &mut dyn std::io::Write,
    read_blob: ReadBlob,
) -> Result<usize, Stop> {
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
            Some(hex) => read_blob(&repo, hex, opts.max_blob_bytes),
            None => Ok(Vec::new()),
        }
    };

    // First pass, before the first byte is written: everything that can be
    // wrong with the model or the blobs it names, so that stdout stays empty
    // on these failures (R30). The bytes of a file with hunks are kept for the
    // stream pass, so each blob is read once by raw (R37, #20).
    //
    // What is kept is bounded by `max_total_diff_bytes`. The model admitted the
    // blobs of the files with hunks under that same budget (a pair is counted
    // once), so for a model from `build_model` everything fits. A file that
    // would pass it is validated and dropped, and read again when it is
    // streamed, as before: a model that did not come from the engine cannot
    // make this pass hold more. A pair that several paths share is read and
    // kept once.
    let mut held: Vec<Option<Rc<Held>>> = vec![None; model.files.len()];
    let mut kept_bytes: u64 = 0;
    let mut by_pair: HashMap<PairKey, Rc<Held>> = HashMap::new();
    for ((file, hunks), slot) in model.files.iter().zip(&by_file).zip(held.iter_mut()) {
        path_text(file.old_path_bytes_hex.as_deref())?;
        path_text(file.new_path_bytes_hex.as_deref())?;
        if hunks.iter().all(|h| is_zero(h)) {
            continue;
        }
        let line_hunks: Vec<LineHunk> = hunks.iter().map(|h| line_hunk(h)).collect();
        let key = (file.old_oid.clone(), file.new_oid.clone());
        let (pair, is_new) = match by_pair.get(&key) {
            Some(pair) => (Rc::clone(pair), false),
            None => {
                let old = read(file.old_oid.as_deref())?;
                let new = read(file.new_oid.as_deref())?;
                (Rc::new(Held { old, new }), true)
            }
        };
        let old_lines = split_lines(&pair.old).len();
        let new_lines = split_lines(&pair.new).len();
        validate_hunks(old_lines, new_lines, &line_hunks).map_err(|e| {
            model_error(&format!(
                "a hunk lies outside its blob ({})",
                e.problem.code()
            ))
        })?;
        if !is_new {
            *slot = Some(pair);
            continue;
        }
        let size = (pair.old.len() as u64).saturating_add(pair.new.len() as u64);
        if kept_bytes.saturating_add(size) <= opts.max_total_diff_bytes {
            kept_bytes += size;
            by_pair.insert(key, Rc::clone(&pair));
            *slot = Some(pair);
        }
    }
    drop(by_pair);

    // Second pass: one file at a time through the writer. A file with hunks
    // streams from the bytes the first pass kept, so its blobs cannot go away
    // between the passes (R37). Once output has started, a read that fails now
    // (a plain diff, which reads here, or a file past the kept bound) cannot be
    // reported as a failure of the whole run with empty stdout: the file prints
    // `# not shown: <error>` or a plain diff marked unavailable, the later
    // files still print, and the count comes back so that the command exits 2.
    // Nothing is cut short without a mark.
    let reasons = reasons_by_file(model);
    let mut plain = Plain::default();
    let mut missing = 0;
    for (((file, hunks), reasons), slot) in model
        .files
        .iter()
        .zip(&by_file)
        .zip(&reasons)
        .zip(held.iter_mut())
    {
        let mut chunk = String::new();
        // Taken, so the bytes are freed once the last file that shares them is
        // written.
        let kept = slot.take();
        match file_chunk(
            &mut chunk, &repo, file, hunks, reasons, opts, &read, &mut plain, kept,
        ) {
            Ok(unshown) => missing += unshown,
            Err(e) => {
                // Core's message is escaped already (I3, #18).
                push(
                    &mut chunk,
                    &format!("# not shown: {}", core_text(&e.to_string())),
                );
                missing += 1;
            }
        }
        out.write_all(chunk.as_bytes()).map_err(Stop::write)?;
    }
    Ok(missing)
}

fn line_hunk(h: &ModelHunk) -> LineHunk {
    LineHunk {
        old_start: h.old_start,
        old_len: h.old_len,
        new_start: h.new_start,
        new_len: h.new_len,
    }
}

/// The reasons of `not_analyzed`, by the file index the entry names
/// (`not_analyzed.file`, #50), built once for the whole run. An index out of
/// range is skipped: the join never rests on the path text.
fn reasons_by_file(model: &Model) -> Vec<Vec<Reason>> {
    let mut by_file: Vec<Vec<Reason>> = vec![Vec::new(); model.files.len()];
    for n in &model.not_analyzed {
        if let Some(slot) = by_file.get_mut(n.file) {
            slot.push(n.reason);
        }
    }
    by_file
}

/// The text of one file of the raw diff. Returns how many files it could not
/// show in full (0 or 1).
#[allow(clippy::too_many_arguments)]
fn file_chunk(
    buf: &mut String,
    repo: &Repo,
    file: &ModelFile,
    hunks: &[&ModelHunk],
    reasons: &[Reason],
    opts: &Options,
    read: ReadSide,
    plain: &mut Plain,
    kept: Option<Rc<Held>>,
) -> Result<usize, Error> {
    let old = path_text(file.old_path_bytes_hex.as_deref())?;
    let new = path_text(file.new_path_bytes_hex.as_deref())?;
    let side = |prefix: &str, path: &Option<String>| match path {
        Some(path) => format!(
            "{prefix} {}/{path}",
            if prefix == "---" { 'a' } else { 'b' }
        ),
        None => format!("{prefix} /dev/null"),
    };
    push(buf, &side("---", &old));
    push(buf, &side("+++", &new));
    for note in file_notes(file) {
        push(buf, &note);
    }
    for reason in reasons {
        if is_note(*reason) {
            push(buf, &format!("# note: {}", reason_name(*reason)));
        }
    }

    if hunks.iter().all(|h| is_zero(h)) {
        return match degraded(reasons) {
            Some(reason) => push_degraded(buf, repo, file, reason, opts, read, plain),
            None => {
                let empty = matches!(file.status.as_str(), "added" | "deleted");
                push(
                    buf,
                    if empty {
                        "# empty file"
                    } else {
                        "# no line changes"
                    },
                );
                Ok(0)
            }
        };
    }
    // The bytes the validation pass kept, else (a file past the kept bound)
    // read now.
    let (old_bytes, new_bytes);
    let (old_bytes, new_bytes): (&[u8], &[u8]) = match &kept {
        Some(held) => (&held.old, &held.new),
        None => {
            old_bytes = read(file.old_oid.as_deref())?;
            new_bytes = read(file.new_oid.as_deref())?;
            (&old_bytes, &new_bytes)
        }
    };
    let (old_lines, new_lines) = (split_lines(old_bytes), split_lines(new_bytes));
    for h in hunks {
        push_hunk(buf, &old_lines, &new_lines, &line_hunk(h))?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_core::build_model;
    use review_testkit::{
        RepoBuilder, Scenario, hostile_tree_diff, large_blob, submodule_added, symlink_added,
    };

    fn model_of(s: &Scenario, opts: &Options) -> Model {
        build_model(s.repo.path(), &s.base, &s.head, None, opts).expect("model")
    }

    /// Renders `model` with `opts`: the text and the count of files not shown.
    fn render_text(s: &Scenario, model: &Model, opts: &Options) -> (String, usize) {
        let mut out = Vec::new();
        let missing = render(s.repo.path(), model, opts, &mut out)
            .unwrap_or_else(|_| panic!("render failed"));
        (String::from_utf8(out).expect("raw is UTF-8"), missing)
    }

    fn raw_of(s: &Scenario, opts: &Options) -> String {
        render_text(s, &model_of(s, opts), opts).0
    }

    #[test]
    fn a_retargeted_symlink_shows_both_targets() {
        let mut repo = RepoBuilder::new();
        repo.symlink("link", "../../etc/passwd");
        repo.write("keep.txt", b"keep\n");
        let base = repo.commit("base");
        repo.remove("link");
        repo.symlink("link", "/etc/shadow");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let text = raw_of(&s, &Options::default());
        assert!(
            text.contains("# not analyzed: symlink, plain diff\n"),
            "{text}"
        );
        assert!(text.contains("-../../etc/passwd\n"), "{text}");
        assert!(text.contains("+/etc/shadow\n"), "{text}");
        assert!(text.contains("@@ -1,1 +1,1 @@\n"), "{text}");
    }

    #[test]
    fn a_symlink_over_the_cap_prints_its_sizes_and_exits_clean() {
        // The model classes a symlink by mode, before the size check, so a
        // symlink whose target is over the cap reaches raw as a symlink. The
        // capped reader would refuse it and the run would exit 2 every time.
        // It prints ids and sizes like a too_large file, and counts as shown.
        let mut repo = RepoBuilder::new();
        repo.symlink("link", "../../a/long/target/path/one");
        repo.write("keep.txt", b"keep\n");
        let base = repo.commit("base");
        repo.remove("link");
        repo.symlink("link", "../../a/long/target/path/two");
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let opts = Options {
            max_blob_bytes: 10,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0, "{text}");
        assert!(text.contains("# not analyzed: symlink\n"), "{text}");
        assert!(text.contains("# old ") && text.contains("# new "), "{text}");
        assert!(text.contains(" 28 bytes\n"), "{text}");
        assert!(!text.contains("unavailable"), "{text}");
        assert!(!text.contains("@@"), "{text}");
    }

    #[test]
    fn a_retargeted_lfs_pointer_shows_the_changed_lines() {
        let s = review_testkit::lfs_pointer();
        let text = raw_of(&s, &Options::default());
        assert!(
            text.contains("# not analyzed: lfs_pointer, plain diff\n"),
            "{text}"
        );
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        // The two changed lines are one hunk: removed lines, then added ones.
        assert!(
            text.contains(&format!(
                "@@ -2,2 +2,2 @@\n-oid sha256:{a}\n-size 1234\n+oid sha256:{b}\n+size 5678\n"
            )),
            "{text}"
        );
    }

    /// Four files with their own text, one changed line each, `f1.txt` first.
    fn four_files() -> Scenario {
        let text = |tag: &str, edit: bool| -> Vec<u8> {
            (0..30)
                .map(|i| {
                    if edit && i % 10 == 5 {
                        format!("{tag} EDITED {i}\n")
                    } else {
                        format!("{tag} line {i}\n")
                    }
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut repo = RepoBuilder::new();
        for i in 1..=4 {
            repo.write(format!("f{i}.txt"), &text(&format!("file{i}"), false));
        }
        let base = repo.commit("base");
        for i in 1..=4 {
            repo.write(format!("f{i}.txt"), &text(&format!("file{i}"), true));
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    #[test]
    fn a_hunk_capped_file_and_every_later_one_show_their_changes() {
        let s = four_files();
        // Each file has three hunks. The cap of 4 lets f1 through and degrades
        // f2 to f4 (the C1 repro: a big file used to hide everything after it).
        let opts = Options {
            max_hunks: 4,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        assert_eq!(model.not_analyzed.len(), 3);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0);
        assert_eq!(
            text.matches("# not analyzed: hunk_cap_exceeded, plain diff\n")
                .count(),
            3,
            "{text}"
        );
        for i in 1..=4 {
            assert!(
                text.contains(&format!("+file{i} EDITED 5\n")),
                "f{i}: {text}"
            );
            assert!(
                text.contains(&format!("+file{i} EDITED 25\n")),
                "f{i}: {text}"
            );
        }
        // Three hunks per file, twelve in all, and no more.
        assert_eq!(text.matches("\n@@ ").count(), 12, "{text}");
    }

    #[test]
    fn a_file_degraded_by_the_diff_budget_shows_its_changes() {
        let s = four_files();
        // About 840 bytes a file: two fit the model's budget.
        let opts = Options {
            max_total_diff_bytes: 2000,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0);
        assert_eq!(
            text.matches("# not analyzed: diff_budget_exceeded, plain diff\n")
                .count(),
            2,
            "{text}"
        );
        assert!(text.contains("+file3 EDITED 15\n"), "{text}");
        assert!(text.contains("+file4 EDITED 15\n"), "{text}");
    }

    #[test]
    fn the_plain_diff_has_its_own_work_bound() {
        // Six degraded files, room for two plain diffs: the rest say so, with
        // the oids, and are not silent.
        let text = |tag: &str, edit: bool| -> Vec<u8> {
            (0..30)
                .map(|i| {
                    format!(
                        "{tag} {} {i}\n",
                        if edit && i == 7 { "EDIT" } else { "line" }
                    )
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut repo = RepoBuilder::new();
        for i in 1..=6 {
            repo.write(format!("g{i}.txt"), &text(&format!("file{i}"), false));
        }
        let base = repo.commit("base");
        for i in 1..=6 {
            repo.write(format!("g{i}.txt"), &text(&format!("file{i}"), true));
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let opts = Options {
            max_total_diff_bytes: 1900,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        // Two files fit (about 880 bytes each): g3 to g6 degrade.
        assert_eq!(model.not_analyzed.len(), 4, "{:#?}", model.not_analyzed);
        // The plain diffs get their own budget, smaller here: a file is
        // decided from its header sizes (about 880 bytes), and what it
        // printed (about 100) is charged after it. Two fit in 1000.
        let raw_opts = Options {
            max_total_diff_bytes: 1000,
            ..Options::default()
        };
        let (out, missing) = render_text(&s, &model, &raw_opts);
        // R32: a file skipped for the budget is not shown, so it is counted
        // like a read failure and the command exits nonzero.
        assert_eq!(missing, 2, "{out}");
        assert_eq!(
            out.matches("diff_budget_exceeded, plain diff\n").count(),
            2,
            "{out}"
        );
        assert_eq!(
            out.matches("diff_budget_exceeded, plain diff skipped: the raw diff budget is spent\n")
                .count(),
            2,
            "{out}"
        );
        assert_eq!(out.matches("\n# old ").count(), 2, "{out}");
    }

    #[test]
    fn a_submodule_prints_its_commit_ids_and_looks_nothing_up() {
        let s = submodule_added();
        let model = model_of(&s, &Options::default());
        let new = model.files[0].new_oid.clone().expect("a gitlink id");
        let text = raw_of(&s, &Options::default());
        assert!(
            text.contains(&format!("# submodule none -> {new}\n")),
            "{text}"
        );
        assert!(text.contains("# not analyzed: submodule\n"), "{text}");
    }

    #[test]
    fn a_too_large_file_prints_its_ids_and_sizes() {
        let mut s = large_blob();
        let opts = Options {
            max_blob_bytes: 10,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let i = model
            .files
            .iter()
            .position(|f| f.new_path.as_deref() == Some("big.txt"))
            .expect("big.txt");
        let (old, new) = (
            model.files[i].old_oid.clone().unwrap(),
            model.files[i].new_oid.clone().unwrap(),
        );
        let size =
            |s: &mut Scenario, oid: &str| s.repo.git(&["cat-file", "-s", oid]).trim().to_owned();
        let (old_size, new_size) = (size(&mut s, &old), size(&mut s, &new));
        let text = raw_of(&s, &opts);
        assert!(text.contains("# not analyzed: too_large\n"), "{text}");
        assert!(
            text.contains(&format!("# old {old} {old_size} bytes\n")),
            "{text}"
        );
        assert!(
            text.contains(&format!("# new {new} {new_size} bytes\n")),
            "{text}"
        );
    }

    /// R34: a file whose entry lies about its object prints its ids and no
    /// content, like a `too_large` file prints its ids and sizes. The object
    /// is never read, so there is no size either, and the file counts as shown.
    #[test]
    fn a_bad_object_prints_its_ids_and_reads_nothing() {
        let s = hostile_tree_diff();
        let model = model_of(&s, &Options::default());
        let (text, missing) = render_text(&s, &model, &Options::default());
        assert_eq!(missing, 0, "{text}");
        let find = |path: &str| {
            model
                .files
                .iter()
                .find(|f| f.new_path.as_deref().or(f.old_path.as_deref()) == Some(path))
                .expect("the file is in the model")
        };
        // Each file starts with its `---` line.
        let section = |path: &str| -> String {
            text.split("--- ")
                .find(|c| c.contains(&format!("+++ b/{path}\n")))
                .unwrap_or_else(|| panic!("no section for {path}: {text}"))
                .to_owned()
        };
        // `fake_blob` is an addition: a new side only.
        let new = find("fake_blob").new_oid.clone().unwrap();
        let s1 = section("fake_blob");
        assert!(s1.contains("# not analyzed: bad_object\n"), "{s1}");
        assert!(s1.contains(&format!("# new {new}\n")), "{s1}");
        assert!(!s1.contains("# old "), "{s1}");
        assert!(!s1.contains("bytes"), "{s1}");
        // `moved` has both sides, and a directory mode on each.
        let (old, new) = (
            find("moved").old_oid.clone().unwrap(),
            find("moved").new_oid.clone().unwrap(),
        );
        let s2 = section("moved");
        assert!(s2.contains("# not analyzed: bad_object\n"), "{s2}");
        assert!(s2.contains(&format!("# old {old}\n")), "{s2}");
        assert!(s2.contains(&format!("# new {new}\n")), "{s2}");
    }

    /// The reasons of a file are the ones whose entry names it by index (#50),
    /// not the ones whose path text equals the file's. The entry's text is wrong
    /// here, and the symlink is still shown as not analyzed.
    #[test]
    fn a_reason_is_joined_to_its_file_by_index_and_not_by_path_text() {
        let s = symlink_added();
        let mut model = model_of(&s, &Options::default());
        assert_eq!(model.not_analyzed.len(), 1);
        model.not_analyzed[0].path = "elsewhere".into();
        let (text, missing) = render_text(&s, &model, &Options::default());
        assert_eq!(missing, 0, "{text}");
        assert!(
            text.contains("# not analyzed: symlink, plain diff\n"),
            "{text}"
        );
    }

    #[test]
    fn a_blob_that_cannot_be_read_is_a_marked_line_not_silence() {
        let s = symlink_added();
        let mut model = model_of(&s, &Options::default());
        model.files[0].new_oid = Some("1".repeat(40));
        let (text, missing) = render_text(&s, &model, &Options::default());
        assert_eq!(missing, 1, "{text}");
        assert!(
            text.contains("# not analyzed: symlink, plain diff unavailable: "),
            "{text}"
        );
    }

    /// A writer that keeps each `write` call apart.
    #[derive(Default)]
    struct Chunks(Vec<Vec<u8>>);

    impl std::io::Write for Chunks {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn raw_is_written_file_by_file() {
        // I1: the output is never one buffer for the whole diff. Each file is
        // written on its own, so memory follows one file, not the diff.
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let mut out = Chunks::default();
        render(s.repo.path(), &model, &opts, &mut out).unwrap();
        let headers = |c: &Vec<u8>| String::from_utf8_lossy(c).matches("--- ").count();
        assert!(out.0.len() >= 4, "{} writes", out.0.len());
        assert!(
            out.0.iter().all(|c| headers(c) <= 1),
            "a write holds two files"
        );
        assert_eq!(out.0.iter().map(headers).sum::<usize>(), 4);
    }

    #[test]
    fn a_bad_hunk_in_the_last_file_leaves_stdout_empty() {
        // Every hunk range is checked before the first byte is written.
        let s = four_files();
        let opts = Options::default();
        let mut model = model_of(&s, &opts);
        let last = model.hunks.len() - 1;
        model.hunks[last].new_len += 1000;
        let mut out = Chunks::default();
        let result = render(s.repo.path(), &model, &opts, &mut out);
        assert!(matches!(result, Err(Stop::Failed(Error::Conservation(_)))));
        assert!(
            out.0.is_empty(),
            "{} writes before the failure",
            out.0.len()
        );
    }

    /// The `# not shown:` line carries a core error as core wrote it, already
    /// escaped (#18): a backslash in it is not escaped a second time.
    #[test]
    fn a_core_error_in_a_not_shown_line_is_not_escaped_twice() {
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let victim = model.files[1].new_oid.clone().unwrap();
        let seen = std::cell::Cell::new(0);
        let read = |repo: &Repo, hex: &str, cap: u64| {
            if hex == victim {
                seen.set(seen.get() + 1);
                if seen.get() > 1 {
                    return Err(Error::Git("object a\\x1bb".into()));
                }
            }
            repo.read_blob_capped(hex, cap)
        };
        // R37: a file with hunks is streamed from the bytes validation kept, so
        // this read is never made. A raw budget of 1 byte keeps nothing, and
        // the stream pass reads the blobs again, the one path left where a read
        // can fail after output started.
        let unkept = Options {
            max_total_diff_bytes: 1,
            ..Options::default()
        };
        let mut out = Chunks::default();
        render_with(s.repo.path(), &model, &unkept, &mut out, &read)
            .unwrap_or_else(|_| panic!("render failed"));
        let text: String = out
            .0
            .iter()
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        assert!(
            text.contains("# not shown: git: object a\\x1bb\n"),
            "{text}"
        );
    }

    /// The backstop of I3 for the lines of raw that carry a core message: a raw
    /// control character is escaped once and cannot forge a line.
    #[test]
    fn a_raw_control_character_in_a_core_error_is_escaped_in_a_not_shown_line() {
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let victim = model.files[1].new_oid.clone().unwrap();
        let seen = std::cell::Cell::new(0);
        let read = |repo: &Repo, hex: &str, cap: u64| {
            if hex == victim {
                seen.set(seen.get() + 1);
                if seen.get() > 1 {
                    return Err(Error::Git("a\u{1b}b\n# forged \u{202e}c".into()));
                }
            }
            repo.read_blob_capped(hex, cap)
        };
        // R37: a file with hunks is streamed from the bytes validation kept, so
        // this read is never made. A raw budget of 1 byte keeps nothing, and
        // the stream pass reads the blobs again, the one path left where a read
        // can fail after output started.
        let unkept = Options {
            max_total_diff_bytes: 1,
            ..Options::default()
        };
        let mut out = Chunks::default();
        render_with(s.repo.path(), &model, &unkept, &mut out, &read)
            .unwrap_or_else(|_| panic!("render failed"));
        let text: String = out
            .0
            .iter()
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{202e}'),
            "{text:?}"
        );
        assert!(
            text.contains("# not shown: git: a\\x1bb\\x0a# forged \\u{202e}c\n"),
            "{text:?}"
        );
    }

    #[test]
    fn a_blob_that_cannot_be_read_mid_stream_is_marked_and_the_run_goes_on() {
        // The up-front check read every blob once. A blob that vanishes after
        // that (a concurrent gc) fails the second read: the file says so, the
        // later files are still printed, and the count is returned so that the
        // command exits 2. It is never cut short without a mark.
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let victim = model.files[1].new_oid.clone().unwrap();
        let seen = std::cell::Cell::new(0);
        let read = |repo: &Repo, hex: &str, cap: u64| {
            if hex == victim {
                seen.set(seen.get() + 1);
                if seen.get() > 1 {
                    return Err(Error::Git("object vanished".into()));
                }
            }
            repo.read_blob_capped(hex, cap)
        };
        // R37: a file with hunks is streamed from the bytes validation kept, so
        // this read is never made. A raw budget of 1 byte keeps nothing, and
        // the stream pass reads the blobs again, the one path left where a read
        // can fail after output started.
        let unkept = Options {
            max_total_diff_bytes: 1,
            ..Options::default()
        };
        let mut out = Chunks::default();
        let missing = render_with(s.repo.path(), &model, &unkept, &mut out, &read)
            .unwrap_or_else(|_| panic!("render failed"));
        let text: String = out
            .0
            .iter()
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        assert_eq!(missing, 1, "{text}");
        assert!(
            text.contains("# not shown: git: object vanished\n"),
            "{text}"
        );
        assert!(text.contains("--- a/f4.txt\n"), "{text}");
        assert!(text.contains("+file4 EDITED 25\n"), "{text}");
    }

    // ---- R37: a blob of a file with hunks is read once by raw's own passes ----

    /// Renders with a read seam that counts the reads of each blob id. Returns
    /// the text, the count of files not shown, and the reads.
    fn render_counting(
        s: &Scenario,
        model: &Model,
        opts: &Options,
        fail_after: Option<(&str, usize)>,
    ) -> (String, usize, std::collections::BTreeMap<String, usize>) {
        let reads = std::cell::RefCell::new(std::collections::BTreeMap::<String, usize>::new());
        let read = |repo: &Repo, hex: &str, cap: u64| {
            let n = {
                let mut reads = reads.borrow_mut();
                let n = reads.entry(hex.to_owned()).or_insert(0);
                *n += 1;
                *n
            };
            match fail_after {
                Some((victim, after)) if victim == hex && n > after => {
                    Err(Error::Git("object vanished".into()))
                }
                _ => repo.read_blob_capped(hex, cap),
            }
        };
        let mut out = Chunks::default();
        let missing = render_with(s.repo.path(), model, opts, &mut out, &read)
            .unwrap_or_else(|_| panic!("render failed"));
        let text: String = out
            .0
            .iter()
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        (text, missing, reads.into_inner())
    }

    #[test]
    fn each_blob_of_a_file_with_hunks_is_read_once() {
        // Validation reads a file's blobs and streaming used to read them
        // again (#20). The bytes are kept between the two passes, so each blob
        // is read once by raw. The model's own read is another, not counted here.
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let (text, missing, reads) = render_counting(&s, &model, &opts, None);
        assert_eq!(missing, 0, "{text}");
        assert_eq!(reads.len(), 8, "{reads:?}");
        for (oid, n) in &reads {
            assert_eq!(*n, 1, "{oid} was read {n} times");
        }
        assert_eq!(text, raw_of(&s, &opts), "the output is the same");
    }

    #[test]
    fn a_blob_that_vanishes_after_validation_is_not_read_again() {
        // R37: a file with hunks streams from the bytes validation read, so a
        // blob that goes away between the passes cannot fail it. The plain-diff
        // path, which reads at stream time, can still fail and is marked.
        let s = four_files();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let victim = model.files[1].new_oid.clone().unwrap();
        let (text, missing, reads) = render_counting(&s, &model, &opts, Some((&victim, 1)));
        assert_eq!(missing, 0, "{text}");
        assert_eq!(reads[&victim], 1);
        assert!(!text.contains("# not shown"), "{text}");
        assert!(text.contains("+file2 EDITED 15\n"), "{text}");
    }

    #[test]
    fn paths_that_share_a_pair_with_hunks_read_it_once() {
        let text = |edit: bool| -> Vec<u8> {
            (0..30)
                .map(|i| {
                    if edit && i == 15 {
                        format!("same EDITED {i}\n")
                    } else {
                        format!("same line {i}\n")
                    }
                })
                .collect::<String>()
                .into_bytes()
        };
        let mut repo = RepoBuilder::new();
        for p in ["a.txt", "b.txt", "c.txt"] {
            repo.write(p, &text(false));
        }
        let base = repo.commit("base");
        for p in ["a.txt", "b.txt", "c.txt"] {
            repo.write(p, &text(true));
        }
        let head = repo.commit("head");
        let s = Scenario { repo, base, head };
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let (text, missing, reads) = render_counting(&s, &model, &opts, None);
        assert_eq!(missing, 0, "{text}");
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert!(reads.values().all(|n| *n == 1), "{reads:?}");
        assert_eq!(text.matches("+same EDITED 15\n").count(), 3, "{text}");
    }

    #[test]
    fn the_kept_bytes_are_bounded_by_the_diff_budget_and_the_rest_are_read_again() {
        // The bytes kept between the passes never pass `max_total_diff_bytes`:
        // the model admits no more, and a model that held more would not be
        // kept in memory. A file that does not fit is read again at stream
        // time, as before, and the output does not change.
        let s = four_files();
        let model = model_of(&s, &Options::default());
        let repo = Repo::open(s.repo.path()).unwrap();
        let one_file: u64 = [&model.files[0].old_oid, &model.files[0].new_oid]
            .into_iter()
            .flatten()
            .map(|oid| repo.blob_size_by_hex(oid).unwrap())
            .sum();
        let small = Options {
            max_total_diff_bytes: one_file + one_file / 2,
            ..Options::default()
        };
        let (text, missing, reads) = render_counting(&s, &model, &small, None);
        assert_eq!(missing, 0, "{text}");
        let once = reads.values().filter(|n| **n == 1).count();
        let twice = reads.values().filter(|n| **n == 2).count();
        assert_eq!((once, twice), (2, 6), "{reads:?}");
        assert_eq!(
            text,
            raw_of(&s, &Options::default()),
            "the output is the same"
        );
    }

    #[test]
    fn a_plain_diff_reads_each_blob_once_at_stream_time() {
        let s = four_files();
        let opts = Options {
            max_hunks: 0,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing, reads) = render_counting(&s, &model, &opts, None);
        assert_eq!(missing, 0, "{text}");
        assert_eq!(reads.len(), 8, "{reads:?}");
        assert!(reads.values().all(|n| *n == 1), "{reads:?}");
    }

    /// A model of `n` files with no line changes and one `non_utf8` note each.
    /// No blob is read for such a file, so only the lookup of notes costs.
    fn synthetic(n: usize) -> Model {
        let mut model = model_of(&four_files(), &Options::default());
        model.files.clear();
        model.hunks.clear();
        model.not_analyzed.clear();
        for i in 0..n {
            let name = format!("d/{i:06}.txt");
            let hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
            model.files.push(ModelFile {
                status: "modified".into(),
                old_path: Some(name.clone()),
                new_path: Some(name.clone()),
                old_path_bytes_hex: Some(hex.clone()),
                new_path_bytes_hex: Some(hex.clone()),
                old_mode: Some("100644".into()),
                new_mode: Some("100644".into()),
                old_oid: None,
                new_oid: None,
                similarity_percent: None,
                test_links: None,
            });
            model.hunks.push(ModelHunk {
                id: format!("{i:064x}"),
                fingerprint: String::new(),
                file: i,
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: 0,
                change_kind: review_core::ChangeKind::Edit,
                content_kind: review_core::ContentKind::Code,
                tier: review_core::Tier::T2,
                flags: Vec::new(),
                confidence_milli: None,
            });
            model.not_analyzed.push(review_core::model::NotAnalyzed {
                file: i,
                path: name,
                path_bytes_hex: hex,
                reason: Reason::NonUtf8,
            });
        }
        model
    }

    #[test]
    fn the_notes_of_a_file_are_looked_up_not_scanned_for() {
        // I3: with a scan for every file, 40,000 files and 40,000 notes are
        // 1.6 billion comparisons. The test has a generous bound (10 s, through
        // `with_timeout`) so that it fails instead of hanging.
        let s = four_files();
        let model = synthetic(40_000);
        let path = s.repo.path().to_path_buf();
        // Measured: 0.46 s in a debug build, so 10 s is about 20 times that.
        let (took, missing, out) =
            review_testkit::with_timeout(std::time::Duration::from_secs(10), "raw", move || {
                let mut out = Vec::new();
                let started = std::time::Instant::now();
                let missing = render(&path, &model, &Options::default(), &mut out).ok();
                (started.elapsed(), missing, out)
            });
        eprintln!("40,000 files rendered in {took:?}");
        assert_eq!(missing, Some(0));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("# note: non_utf8\n").count(), 40_000);
        assert_eq!(text.matches("# no line changes\n").count(), 40_000);
    }

    #[test]
    fn reasons_by_file_matches_a_scan_of_the_list() {
        let mut model = synthetic(5);
        model.not_analyzed.push(review_core::model::NotAnalyzed {
            file: 2,
            path: "d/000002.txt".into(),
            path_bytes_hex: "642f3030303030322e747874".into(),
            reason: Reason::RenameLimitExceeded,
        });
        let map = reasons_by_file(&model);
        assert_eq!(map.len(), model.files.len());
        for (i, reasons) in map.iter().enumerate() {
            let scanned: Vec<Reason> = model
                .not_analyzed
                .iter()
                .filter(|n| n.file == i)
                .map(|n| n.reason)
                .collect();
            assert_eq!(reasons, &scanned);
        }
    }

    /// `n` symlinks, `l0` to `l{n-1}`, all retargeted from `../old` to `../new`:
    /// n paths, one blob pair.
    fn shared_pair(n: usize) -> Scenario {
        let mut repo = RepoBuilder::new();
        for i in 0..n {
            repo.symlink(format!("l{i}"), "../old");
        }
        let base = repo.commit("base");
        for i in 0..n {
            repo.remove(format!("l{i}"));
            repo.symlink(format!("l{i}"), "../new");
        }
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    /// Bytes one path's plain diff adds to the output, from the marker on.
    fn one_rendering() -> u64 {
        let s = shared_pair(1);
        let text = raw_of(&s, &Options::default());
        (text.len() - text.find("# not analyzed").expect("marker")) as u64
    }

    #[test]
    fn paths_that_share_a_pair_are_charged_for_every_rendering() {
        // R32: five paths, one blob pair. A budget for one and a half
        // renderings shows one in full; the others are skipped, marked, and
        // counted as not shown. A cache hit costs what it prints.
        let one = one_rendering();
        let s = shared_pair(5);
        let opts = Options {
            max_total_diff_bytes: one + one / 2,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        assert_eq!(model.not_analyzed.len(), 5);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 4, "{text}");
        assert_eq!(text.matches("symlink, plain diff\n").count(), 1, "{text}");
        assert_eq!(
            text.matches("symlink, plain diff skipped: the raw diff budget is spent\n")
                .count(),
            4,
            "{text}"
        );
        assert_eq!(text.matches("-../old\n").count(), 1, "{text}");
        // A skipped file still names its blobs and sizes.
        assert_eq!(text.matches("\n# old ").count(), 4, "{text}");
        assert_eq!(text.matches("\n# new ").count(), 4, "{text}");
    }

    #[test]
    fn a_budget_that_fits_every_rendering_shows_them_all() {
        let one = one_rendering();
        let s = shared_pair(5);
        let opts = Options {
            max_total_diff_bytes: one * 5,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0, "{text}");
        assert_eq!(text.matches("-../old\n").count(), 5, "{text}");
    }

    #[test]
    fn a_file_skipped_for_the_budget_reads_no_blob() {
        // The budget is decided from the header sizes, before the read: the
        // blobs of a skipped file are never read.
        let s = four_files();
        let opts = Options {
            max_hunks: 0,
            // About 780 bytes of old and new text a file: room for one.
            max_total_diff_bytes: 900,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        assert_eq!(model.not_analyzed.len(), 4);
        let reads = std::cell::RefCell::new(Vec::<String>::new());
        let read = |repo: &Repo, hex: &str, cap: u64| {
            reads.borrow_mut().push(hex.to_owned());
            repo.read_blob_capped(hex, cap)
        };
        let mut out = Chunks::default();
        let missing = render_with(s.repo.path(), &model, &opts, &mut out, &read)
            .unwrap_or_else(|_| panic!("render failed"));
        assert_eq!(missing, 3);
        let first = &model.files[0];
        let mut want = vec![
            first.old_oid.clone().unwrap(),
            first.new_oid.clone().unwrap(),
        ];
        want.sort();
        let mut got = reads.borrow().clone();
        got.sort();
        assert_eq!(got, want, "only the one shown file is read");
    }

    #[test]
    fn a_file_degraded_by_the_line_bound_shows_its_changes() {
        let s = four_files();
        // 60 lines a pair: one fits the model's bound, the other three degrade.
        let opts = Options {
            max_total_diff_lines: 100,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &Options::default());
        assert_eq!(missing, 0, "{text}");
        assert_eq!(
            text.matches("# not analyzed: diff_work_exceeded, plain diff\n")
                .count(),
            3,
            "{text}"
        );
        assert!(text.contains("+file2 EDITED 15\n"), "{text}");
        assert!(text.contains("+file4 EDITED 15\n"), "{text}");
    }

    #[test]
    fn the_plain_diff_has_its_own_line_bound() {
        // R36: every file is degraded (no hunks allowed) and the plain diffs
        // may read 100 lines: one file is 60, so the second would pass it. The
        // others are skipped and marked, counted as not shown, and still name
        // their blobs.
        let s = four_files();
        let model_opts = Options {
            max_hunks: 0,
            ..Options::default()
        };
        let model = model_of(&s, &model_opts);
        assert_eq!(model.not_analyzed.len(), 4);
        let raw_opts = Options {
            max_total_diff_lines: 100,
            ..Options::default()
        };
        let (text, missing) = render_text(&s, &model, &raw_opts);
        assert_eq!(missing, 3, "{text}");
        assert_eq!(
            text.matches("hunk_cap_exceeded, plain diff\n").count(),
            1,
            "{text}"
        );
        assert_eq!(
            text.matches("hunk_cap_exceeded, plain diff skipped: the diff work budget is spent\n")
                .count(),
            3,
            "{text}"
        );
        assert!(text.contains("+file1 EDITED 5\n"), "{text}");
        assert!(!text.contains("+file2 EDITED"), "{text}");
        assert_eq!(text.matches("\n# old ").count(), 3, "{text}");
    }

    #[test]
    fn paths_that_share_a_pair_are_charged_the_lines_for_every_rendering() {
        // Like R32 for bytes: five paths, one blob pair of 2 lines. A bound of
        // 5 shows two renderings (2, then 4). The others are skipped, marked
        // and counted as not shown. A cache hit costs what it prints.
        let s = shared_pair(5);
        let opts = Options {
            max_total_diff_lines: 5,
            ..Options::default()
        };
        let model = model_of(&s, &Options::default());
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 3, "{text}");
        assert_eq!(text.matches("symlink, plain diff\n").count(), 2, "{text}");
        assert_eq!(
            text.matches("symlink, plain diff skipped: the diff work budget is spent\n")
                .count(),
            3,
            "{text}"
        );
        assert_eq!(text.matches("\n# old ").count(), 3, "{text}");
    }

    #[test]
    fn a_bound_that_fits_every_rendering_shows_them_all() {
        let s = shared_pair(5);
        let opts = Options {
            max_total_diff_lines: 10,
            ..Options::default()
        };
        let model = model_of(&s, &Options::default());
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0, "{text}");
        assert_eq!(text.matches("-../old\n").count(), 5, "{text}");
    }

    /// `old.bin` becomes `new.bin` with the same bytes.
    fn binary_rename() -> Scenario {
        let mut repo = RepoBuilder::new();
        repo.write("old.bin", b"\x00\x01\x02 binary payload \x03\n");
        let base = repo.commit("base");
        repo.remove("old.bin");
        repo.write("new.bin", b"\x00\x01\x02 binary payload \x03\n");
        let head = repo.commit("head");
        Scenario { repo, base, head }
    }

    #[test]
    fn a_binary_rename_with_the_same_bytes_is_only_a_rename() {
        // m1: it used to say 'renamed (similarity 100%)' and then 'Binary files
        // differ'. The bytes are the same, so only the rename is printed.
        let s = binary_rename();
        let text = raw_of(&s, &Options::default());
        assert!(text.contains("# renamed (similarity 100%)\n"), "{text}");
        assert!(!text.contains("Binary files differ"), "{text}");
    }

    #[test]
    fn files_with_the_same_bytes_on_both_sides_are_marked_by_their_kind() {
        // R33: the model lists them, and raw says what each is.
        let s = review_testkit::eq_classes();
        let opts = Options {
            max_blob_bytes: 300,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0, "{text}");
        let chunk = |path: &str| -> String {
            let start = text.find(&format!("+++ b/{path}\n")).expect(path);
            let rest = &text[start..];
            let end = rest.find("\n--- ").map_or(rest.len(), |i| i + 1);
            rest[..end].to_owned()
        };
        // A binary with the same bytes: the rename or mode line only.
        assert!(chunk("bin_new.dat").contains("# renamed (similarity 100%)\n"));
        assert!(!text.contains("Binary files differ"), "{text}");
        assert!(chunk("mode_bin.dat").contains("# mode 100644 -> 100755\n"));
        // A pointer is marked, with an empty plain diff.
        assert!(
            chunk("ptr_new.dat").contains("# not analyzed: lfs_pointer, plain diff\n"),
            "{text}"
        );
        assert!(!chunk("ptr_new.dat").contains("@@"));
        // Non-UTF-8 text is a note.
        assert!(
            chunk("latin_new.txt").contains("# note: non_utf8\n"),
            "{text}"
        );
        // Over the cap: sizes, nothing read.
        let big = chunk("big_new.txt");
        assert!(big.contains("# not analyzed: too_large\n"), "{big}");
        assert!(big.contains("# new "), "{big}");
        // Plain text stays plain.
        assert!(chunk("text_new.txt").contains("# no line changes\n"));
        assert!(!chunk("text_new.txt").contains("# not analyzed"));
    }

    #[test]
    fn binary_files_differ_only_when_the_ids_differ() {
        // Whatever the model says, equal ids are equal bytes: a model that
        // lists such a file as binary does not make raw claim a difference.
        let s = binary_rename();
        let mut model = model_of(&s, &Options::default());
        model.not_analyzed.push(review_core::model::NotAnalyzed {
            file: 0,
            path: "new.bin".into(),
            path_bytes_hex: "6e65772e62696e".into(),
            reason: Reason::Binary,
        });
        let (text, _) = render_text(&s, &model, &Options::default());
        assert!(!text.contains("Binary files differ"), "{text}");
        assert!(text.contains("# renamed (similarity 100%)\n"), "{text}");
        // A real difference still says so.
        let modified = review_testkit::binary_modified();
        let model = model_of(&modified, &Options::default());
        let (text, _) = render_text(&modified, &model, &Options::default());
        assert!(text.contains("Binary files differ\n"), "{text}");
    }

    /// F5: the three parse reasons are notes (R59). Each file keeps its plain
    /// diff hunks, and the reason is a `# note:` line, not `# not analyzed:`.
    /// The budget is small, so that `parse_budget_exceeded` shows too (the
    /// command line has no option for it).
    #[test]
    fn the_parse_reasons_are_notes_and_the_files_keep_their_hunks() {
        let s = review_testkit::parse_reasons();
        let opts = Options {
            max_total_parse_bytes: 40_000,
            ..Options::default()
        };
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0, "{text}");
        let chunk = |path: &str| -> String {
            let start = text.find(&format!("+++ b/{path}\n")).expect(path);
            let rest = &text[start..];
            let end = rest.find("\n--- ").map_or(rest.len(), |i| i + 1);
            rest[..end].to_owned()
        };
        for (path, reason) in [
            ("src/bad.py", "parse_error"),
            ("src/bad.rs", "parse_error"),
            ("tools/extra.go", "unsupported_language"),
            ("Makefile", "unsupported_language"),
            ("src/hostile.py", "parse_budget_exceeded"),
            ("src/ok.py", "parse_budget_exceeded"),
        ] {
            let c = chunk(path);
            assert!(c.contains(&format!("# note: {reason}\n")), "{path}: {c}");
            assert!(c.contains("@@ "), "{path} keeps its hunks: {c}");
            assert!(!c.contains("# not analyzed"), "{path}: {c}");
        }
    }

    /// M3.1: `clause_budget_exceeded` is a note too. Each hostile Markdown file
    /// keeps its plain diff hunks and names its reason on a `# note:` line.
    #[test]
    fn the_clause_reasons_are_notes_and_the_files_keep_their_hunks() {
        let s = review_testkit::hostile_markdown();
        let opts = Options::default();
        let model = model_of(&s, &opts);
        let (text, missing) = render_text(&s, &model, &opts);
        assert_eq!(missing, 0);
        let chunk = |path: &str| -> String {
            let start = text.find(&format!("+++ b/{path}\n")).expect(path);
            let rest = &text[start..];
            let end = rest.find("\n--- ").map_or(rest.len(), |i| i + 1);
            rest[..end].to_owned()
        };
        for (path, reason) in [
            ("docs/adr/0200-too-large.md", "parse_budget_exceeded"),
            ("docs/adr/0201-table.md", "parse_budget_exceeded"),
            ("docs/adr/0202-paragraphs.md", "clause_budget_exceeded"),
        ] {
            let c = chunk(path);
            assert!(c.contains(&format!("# note: {reason}\n")), "{path}");
            assert!(c.contains("@@ "), "{path} keeps its hunks");
            assert!(!c.contains("# not analyzed"), "{path}");
        }
    }
}
