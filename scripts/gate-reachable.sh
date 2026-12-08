#!/bin/sh
# Gate 1 from PLAN.md: nothing merges unless the shipping path reaches it.
# Pi fails this on ~20,000 LOC; Tau on 1,202. Both shipped the dead code anyway.
set -eu
fail=0
for spec in "magi-cli magi- magi-testkit" "balthasar balthasar- none"; do
  set -- $spec
  bin=$1 prefix=$2 exempt=$3
  reachable=$(cargo tree -p "$bin" --prefix none --no-dedupe 2>/dev/null \
    | awk '{print $1}' | grep "^$prefix" | sort -u)
  members=$(cargo metadata --no-deps --format-version 1 2>/dev/null \
    | grep -o "\"name\":\"${prefix}[a-z-]*\"" | cut -d'"' -f4 | sort -u)
  for member in $members; do
    [ "$member" = "$exempt" ] && continue
    if ! echo "$reachable" | grep -qx "$member"; then
      echo "$member is not reachable from the $bin binary"
      fail=1
    fi
  done
done
exit $fail
