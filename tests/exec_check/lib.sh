#!/bin/sh
# Log parser for the exec check (I2). Sourced by run.sh and selftest.sh.
#
# `strace -f -e trace=execve,execveat -o LOG tool ...` writes one line per
# exec call. The tool's own exec is the only successful one. A failed exec
# (`= -1 ENOENT`, for example while a shell searches PATH) starts no program,
# so it is not counted. A call that strace splits in two lines is counted once,
# on the line that carries the result.

# count_execs LOG: print the number of successful execve and execveat calls.
count_execs() {
  # First form: a whole call line ending in `= 0`, with an optional pid
  # prefix (`1234  ` or `[pid  1234] `). It starts at the call name, so a
  # string argument that merely mentions "execve(" is not matched.
  # Second form: the end of a split call, `<... execve resumed>) = 0`.
  n=$(grep -Ec '^([0-9]+[[:space:]]+|\[pid[[:space:]]+[0-9]+\][[:space:]]+)?(execve|execveat)\(.*\)[[:space:]]+=[[:space:]]+0$|<\.\.\. (execve|execveat) resumed>.*\)[[:space:]]+=[[:space:]]+0$' "$1" || true)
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
