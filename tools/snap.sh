#!/usr/bin/env bash
# Capture what the Mac shows next to what the client believes, for visual checks by an agent.
#
#   ./tools/snap.sh NAME [STATE_JSON]
#
# Writes .snapshots/NAME.png (full screen) and .snapshots/NAME.json (copy of the client's
# --dump-state file, default /tmp/mosaic-state.json). Read both: every window in the JSON should
# have macVisible=true and a macFrame whose size is canvasRect / pixelsPerPoint.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NAME="${1:?usage: snap.sh NAME [STATE_JSON]}"
STATE="${2:-/tmp/mosaic-state.json}"
OUT="$ROOT/.snapshots"
mkdir -p "$OUT"

if [[ "$(uname)" == "Darwin" ]]; then
  # -x: no sound. Needs Screen Recording permission for the terminal running this.
  screencapture -x "$OUT/$NAME.png"
  echo "screenshot: $OUT/$NAME.png"
else
  echo "not macOS: no screenshot"
fi

if [[ -f "$STATE" ]]; then
  cp "$STATE" "$OUT/$NAME.json"
  echo "state:      $OUT/$NAME.json"
  python3 - "$OUT/$NAME.json" <<'EOF'
import json, sys
s = json.load(open(sys.argv[1]))
ppp = s["pixelsPerPoint"]
bad = 0
for w in s["windows"]:
    r, f = w["canvasRect"], w.get("macFrame")  # nil fields are omitted from the dump
    if not w["macVisible"] or f is None:
        print(f"  MISSING  {w['id']} {w['title']!r}: not shown on the Mac"); bad += 1
        continue
    # Titled windows add a title bar to the frame height, so compare width only, and height >=.
    if abs(f[2] - r["width"] / ppp) > 1 or f[3] + 1 < r["height"] / ppp:
        print(f"  SIZE     {w['id']} {w['title']!r}: canvas {r['width']}x{r['height']} -> mac {f[2]:.0f}x{f[3]:.0f}"); bad += 1
print(f"  {len(s['windows'])} windows, focus={s.get('focusedID')}, synced={s['synced']}, problems={bad}")
sys.exit(1 if bad else 0)
EOF
else
  echo "no state file at $STATE (run the client with --dump-state $STATE)"
fi
