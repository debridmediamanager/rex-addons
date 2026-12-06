#!/usr/bin/env bash
# End to end for the internet-archive addon's shows, against a real rex and live archive.org, with
# the addon from this tree (--bundled, so it needs no push): a person on 1.2.0 who picked Dragnet1951
# and a WWF Superstars broadcast has them as two films; the update makes them episodes in rex's TV
# library -- Dragnet (1951) in its eight seasons, the broadcast in WWF Superstars' 1987 season --
# and the films leave. Then wrestling picks join: another single broadcast, a season of S01E01
# files, a year of dated weekly shows with one broadcast in two parts, a month of Nitro and a named
# show of unnumbered files. The Plex API rex serves is read for each show's seasons and episodes,
# and an episode of Dragnet and one of the wrestling are played through rex's part path, decoded
# with FFmpeg.
#
#   REX_BIN=/path/to/rex REX_ADDONS_BIN=/path/to/rex-addons OLD_ADDON=/dir/of/1.2.0 tests/e2e-ia-shows.sh
#
# OLD_ADDON is the addon folder at 1.2.0 (git show 266e44c:addons/internet-archive/...). rex runs
# unclaimed on scratch ports with no state, no GDM, no plex.tv and no rex-direct. Needs ffprobe,
# ffmpeg and python3.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${REX_BIN:?Set REX_BIN to a rex binary}"
: "${REX_ADDONS_BIN:?Set REX_ADDONS_BIN to a rex-addons binary}"
: "${OLD_ADDON:?Set OLD_ADDON to the internet-archive addon folder at 1.2.0}"
ffprobe=${FFPROBE:-$(command -v ffprobe)}
ffmpeg=${FFMPEG:-$(command -v ffmpeg)}
rex_port=${REX_PORT:-32760}
host_port=${HOST_PORT:-32770}
work=$(mktemp -d)
pids=()
host_pid=
cleanup() {
    for pid in "${pids[@]}" $host_pid; do kill "$pid" 2>/dev/null || true; done
    wait 2>/dev/null || true
    if [ "${KEEP:-}" = 1 ]; then echo "kept $work"; else rm -rf "$work"; fi
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*" >&2
    for log in host rex; do echo "--- $log log" >&2; tail -40 "$work/$log.log" >&2 || true; done
    exit 1
}
token="e2e-$RANDOM$RANDOM"
rex="http://127.0.0.1:$rex_port"
api="http://127.0.0.1:$host_port/api"
export REX="$rex" TOKEN="$token" API="$api" FFMPEG="$ffmpeg" WORK="$work"

REX_DIRECT_URL=off REX_PLEXTV_URL=http://127.0.0.1:9 REX_TRANSCODER=off REX_ARTWORK_ANALYSIS=off \
    "$REX_BIN" --port "$rex_port" --catalog "$work/rex.db" --no-state --gdm off --token "$token" >"$work/rex.log" 2>&1 &
pids+=($!)
for _ in $(seq 60); do curl -fsS "$rex/identity" >/dev/null 2>&1 && break; sleep 1; done
curl -fsS "$rex/identity" >/dev/null || fail "rex did not start"

start_host() { # <bundled dir>
    "$REX_ADDONS_BIN" --listen "127.0.0.1:$host_port" --rex "$rex" --data "$work/data" --ffprobe "$ffprobe" --bundled "$1" >>"$work/host.log" 2>&1 &
    host_pid=$!
    for _ in $(seq 30); do curl -fsS "$api/status" >/dev/null 2>&1 && return; sleep 1; done
    fail "rex-addons did not start"
}
mkdir -p "$work/old" "$work/new" "$work/data/addons/internet-archive"
cp -r "$OLD_ADDON" "$work/old/internet-archive"
cp -r addons/internet-archive "$work/new/internet-archive"
cat >"$work/data/addons/internet-archive/config.json" <<'EOF'
{"count": 0, "picks": ["https://archive.org/details/Dragnet1951", "https://archive.org/details/superstars11087"]}
EOF

echo "== 1.2.0"
start_host "$work/old"
python3 tests/e2e-ia-shows.py synced 1.2.0 0 || fail "1.2.0 did not sync"
python3 tests/e2e-ia-shows.py films || fail "1.2.0 films"
kill "$host_pid"; wait "$host_pid" 2>/dev/null || true; host_pid=

echo "== update to this tree's version"
start_host "$work/new"
python3 tests/e2e-ia-shows.py synced "$(python3 -c 'import json; print(json.load(open("addons/internet-archive/manifest.json"))["version"])')" 0 || fail "the update did not sync"
python3 tests/e2e-ia-shows.py upgraded || fail "after the update"

echo "== wrestling picks"
python3 tests/e2e-ia-shows.py wrestle || fail "wrestling picks"
python3 tests/e2e-ia-shows.py play || fail "playback"
echo PASS
