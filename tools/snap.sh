#!/usr/bin/env bash
# Capture what the Mac shows next to what the client believes, for visual checks by an agent.
#
#   ./tools/snap.sh NAME [STATE_JSON]
#
# Writes .snapshots/NAME.png (full screen) and .snapshots/NAME.json (copy of the client's
# --dump-state file, default /tmp/mosaic-state.json). Read both: every window in the JSON should
# have macVisible=true and a macFrame whose size is canvasRect / pixelsPerPoint, and (synthetic video)
# show the canvas colours of its own rectangle: also writes .snapshots/NAME-<id>.png per window.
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

# Crop check (synthetic video, or any canvas painted in SyntheticVideo.color): capture each Mac window
# on its own (works even when covered) and compare points inside it with the colour the canvas has
# there: the topmost window containing the point, in host order.
import colorsys, os, struct, subprocess
def colour(i):
    h = ((i % 10000) * 0.61803398875) % 1
    return [round(c * 255) for c in colorsys.hsv_to_rgb(h, 0.6, 0.7)]
def canvas_at(x, y):
    c = [0, 0, 0]
    for w in s["windows"]:
        r = w["canvasRect"]
        if r["x"] <= x < r["x"] + r["width"] and r["y"] <= y < r["y"] + r["height"]:
            c = colour(w["id"])
    return c
def bitmap(png):
    bmp = png[:-4] + ".bmp"
    subprocess.run(["sips", "-s", "format", "bmp", png, "--out", bmp], capture_output=True, check=True)
    d = open(bmp, "rb").read()
    os.remove(bmp)
    off, = struct.unpack_from("<I", d, 10)
    bw, bh, _, bpp = struct.unpack_from("<iiHH", d, 18)
    step = bpp // 8
    row = (bw * step + 3) // 4 * 4
    def px(x, y):
        yy = (abs(bh) - 1 - y) if bh > 0 else y
        i = off + yy * row + x * step
        return [d[i + 2], d[i + 1], d[i]]
    return bw, abs(bh), px
if os.uname().sysname == "Darwin":
    for w in s["windows"]:
        num, f, r = w.get("macWindowNumber"), w.get("macFrame"), w["canvasRect"]
        if num is None or f is None:
            continue
        png = sys.argv[1][:-5] + f"-{w['id']}.png"
        if subprocess.run(["screencapture", "-x", "-o", "-l", str(num), png], capture_output=True).returncode:
            print(f"  NOCAPT   {w['id']}: screencapture -l failed"); bad += 1; continue
        # -l on a window captures its whole owner/child group: find this window in the group's bounds.
        group, grew = {w["id"]}, True
        while grew:
            more = {o["id"] for o in s["windows"] if o.get("owner") in group or o["id"] in {x.get("owner") for x in s["windows"] if x["id"] in group}}
            grew = not more <= group
            group |= more
        frames = [o["macFrame"] for o in s["windows"] if o["id"] in group and o.get("macFrame")]
        gx, gtop = min(g[0] for g in frames), max(g[1] + g[3] for g in frames)
        iw, ih, px = bitmap(png)
        scale = iw / (max(g[0] + g[2] for g in frames) - gx)
        wx, wy, ww = (f[0] - gx) * scale, (gtop - f[1] - f[3]) * scale, f[2] * scale
        ch = r["height"] / ppp * scale
        top = wy + f[3] * scale - ch  # content top: below the title bar (none for borderless popups)
        for fx, fy in [(0.5, 0.5), (0.05, 0.6), (0.95, 0.6), (0.05, 0.95), (0.95, 0.95)]:  # edges catch small shifts
            got = px(min(int(wx + fx * ww), iw - 1), min(int(top + fy * ch), ih - 1))
            want = canvas_at(r["x"] + fx * r["width"], r["y"] + fy * r["height"])
            if max(abs(g - e) for g, e in zip(got, want)) > 24:
                print(f"  CROP     {w['id']} {w['title']!r} at ({fx},{fy}): got rgb{tuple(got)}, canvas has rgb{tuple(want)}"); bad += 1
                break
print(f"  {len(s['windows'])} windows, focus={s.get('focusedID')}, synced={s['synced']}, problems={bad}")
sys.exit(1 if bad else 0)
EOF
else
  echo "no state file at $STATE (run the client with --dump-state $STATE)"
fi
