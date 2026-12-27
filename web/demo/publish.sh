#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the demo, tries it in Chrome, and puts it on GitHub Pages (branch gh-pages, which holds nothing else).
set -e
cd "$(dirname "$0")/.."
npx vite build -c vite.demo.ts
node demo/check.mjs
R=$(git remote get-url origin); N=$(git config user.name); E=$(git config user.email); V=$(git rev-parse --short HEAD); T=$(mktemp -d)
cp -r dist-demo/. "$T"; touch "$T/.nojekyll"; cp ../LICENSE "$T/LICENSE.txt"
cd "$T"; git init -q -b gh-pages; git add -A; git -c user.name="$N" -c user.email="$E" commit -q -m "Demo of Print Bay $V"
git push -q --force "$R" gh-pages; rm -rf "$T"; echo "Published. GitHub shows it in a minute or two."
