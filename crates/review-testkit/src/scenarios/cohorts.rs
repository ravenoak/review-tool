//! Scenario for cohorts (M1.6, R88 to R90). Builders only: the tests that use
//! it live in `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// A small Rust crate with one change of each shape that decides a cohort.
/// Every function name is used once, so a call by a bare name is `approximate`.
///
/// * `src/ledger.rs`: `ledger_total` changes in two places, so two hunks define
///   one symbol and share a cohort.
/// * `src/sites/s0.rs` to `s3.rs`: the same line changes in four files, so the
///   four hunks are one edit group (`same_edit_as`) and share a cohort.
/// * `src/money.rs` and `src/stamp.rs`: `stamp_label` calls `format_cents`, and
///   both change. The use is `approximate`, so the cohort of `format_cents`
///   comes before the cohort of `stamp_label`, although the hunk of `stamp_label`
///   has the smaller id (the word `all` was picked for that: an order by id
///   alone would put it first). `src/report.rs` does not change
///   and calls `format_cents` too: that use is from an affected symbol and
///   orders nothing.
/// * `src/ping.rs` and `src/pong.rs`: `ping_relay` and `pong_relay` call each
///   other and both change, so their two hunks are one cohort.
/// * `src/probe.rs` and `src/unit.rs`: `probe_run` calls `calibrate_unit` as a
///   method (`dev.calibrate_unit()`). That use is `inferred`: it neither joins
///   nor orders, so the two hunks are two cohorts.
/// * `notes/plan.txt`: one changed line that nothing relates to.
pub fn cohorts() -> Scenario {
    let mut repo = RepoBuilder::new();
    let ledger = |a: &str, b: &str| -> String {
        format!(
            "pub fn ledger_total(rows: &[u32]) -> u32 {{\n    let mut sum = {a};\n    let mut seen = 0;\n    for row in rows {{\n        sum += row;\n        seen += 1;\n    }}\n    if seen == 0 {{\n        return {b};\n    }}\n    sum\n}}\n"
        )
    };
    let site =
        |n: usize, call: &str| -> String { format!("pub fn site_{n}() {{\n    {call}\n}}\n") };
    let money = |d: &str| -> String {
        format!(
            "pub fn format_cents(cents: u32) -> String {{\n    let whole = cents / {d};\n    format!(\"{{whole}}\")\n}}\n"
        )
    };
    let stamp = |p: &str| -> String {
        format!(
            "pub fn stamp_label(cents: u32) -> String {{\n    let prefix = \"{p}\";\n    let amount = format_cents(cents);\n    format!(\"{{prefix}}: {{amount}}\")\n}}\n"
        )
    };
    let ping = |k: u8| -> String {
        format!(
            "pub fn ping_relay(n: u32) -> u32 {{\n    let next = n.saturating_sub({k});\n    pong_relay(next)\n}}\n"
        )
    };
    let pong = |k: u8| -> String {
        format!(
            "pub fn pong_relay(n: u32) -> u32 {{\n    let next = n / {k};\n    ping_relay(next)\n}}\n"
        )
    };
    let probe = |m: u8| -> String {
        format!(
            "pub fn probe_run(dev: &Device) -> u32 {{\n    let mark = {m};\n    dev.calibrate_unit() + mark\n}}\n"
        )
    };
    let unit = |b: u8| -> String {
        format!("pub fn calibrate_unit() -> u32 {{\n    let base = {b};\n    base\n}}\n")
    };
    let plan = |l: &str| -> String { format!("plan\n\nfirst: gather\nsecond: {l}\nthird: ship\n") };
    let old_call = "note(\"start\");";
    let new_call = "note_with(Level::Info, \"start\");";

    repo.write("src/ledger.rs", ledger("0", "0").as_bytes());
    for n in 0..4 {
        repo.write(format!("src/sites/s{n}.rs"), site(n, old_call).as_bytes());
    }
    repo.write("src/money.rs", money("100").as_bytes());
    repo.write("src/stamp.rs", stamp("total").as_bytes());
    repo.write(
        "src/report.rs",
        b"pub fn report_line(cents: u32) -> String {\n    format_cents(cents)\n}\n",
    );
    repo.write("src/ping.rs", ping(1).as_bytes());
    repo.write("src/pong.rs", pong(2).as_bytes());
    repo.write("src/probe.rs", probe(1).as_bytes());
    repo.write("src/unit.rs", unit(7).as_bytes());
    repo.write("notes/plan.txt", plan("measure").as_bytes());
    let base = repo.commit("base");

    repo.write("src/ledger.rs", ledger("10", "1").as_bytes());
    for n in 0..4 {
        repo.write(format!("src/sites/s{n}.rs"), site(n, new_call).as_bytes());
    }
    repo.write("src/money.rs", money("1000").as_bytes());
    repo.write("src/stamp.rs", stamp("all").as_bytes());
    repo.write("src/ping.rs", ping(2).as_bytes());
    repo.write("src/pong.rs", pong(3).as_bytes());
    repo.write("src/probe.rs", probe(2).as_bytes());
    repo.write("src/unit.rs", unit(8).as_bytes());
    repo.write("notes/plan.txt", plan("review").as_bytes());
    let head = repo.commit("head");
    Scenario { repo, base, head }
}
