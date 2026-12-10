# Architecture

## The idea in one paragraph

The Windows host renders every app onto one large **virtual display** (the *canvas*). Apollo
streams that canvas to the Mac like any Moonlight session. Separately, the **host agent** tells the
Mac where every window sits on the canvas. The **Mac client** decodes the stream once and gives
each Windows window its own `NSWindow`, which draws only its slice of the frame. Input from a Mac
window is translated back to canvas coordinates and injected through the normal stream.

```
 Windows host                                         Mac
┌───────────────────────────────────┐        ┌───────────────────────────────────────┐
│ apps ──► virtual display (SudoVDA)│        │                                       │
│              │ canvas             │ video  │  moonlight-common-c ─► VideoToolbox   │
│              ▼                    │ audio  │        │                    │ frame   │
│   Apollo: capture ► NVENC ► RTP ──┼───────►│        │ input              ▼         │
│              ▲ input injection ◄──┼────────┼────────┘          Metal texture        │
│                                   │        │                         │ crop/window │
│   mosaic-agent: EnumWindows/      │  NDJSON│  HostConnection ► WindowRegistry ►    │
│   WinEvent hooks ► Tracker ► TCP ─┼───────►│      WindowManager: one NSWindow each │
│        ▲ focus/close commands ◄───┼────────┼──────────────────────────────────────┘│
└───────────────────────────────────┘ :48100 └───────────────────────────────────────┘
```

## What we reuse, modify, or build

| Piece | Status | Where |
|---|---|---|
| Capture + hardware encode + RTP transport | **reuse** as-is | Vibepollo (vendor/vibepollo, ADR-0007) |
| Virtual display driver, clipboard sync | **reuse**, configure for a fixed large canvas | Apollo + SudoVDA |
| Input injection at absolute coordinates | **reuse** | Apollo |
| Moonlight protocol client library | **reuse** as-is | vendor/moonlight-common-c |
| Pairing (state machine and crypto) | **reuse** | vendor/moonlight-common-c (ADR-0006) |
| HEVC/H.264 decode into one Metal texture | **build**, moonlight-ios as reference | mac-client `VideoDecoder` (ADR-0006) |
| Opus/CoreAudio | **lift** from moonlight-ios (not done yet) | vendor/moonlight-ios |
| Mac→Windows key mapping tables | **copy + adapt** (Cmd↔Ctrl rules) | moonlight-qt |
| Window agent (track, filter, lay out, focus) | **build** | host/crates/agent, hostcore |
| Side-channel protocol | **build** | protocol/, host/crates/proto, MosaicCore |
| Per-window Metal crop compositor | **build** | mac-client (M4) |
| macOS integration (Dock stubs, Cmd-Tab, Mission Control) | **build** | mac-client (M7) |

## Ownership rules

- **Window state** is owned by the host. The Mac never invents windows; it mirrors `WindowRegistry`.
- **Focus** is owned by the host. The Mac asks (`focus_window`) and follows (`focus_changed`).
- **Closing** is owned by the host. The red button sends `close_window`; the NSWindow goes away only
  when `window_closed` arrives (the app may show "Save changes?" instead).
- **Position on the Mac**: open question, see ADR-0004. Currently mirrors the canvas.

## Key decisions

- ADR-0001: NDJSON over TCP for the side channel, std threads on the host.
- ADR-0002: build on Apollo, not plain Sunshine.
- ADR-0003: one full-canvas stream, cropped per window on the Mac (not one stream per window).
- ADR-0004 (proposed): window chrome and who owns Mac-side position.
- ADR-0005: WinEvent hooks wake the poll loop; layout and move policy live in hostcore.
- ADR-0006: build moonlight-common-c into the Mac client, decode the canvas once, crop it per window.
- ADR-0007: ship the host as one package on Vibepollo, which runs the agent; fork only when we must.

## Known hard problems (tracked in MILESTONES)

- Foreground-window restrictions on Windows (`SetForegroundWindow`) → M5.
- Menus, tooltips, dropdowns are separate top-level windows; must appear above their owner → M6.
- Canvas size vs encoder limits and bandwidth → layout packing in M3, measured in docs/perf.md.
- DPI: agent is per-monitor DPI aware; Mac uses backingScaleFactor; one canvas pixel = one Mac pixel by default.
