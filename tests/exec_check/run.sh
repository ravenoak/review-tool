#!/bin/sh
# exec-check (I2): the tool must exec nothing but itself.
#
# Linux only. Builds `review-tool` and the `fixture` bin, builds the poisoned
# fixture in a temp dir, then runs `review-tool model`, `raw`, `check` and
# `check --rules <head>` on it, and `rvt model` (the short alias, the other
# binary), under `strace -f -e trace=execve,execveat` and requires exactly one
# exec call per run (the tool's own), failed attempts included. On other systems it
# prints a "NOT VERIFIED" message and succeeds. On Linux a missing `strace` is
# a failure, and so is a host where strace cannot trace (a sandbox that forbids
# ptrace): it is reported as such, before anything is built.
#
# The binaries are found under `${CARGO_TARGET_DIR:-<root>/target}/debug`. A
# build for another target triple (`--target`) lands in `<target>/<triple>/debug`
# and is not covered.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

os=$(uname -s)
if [ "$os" != Linux ]; then
  echo "exec-check: NOT VERIFIED on $os: the strace layer of the I2 proof runs only on Linux CI (needs Linux and strace)"
  exit 0
fi
if ! command -v strace >/dev/null 2>&1; then
  echo "exec-check: strace is not installed. Install it (for example: apt-get install strace)." >&2
  exit 2
fi

# Can strace trace here at all? Some sandboxes forbid ptrace, and then every
# run below would fail with a message that blames the tool. Probe with a
# program that is ours, so a failure can only be strace's.
probe_log=$(mktemp)
if ! strace -f -e trace=execve,execveat -o "$probe_log" /bin/sh -c : >/dev/null 2>&1; then
  rm -f "$probe_log"
  echo "exec-check: strace cannot trace here (ptrace may be forbidden). The I2 proof did not run." >&2
  exit 2
fi
rm -f "$probe_log"

root=$(cd "$here/../.." && pwd)
cd "$root"
cargo build --quiet -p review-cli -p review-testkit --bin review-tool --bin rvt --bin fixture
target="${CARGO_TARGET_DIR:-$root/target}/debug"
tool="$target/review-tool"
alias_tool="$target/rvt"
fixture="$target/fixture"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

out=$("$fixture" poisoned "$tmp/fx")
read -r base head _ <<EOT
$out
EOT
if [ -z "${base:-}" ] || [ -z "${head:-}" ]; then
  echo "exec-check: the fixture printed no base and head: $out" >&2
  exit 2
fi
repo="$tmp/fx/repo"

fail=0
# One run: a label for the log, the program, then its arguments.
run_one() {
  label=$1
  prog=$2
  shift 2
  log="$tmp/$label.strace"
  # The tool's exit status is strace's. Its output is not the point.
  if ! strace -f -e trace=execve,execveat -o "$log" "$prog" "$@" >/dev/null; then
    echo "exec-check: $label: the tool failed under strace" >&2
    fail=1
    return
  fi
  if ! require_one_exec "$log" "$label"; then
    fail=1
  fi
}

for cmd in model raw check; do
  run_one "$cmd" "$tool" "$cmd" --repo "$repo" --base "$base" --head "$head"
done
# Naming the rules revision reads another commit's config.
run_one check-rules "$tool" check --repo "$repo" --base "$base" --head "$head" --rules "$head"
# The short alias is a second binary with its own main.
run_one rvt-model "$alias_tool" model --repo "$repo" --base "$base" --head "$head"

if [ -e "$tmp/fx/SENTINEL" ]; then
  echo "exec-check: the payload ran: $tmp/fx/SENTINEL exists" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "exec-check: ok (model, raw, check, check --rules, rvt model: one exec each, no sentinel)"
