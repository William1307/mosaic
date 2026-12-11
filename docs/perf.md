# Stream performance (M4)

Measured 2026-12-10 on the dev setup: Vibepollo on the Windows dev PC (wired LAN) → MacBook Pro
(3456x2234 Retina), `MosaicClient --stream … --size WxH`, HEVC, 60 fps requested, 30 Mbit/s cap.
Numbers come from the client's 5 s stats line: frames and bytes received, and Apollo's per-frame
`frameHostProcessingLatency` (capture → send on the host, which includes the NVENC encode).

Each session: about 20 s idle desktop, then 40 s with a maximized test window redrawing scrolling
colour bars and random blocks (a PowerShell WinForms timer, which reaches about 32 fps).

| Canvas | Mpx | Idle fps | Idle Mbit/s | Motion fps | Motion Mbit/s (avg / max) | Host capture→send (median, range) |
|---|---|---|---|---|---|---|
| 1920x1080 | 2.1 | 18.9 | 4.7 | 32.3 | 4.6 / 6.4 | 2.0 ms (2.0–3.0) |
| 2560x1600 | 4.1 | 18.5 | 3.7 | 32.2 | 4.2 / 6.3 | 3.4 ms (3.3–6.0) |
| 3456x2234 | 7.7 | 19.5 | 3.5 | 32.4 | 4.9 / 5.1 | 5.8 ms (5.5–10.4) |

## What it says

- **Host time grows with the pixel count**, about 0.75 ms per megapixel, and stays far below a
  16.7 ms frame even at the Mac's full resolution. The canvas size is not limited by encode time.
- **Bandwidth follows what changes, not the canvas size.** Apollo only sends frames when the screen
  changes, so the fps column is the content's rate, not 60. A mostly static desktop of windows costs
  a few Mbit/s at any size. An earlier session with only Notepad in front measured 0.6 Mbit/s at 3456x2234.
- No IDR requests (no lost frames) in any session.

## Window moves: rect vs video

`MosaicClient --stream … --probe-moves` (MosaicCore `MoveProbe`) logs, for each window move, how long
after the Mac applied the new rect the first decoded frame showing the window there arrived. Notepad
was jumped 12 times between two positions that don't overlap at 3456x2234; 11 moves were measured
(the first started from an overlapping position).

| | min | median | max |
|---|---|---|---|
| video after rect | 10.8 ms | 13.2 ms | 29.6 ms |

- The video always followed within 2 frame periods at 60 Hz (33.3 ms), and no other frame came in
  between ("0 stale frames"), so the next decoded frame after a rect change was always the one that showed it.
- The rect always came first (side channel ~1 ms, video ~6 ms on the host plus decode). Until that
  frame arrives, the Mac window has already moved and draws its new rect from the old frame: about one
  frame of wrong content per move. Since then, the Mac holds a moved window's rect until the next
  decoded frame (MosaicCore `RectGate`, applied anyway after 100 ms). That fixes it only while nothing
  else on screen changes (next section).

### RectGate with other content moving (2026-12-11)

A flat white 1174x787 WinForms window jumped every 1.5 s between two spots that don't overlap, in
front of Firefox playing a YouTube video (about 18 fps of stream). 4 sessions at 3456x2234, 24
measured moves. Moves onto the white YouTube page behind the second spot can't be measured: the probe
skips them.

| | min | median | max |
|---|---|---|---|
| video after rect | 20.3 ms | 24.7 ms | 30.4 ms |

- **5 of 24 moves had 1 stale frame** (0 of 11 on the static desktop above). The rect leaves the host
  about 1 ms after the move, while a frame captured just before it is still in flight (about 6 ms on
  the host, then network and decode). RectGate releases on that frame, so the Mac window shows its
  new rect from the old picture for one frame, about 55 ms at this frame rate.
- The rects themselves are on time: on the Mac they arrived at the same 1.5 s spacing as the host's
  moves, to within 10 ms (fake-client `--json`, timestamped).
- Fixed by ADR-0010: the gate now releases on the first frame that shows the window's own pixels at
  the new rect. Exact capture times would need a Vibepollo patch.

**After ADR-0010** (5 sessions: 4 of this test, 1 with an opaque backdrop window in front of the
video, which still had frames in flight; 82 measured moves, 38 of them with a frame in flight):
**0 moves released on a stale frame.** A temporary log of the gate's decisions in two of those
sessions (38 moves) agreed with the probe every time:
- With no frame in flight, the first frame matched (19 of 19), so the gate adds no delay.
- With one in flight, that frame didn't match and the next one did (19 of 19).
- The only `gate released … doesn't show the move yet` lines were a window's first placement after
  opening. That's a resize, which falls back to the second frame by design.
- Only jumps were sampled. The probe skips moves that overlap the old rect, so it can't measure a
  continuous drag or most resizes. Those use the same rect update path, so they should behave the same.

## Not measured

- **A hard-to-encode worst case.** The test pattern is mostly flat bars that the encoder predicts
  easily. A full-screen video or fast scrolling would cost more and may hit the 30 Mbit/s cap.
- **60 fps content.** The test window only reaches about 32 fps.
- **Mac decode and display time**, and end-to-end latency (input → photon). These belong to M5.
- Wi-Fi.
