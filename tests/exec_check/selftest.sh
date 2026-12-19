#!/bin/sh
# Self-test of the exec-check log parser (lib.sh). It runs on every platform,
# on synthetic strace logs, so a parser that miscounts is caught on a Mac.
# The strace run itself is Linux only (run.sh).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

fail=0
# expect_count NAME EXPECTED  (the log is on stdin)
expect_count() {
  log="$tmp/$1.log"
  cat > "$log"
  got=$(count_execs "$log")
  if [ "$got" != "$2" ]; then
    echo "selftest FAIL: $1: counted $got, expected $2" >&2
    fail=1
  fi
}

# One exec, no -f: no pid prefix.
expect_count one_plain 1 <<'LOG'
execve("target/debug/review-tool", ["review-tool", "model"], 0x7ffd1 /* 20 vars */) = 0
brk(NULL)                               = 0x55d0
+++ exited with 0 +++
LOG

# One exec with -f: pid prefix, and the PATH search of strace's own child is
# not in the log. A failed exec (-1 ENOENT) is not an exec.
expect_count one_with_pid_and_enoent 1 <<'LOG'
4242  execve("/usr/local/bin/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = -1 ENOENT (No such file or directory)
4242  execve("/usr/bin/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = -1 ENOENT (No such file or directory)
4242  execve("target/debug/review-tool", ["review-tool", "model"], 0x7ffd1 /* 20 vars */) = 0
4242  brk(NULL)                         = 0x55d0
4242  +++ exited with 0 +++
LOG

# Two successful execs: the tool started a program.
expect_count two_execs 2 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool", "model"], 0x7ffd1 /* 20 vars */) = 0
4242  clone(child_stack=NULL, flags=CLONE_VM|CLONE_VFORK|SIGCHLD) = 4243
4243  execve("/bin/sh", ["sh", "-c", "payload.sh"], 0x7ffd1 /* 20 vars */) = 0
4243  +++ exited with 0 +++
4242  +++ exited with 0 +++
LOG

# Three, one of them through execveat.
expect_count three_with_execveat 3 <<'LOG'
1  execve("a", ["a"], 0x1 /* 1 var */) = 0
2  execveat(AT_FDCWD, "b", ["b"], 0x1 /* 1 var */, 0) = 0
3  execve("c", ["c"], 0x1 /* 1 var */) = 0
LOG

# A call strace split in two lines counts once, on the line that has the result.
expect_count unfinished_and_resumed 1 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */ <unfinished ...>
4243  getpid()                          = 4243
4242  <... execve resumed>)             = 0
LOG

# `[pid N]` prefix, as printed to the terminal with -f.
expect_count bracket_pid 1 <<'LOG'
[pid  4242] execve("target/debug/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = 0
LOG

# No exec at all.
expect_count none 0 <<'LOG'
brk(NULL)                               = 0x55d0
+++ exited with 0 +++
LOG

# A string that merely contains "execve(" is not an exec.
expect_count mention_only 1 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = 0
4242  write(2, "tried execve(x) = 0\n", 20) = 20
LOG

# require_one_exec: exit status and message.
printf '1  execve("a", ["a"], 0x1 /* 1 var */) = 0\n' > "$tmp/ok.log"
if ! require_one_exec "$tmp/ok.log" model >/dev/null 2>&1; then
  echo "selftest FAIL: one exec was refused" >&2
  fail=1
fi
printf '1  execve("a", ["a"], 0x1 /* 1 var */) = 0\n2  execve("b", ["b"], 0x1 /* 1 var */) = 0\n' > "$tmp/two.log"
if require_one_exec "$tmp/two.log" model >/dev/null 2>&1; then
  echo "selftest FAIL: two execs were accepted" >&2
  fail=1
fi
: > "$tmp/empty.log"
if require_one_exec "$tmp/empty.log" model >/dev/null 2>&1; then
  echo "selftest FAIL: an empty log was accepted" >&2
  fail=1
fi
if require_one_exec "$tmp/missing.log" model >/dev/null 2>&1; then
  echo "selftest FAIL: a missing log was accepted" >&2
  fail=1
fi

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "exec-check selftest: ok"
