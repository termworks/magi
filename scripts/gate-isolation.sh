#!/bin/sh
# Verifies zero Rust dependency edges between magi, casper, melchior, and balthasar.
set -eu

meta=$(cargo metadata --no-deps --format-version 1)

head_of() {
  case "$1" in
    magi-*) echo magi ;;
    casper) echo casper ;;
    melchior) echo melchior ;;
    balthasar|balthasar-*) echo balthasar ;;
    *) echo other ;;
  esac
}

fail=0
edges=$(printf '%s' "$meta" | jq -r '
  (.packages | map(.name) | map({(.): true}) | add) as $local
  | .packages[]
  | .name as $from
  | .dependencies[]
  | select($local[.name])
  | "\($from) \(.name)"
')

while IFS=' ' read -r from to; do
  [ -n "$from" ] || continue
  h_from=$(head_of "$from")
  h_to=$(head_of "$to")
  if [ "$h_from" != "$h_to" ]; then
    printf 'gate-isolation: cross-head dependency %s (%s) -> %s (%s)\n' "$from" "$h_from" "$to" "$h_to" >&2
    fail=1
  fi
done <<EOF
$edges
EOF

[ "$fail" -eq 0 ] || { echo "gate-isolation: failed" >&2; exit 1; }
echo "gate-isolation: ok"
