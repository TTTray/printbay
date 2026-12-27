#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Every suite at once, each in a private network so their ports cannot clash. Build first: cargo build
cd "$(dirname "$0")/.." || exit 1
T=$(mktemp -d); R=0
export PB_HEALTH_TICK=3600 # only the health suite wants these messages
one() { n=$1; shift; { unshare -cn --keep-caps sh -c 'ip link set lo up; exec "$@"' _ "$@" > "$T/$n" 2>&1; echo $? > "$T/$n.rc"; } & }
one e2e timeout 110 node tests/e2e.mjs
one shop timeout 110 node tests/shop.mjs shop
one bots timeout 110 node tests/shop.mjs bots
one safety timeout 110 node tests/safety.mjs
one attack timeout 110 node tests/attack.mjs
one mcp timeout 110 node tests/mcp.mjs
one folder timeout 110 node tests/folder.mjs
one health timeout 110 node tests/health.mjs
one ui timeout 110 node tests/ui.mjs
[ -n "$PW_ORCA" ] && one worker timeout 110 node tests/worker.mjs
cargo test -q > "$T/unit" 2>&1; echo $? > "$T/unit.rc"
wait
for f in "$T"/*.rc; do n=$(basename "$f" .rc); rc=$(cat "$f"); echo "== $n: $(grep -oE "[0-9]+/[0-9]+ passed|[0-9]+ passed; [0-9]+ failed" "$T/$n" | grep -v "^0 passed" | tr "\n" " ")"; [ "$rc" = 0 ] || { R=1; grep -vE '^ok ' "$T/$n" | cut -c1-600 | head -${LINES_MAX:-14}; }; done
rm -r "$T"; exit $R
