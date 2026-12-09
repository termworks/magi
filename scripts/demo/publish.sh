#!/usr/bin/env bash
# Upload recorded casts in /tmp/magi-demos to asciinema.org and record their ids in casts.tsv.
set -euo pipefail

cd "$(dirname "$0")/../.."
MAP="scripts/demo/casts.tsv"
CASTS="${CAST_DIR:-/tmp/magi-demos}"
[ -f "$MAP" ] || : > "$MAP"

targets=()
if [ $# -gt 0 ]; then
    for slug in "$@"; do targets+=("$CASTS/$slug.cast"); done
else
    while IFS= read -r c; do targets+=("$c"); done < <(find "$CASTS" -name '*.cast' | sort)
fi

for cast in "${targets[@]}"; do
    slug=$(basename "${cast%.cast}")
    [ -f "$cast" ] || { echo "no cast for $slug" >&2; continue; }

    existing=$(awk -v s="$slug" '$1 == s {print $2}' "$MAP")
    if [ -n "$existing" ] && [ ! "$cast" -nt "$MAP" ]; then
        echo "$slug already at https://asciinema.org/a/$existing"
        continue
    fi

    out=$(asciinema upload --server-url "${ASCIINEMA_SERVER_URL:-https://asciinema.org}" --title "$slug" "$cast" 2>&1 || true)
    url=$(printf '%s\n' "$out" | grep -oE 'https://asciinema\.org/a/[A-Za-z0-9]+' | head -1 || true)
    if [ -z "$url" ]; then
        echo "FAILED to upload $slug: $out" >&2
        continue
    fi
    id="${url##*/}"
    if [ -n "$existing" ]; then
        awk -v s="$slug" '$1 != s' "$MAP" > "$MAP.new" && mv "$MAP.new" "$MAP"
    fi
    printf '%s\t%s\n' "$slug" "$id" >> "$MAP"
    echo "$slug -> $url"
    sleep 2
done

sort -o "$MAP" -u "$MAP"
echo "--- $(wc -l < "$MAP") recordings in $MAP"
