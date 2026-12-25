#!/bin/sh
# Log parser for the exec check (I2). Sourced by run.sh and selftest.sh.
#
# `strace -f -e trace=execve,execveat -o LOG tool ...` writes one line per
# exec call. Under I2 the tool may exec nothing but itself, and an attempt that
# fails (`= -1 ENOENT`, for example `git` on a host without it, or a relative
# path named by a repository) is already a violation. So every call counts,
# whatever its result. The tool's own start adds no failed line: strace
# resolves a bare name itself, and `run.sh` passes an absolute path.
# A call that strace splits in two lines counts once, on the line that starts
# it (`<unfinished ...>`). The `<... execve resumed>` line is not a new call.

# count_execs LOG: print the number of execve and execveat calls.
count_execs() {
  # A line that starts a call: an optional pid prefix (`1234  ` or
  # `[pid  1234] `), then the call name. Anchored at the start, so a string
  # argument or written output that mentions "execve(" is not matched.
  n=$(grep -Ec '^([0-9]+[[:space:]]+|\[pid[[:space:]]+[0-9]+\][[:space:]]+)?(execve|execveat)\(' "$1" || true)
  echo "${n:-0}"
}

# require_one_exec LOG LABEL: succeed only if LOG holds exactly one exec.
# An empty or missing log fails too: strace must have written something.
require_one_exec() {
  if [ ! -s "$1" ]; then
    echo "exec-check: $2: the strace log is missing or empty: $1" >&2
    return 1
  fi
  got=$(count_execs "$1")
  if [ "$got" != 1 ]; then
    echo "exec-check: $2: expected exactly 1 exec (the tool itself), saw $got:" >&2
    grep -E '(execve|execveat)' "$1" >&2 || true
    return 1
  fi
  return 0
}

# exec_check_traps: call right after `tmp=$(mktemp -d)`. Removes "$tmp" however
# the script ends, and turns INT and TERM into an exit with the usual status
# (128 plus the signal number), which runs the EXIT trap. A trap that only
# cleaned up would let the script carry on after Ctrl-C.
exec_check_traps() {
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
}
