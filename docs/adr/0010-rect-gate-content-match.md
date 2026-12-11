# ADR-0010: Release a moved window's rect on the first frame that shows it there

- Status: accepted
- Date: 2026-12-11

## Context
- **What RectGate does:** the Mac holds a moved window's new rect until the next decoded frame, then
  applies it (MosaicCore `RectGate`, after M4). The rect arrives about 1 ms after the move (side
  channel), and the video 20–30 ms after that (docs/perf.md).
- **Measured on the real stream (docs/perf.md, "RectGate with other content moving"):**
  - On a static desktop, 0 of 11 moves showed old pixels.
  - With a YouTube video playing behind the window, **5 of 24 moves showed 1 frame of old pixels**.
    A frame captured just before the move is still in flight when the rect arrives, and the gate
    releases on it. That is about 55 ms of the window's new rect drawn from the old picture.
  - The rects are on time, so the fix belongs on the Mac.
- **What the frames carry** (vendor-explorer on `vendor/vibepollo` 2.18.9 and `vendor/moonlight-common-c`):
  - Vibepollo stamps each frame with its composition time, read from QPC (`display_wgc.cpp:423`,
    `display_vram.cpp:2504`). The RTP timestamp is that time minus `video_epoch`, in 90 kHz units
    (`stream.cpp:2877`). On Windows it is first moved onto the game's present cadence
    (`refine_send_timestamp`, `stream.cpp:2874`).
  - `video_epoch` is `steady_clock::now()` when the video thread starts (`stream.cpp:2361`). It is a
    local variable. Nothing sends it, or any other host clock reading, to the client.
  - The client gets the raw value as `DECODE_UNIT.rtpTimestamp` (`RtpVideoQueue.c:159`).
    `frameHostProcessingLatency` is a duration (capture → send), not a time.
  - Control-stream pings carry no timestamp (`ControlStream.c:1610`).
- So comparing "frame captured at" with "window moved at" needs `video_epoch` from Vibepollo. That
  means a vendor patch, and then building and shipping our own Vibepollo instead of its signed
  installer (ADR-0007, ADR-0009).

## Decision
1. **RectGate releases a pure move (same size, new position) on the first decoded frame that shows
   the window at its new rect.** To tell, it compares a grid of points inside the window, inset from
   the edges and below the title bar. It reads them at the new rect in the candidate frame, and at
   the old rect in the last frame the window was drawn from. "Shows it" means most of the points
   match within a tolerance for encoder noise. The pixel reads are a few dozen per moving window
   per frame, on the CPU, like `MoveProbe` already does.
2. **Fallbacks, so a window never sticks:**
   - A resize, or a window whose own content changes while it moves (video, typing), may never
     match. It is released on the **second** frame after the rect, or after `maxWait` (100 ms),
     whichever comes first. Two frames cover one frame in flight at up to 60 fps, which is what we
     measured.
   - A window seen for the first time has no old picture: it is applied at once, as today.
3. **The matching logic lives in MosaicCore**, takes a pixel reader like `MoveProbe.Frame`, and is
   tested without Windows with synthetic frames:
   - an in-flight stale frame, then the moved one;
   - a page-coloured background, which is harmless (a false match looks the same as a true one);
   - a window whose content changes while it moves;
   - a resize.
4. **No protocol change, and no vendor patch.**
5. **Done when** the YouTube test in docs/perf.md, run again with `--probe-moves`, shows 0 moves
   released on a stale frame, and the static-desktop test still shows video within 2 frames.

## Consequences
- The glitch is fixed for the common case, moves of windows whose content is still, with no host
  change.
- A window with moving content can still show one stale frame on a move, as today. The fallback
  bounds the hold to two frames.
- **False matches are harmless by construction:** they happen only when the old picture already
  looks like the window at its new rect.
- The CPU reads lock the decoded pixel buffer once per frame while a move is pending, and not
  otherwise. Watch the decode thread in the perf numbers.
- **Mosaic M5 changes who moves windows.** When the user drags a Mac window, the Mac moves first and
  the host follows. This gate covers host-initiated moves (apps, Windows snapping, layout). M5 must
  decide how a Mac-side drag crops while the host catches up, and may reuse the matching.

## Alternatives considered
- **Host timestamps on rects plus a Vibepollo patch** that publishes `video_epoch` to the agent:
  exact, and it also works for animated windows. But it means a protocol change and building
  Vibepollo ourselves, which drops its signed installer. Revisit if content matching falls short.
- **Host timestamps, with `video_epoch` estimated on the Mac** from moves on an idle screen (the first
  frame after a move is caused by it): no patch, but the estimate is biased by up to a vsync and by
  the present-cadence refinement, so it can't separate a frame captured just before the move from
  one just after. That is exactly the case we need.
- **Always wait two frames:** simple, but it adds a frame of lag to every move on a static desktop,
  where today's gate is already right.
- **A time threshold** (ignore frames that arrive less than X ms after the rect): the pipeline latency
  varied from 11 to 30 ms in our measurements, so no X separates stale frames from fresh ones.
