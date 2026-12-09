#!/usr/bin/env bash
# Embed published asciinema recordings from scripts/demo/casts.tsv into README.md and book/src/README.md.
set -euo pipefail

cd "$(dirname "$0")/../.."
MAP="scripts/demo/casts.tsv"
[ -s "$MAP" ] || { echo "nothing published yet — run scripts/demo/publish.sh" >&2; exit 1; }

BEGIN='<!-- demo:begin -->'
END='<!-- demo:end -->'

id=$(awk '$1 == "magi" { print $2 }' "$MAP" | head -1)
[ -n "$id" ] || { echo "no 'magi' entry in $MAP" >&2; exit 1; }

block=$(printf '%s\n[![magi](https://asciinema.org/a/%s.svg)](https://asciinema.org/a/%s)\n%s' \
    "$BEGIN" "$id" "$id" "$END")

for doc in README.md book/src/README.md; do
    [ -f "$doc" ] || continue
    if grep -qF "$BEGIN" "$doc"; then
        awk -v begin="$BEGIN" -v end="$END" -v block="$block" '
            $0 == begin { print block; skip = 1; next }
            $0 == end   { skip = 0; next }
            !skip
        ' "$doc" > "$doc.tmp" && mv "$doc.tmp" "$doc"
        echo "$doc updated"
    fi
done
