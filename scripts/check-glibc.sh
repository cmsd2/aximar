#!/usr/bin/env bash
# Checks that Linux binaries run on a given glibc and start.
#
#   scripts/check-glibc.sh 2.34 target/x86_64-unknown-linux-gnu/release/aximar-mcp ...
#
# For each binary, reads the glibc symbol versions it imports with
# `objdump -T` and fails if any is newer than the first argument. Then runs
# the binary's `--help` and fails if it exits non-zero. The release workflow
# runs it on the Linux builds; see the tool-releases spec.
set -euo pipefail

if [ $# -lt 2 ]; then
  echo "usage: $0 <max-glibc-version> <binary>..." >&2
  exit 2
fi

max="$1"
shift
failed=0

for bin in "$@"; do
  name="$(basename "$bin")"
  versions="$(objdump -T "$bin" | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sed 's/^GLIBC_//' | sort -uV)"
  newest="$(printf '%s\n' "$versions" | tail -n 1)"
  too_new="$(printf '%s\n' "$versions" | while read -r v; do
    if [ "$(printf '%s\n%s\n' "$max" "$v" | sort -V | tail -n 1)" != "$max" ]; then
      echo "$v"
    fi
  done)"

  if [ -n "$too_new" ]; then
    echo "::error::$name needs glibc $newest, newer than $max"
    for v in $too_new; do
      objdump -T "$bin" | grep -E "GLIBC_$v\)?[[:space:]]" | awk '{ print "  " $NF " (GLIBC_'"$v"')" }'
    done
    failed=1
  else
    echo "$name: newest glibc symbol version is $newest (limit $max)"
  fi

  if "$bin" --help >/dev/null; then
    echo "$name: --help exits 0"
  else
    echo "::error::$name --help exited $?"
    failed=1
  fi
done

exit "$failed"
