#!/bin/sh
# exec-check (I2): the tool must exec nothing but itself.
#
# Linux only. Builds `review-tool` and the `fixture` bin, builds the poisoned
# fixture in a temp dir, then runs `review-tool model`, `raw` and `check` on it
# under `strace -f -e trace=execve,execveat` and requires exactly one exec call
# per run (the tool's own), failed attempts included. On other systems it
# prints a "NOT VERIFIED" message and succeeds. On Linux a missing `strace` is
# a failure.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

os=$(uname -s)
if [ "$os" != Linux ]; then
  echo "exec-check: NOT VERIFIED on $os: the strace layer of the I2 proof runs only on Linux CI (needs Linux and strace); the positive-control and engine tests still ran"
  exit 0
fi
if ! command -v strace >/dev/null 2>&1; then
  echo "exec-check: strace is not installed. Install it (for example: apt-get install strace)." >&2
  exit 2
fi

root=$(cd "$here/../.." && pwd)
cd "$root"
cargo build --quiet -p review-cli -p review-testkit --bin review-tool --bin fixture
target="${CARGO_TARGET_DIR:-$root/target}/debug"
tool="$target/review-tool"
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
for cmd in model raw check; do
  log="$tmp/$cmd.strace"
  # The tool's exit status is strace's. Its output is not the point.
  if ! strace -f -e trace=execve,execveat -o "$log" \
      "$tool" "$cmd" --repo "$repo" --base "$base" --head "$head" >/dev/null; then
    echo "exec-check: $cmd: the tool failed under strace" >&2
    fail=1
    continue
  fi
  if ! require_one_exec "$log" "$cmd"; then
    fail=1
  fi
done

if [ -e "$tmp/fx/SENTINEL" ]; then
  echo "exec-check: the payload ran: $tmp/fx/SENTINEL exists" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "exec-check: ok (model, raw, check: one exec each, no sentinel)"
