#!/usr/bin/env bash
# Render misc/demo.gif + book/src/demo.gif from /tmp/magi-demos/magi.cast and embed into README.md and book/src/README.md.
set -euo pipefail

cd "$(dirname "$0")/../.."
MAP="scripts/demo/casts.tsv"
CAST="${CAST_FILE:-/tmp/magi-demos/magi.cast}"
[ -s "$MAP" ] || { echo "nothing published yet — run scripts/demo/publish.sh" >&2; exit 1; }

if [ -f "$CAST" ]; then
    if command -v agg >/dev/null 2>&1; then
        agg --theme github-dark --font-size 15 --fps-cap 20 --last-frame-duration 3 "$CAST" misc/demo.gif
    elif command -v nix >/dev/null 2>&1; then
        nix run nixpkgs#asciinema-agg -- --theme github-dark --font-size 15 --fps-cap 20 --last-frame-duration 3 "$CAST" misc/demo.gif
    fi
    cp misc/demo.gif book/src/demo.gif
fi

BEGIN='<!-- demo:begin -->'
END='<!-- demo:end -->'

id=$(awk '$1 == "magi" { print $2 }' "$MAP" | head -1)
[ -n "$id" ] || { echo "no 'magi' entry in $MAP" >&2; exit 1; }

embed_into() {
    local doc="$1" img="$2"
    [ -f "$doc" ] || return 0
    local block
    block=$(printf '%s\n<p align="center">\n  <a href="https://asciinema.org/a/%s">\n    <img src="%s" alt="magi demo">\n  </a>\n</p>\n%s' \
        "$BEGIN" "$id" "$img" "$END")
    if grep -qF "$BEGIN" "$doc"; then
        awk -v begin="$BEGIN" -v end="$END" -v block="$block" '
            $0 == begin { print block; skip = 1; next }
            $0 == end   { skip = 0; next }
            !skip
        ' "$doc" > "$doc.tmp" && mv "$doc.tmp" "$doc"
        echo "$doc updated"
    fi
}

embed_into README.md misc/demo.gif
embed_into book/src/README.md demo.gif
