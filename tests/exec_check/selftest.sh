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

# Every exec call counts, whatever its result: a failed attempt (`= -1 ENOENT`)
# is already an attempt to run something. Three call lines, so three.
expect_count one_with_pid_and_enoent 3 <<'LOG'
4242  execve("/usr/local/bin/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = -1 ENOENT (No such file or directory)
4242  execve("/usr/bin/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */) = -1 ENOENT (No such file or directory)
4242  execve("target/debug/review-tool", ["review-tool", "model"], 0x7ffd1 /* 20 vars */) = 0
4242  brk(NULL)                         = 0x55d0
4242  +++ exited with 0 +++
LOG

# The tool's own exec plus one failed attempt (for example `git` on a host
# without it, or a relative path named by the repository): two, so it fails.
expect_count own_exec_and_failed_attempt 2 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool", "model"], 0x7ffd1 /* 20 vars */) = 0
4242  execve("/usr/bin/git", ["git", "diff"], 0x7ffd1 /* 20 vars */) = -1 ENOENT (No such file or directory)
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

# A call strace split in two lines counts once: the unfinished line starts the
# call, and the resumed line is not a second call.
expect_count unfinished_and_resumed 1 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool"], 0x7ffd1 /* 20 vars */ <unfinished ...>
4243  getpid()                          = 4243
4242  <... execve resumed>)             = 0
LOG

# A split call that failed is still one attempt.
expect_count unfinished_and_resumed_failed 1 <<'LOG'
4242  execve("/usr/bin/git", ["git"], 0x7ffd1 /* 20 vars */ <unfinished ...>
4242  <... execve resumed>)             = -1 ENOENT (No such file or directory)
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

# A string that merely contains "execve(" is not an exec: not in the output of
# another call, and not in an argument of the one real exec.
expect_count mention_only 1 <<'LOG'
4242  execve("target/debug/review-tool", ["review-tool", "execve(x)"], 0x7ffd1 /* 20 vars */) = 0
4242  write(2, "tried execve(x) = 0\n", 20) = 20
4242  write(2, "\n4243  execve(", 15) = 15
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

# require_one_exec refuses a failed attempt next to the tool's own exec.
printf '1  execve("a", ["a"], 0x1 /* 1 var */) = 0\n1  execve("/usr/bin/git", ["git"], 0x1 /* 1 var */) = -1 ENOENT (No such file or directory)\n' > "$tmp/attempt.log"
if require_one_exec "$tmp/attempt.log" model >/dev/null 2>&1; then
  echo "selftest FAIL: a failed exec attempt was accepted" >&2
  fail=1
fi

# On a host that is not Linux, run.sh skips and says so: exit 0, and the
# message says the check was NOT VERIFIED. A fake `uname` makes this hold on
# every host, so the skip path is tested on Linux CI too.
mkdir "$tmp/bin"
printf '#!/bin/sh\necho Darwin\n' > "$tmp/bin/uname"
chmod +x "$tmp/bin/uname"
skip_out=$(PATH="$tmp/bin:$PATH" sh "$here/run.sh" 2>&1) || {
  echo "selftest FAIL: run.sh did not exit 0 on a non-Linux host: $skip_out" >&2
  fail=1
}
case "$skip_out" in
  *"NOT VERIFIED"*) ;;
  *)
    echo "selftest FAIL: the skip message does not say NOT VERIFIED: $skip_out" >&2
    fail=1
    ;;
esac

# On a Linux host where strace cannot trace (ptrace forbidden), run.sh fails
# with a message that says so, and before it builds anything. A fake `uname`
# says Linux and a fake `strace` that always fails stands in for the sandbox.
mkdir "$tmp/bin2"
printf '#!/bin/sh\necho Linux\n' > "$tmp/bin2/uname"
printf '#!/bin/sh\necho "strace: ptrace(PTRACE_TRACEME, ...): Operation not permitted" >&2\nexit 1\n' > "$tmp/bin2/strace"
chmod +x "$tmp/bin2/uname" "$tmp/bin2/strace"
if trace_out=$(PATH="$tmp/bin2:$PATH" sh "$here/run.sh" 2>&1); then
  echo "selftest FAIL: run.sh passed although strace cannot trace: $trace_out" >&2
  fail=1
fi
case "$trace_out" in
  *"strace cannot trace here"*) ;;
  *)
    echo "selftest FAIL: the message does not say strace cannot trace: $trace_out" >&2
    fail=1
    ;;
esac

# Signals. The traps that run.sh and this script share (`exec_check_traps`)
# must clean up and then exit with 128 plus the signal number. A trap that only
# cleans up lets the script carry on after Ctrl-C. A child shell sets the traps,
# signals itself, and would write `survived` if it ran on.
for sig in INT:130 TERM:143; do
  name=${sig%%:*}
  want=${sig##*:}
  mark="$tmp/signal-$name"
  mkdir "$mark"
  got=0
  sh -c '. "$1"; tmp=$(mktemp -d); echo "$tmp" > "$2/tmp"; exec_check_traps
         kill -"$3" $$; sleep 1; echo survived > "$2/survived"' \
    sh "$here/lib.sh" "$mark" "$name" >/dev/null 2>&1 || got=$?
  if [ "$got" != "$want" ]; then
    echo "selftest FAIL: $name: exit status $got, expected $want" >&2
    fail=1
  fi
  if [ -e "$mark/survived" ]; then
    echo "selftest FAIL: $name: the script ran on after the signal" >&2
    fail=1
  fi
  if [ ! -s "$mark/tmp" ] || [ -e "$(cat "$mark/tmp")" ]; then
    echo "selftest FAIL: $name: the temp dir was not removed" >&2
    fail=1
  fi
done

if [ "$fail" -ne 0 ]; then
  exit 1
fi
echo "exec-check selftest: ok"
