#!/usr/bin/env bash
# Draws the website's share images from cards.html. Needs bun and chromium.
# The other cards are ready for pages to come: add `shot <card> <file>` below.
set -euo pipefail
all=${1:+$(realpath "$1")}
cd "$(dirname "$0")"
out=$(cd ../../site/public && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp cards.html "$work"
cd "$work"
echo '{}' > package.json
bun add --silent @fontsource-variable/archivo@5 @fontsource-variable/inter@5

shot() {
  chromium --headless --no-sandbox --disable-gpu --allow-file-access-from-files --hide-scrollbars \
    --user-data-dir="$work/profile" --window-size=1200,630 --virtual-time-budget=3000 \
    --screenshot="${3:-$out}/$2.png" "file://$work/cards.html#$1"
}

if [ -n "$all" ]; then # ./render.sh <folder>: every card, to look at
  for card in poster soundboard faders noise halftone eq; do shot "$card" "$card" "$all"; done
else
  shot poster og-home
  shot halftone og-guide
fi
