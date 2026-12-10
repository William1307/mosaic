# ADR-0005: WinEvent hooks wake the poll loop; layout and move policy live in hostcore

- Status: accepted
- Date: 2026-12-10

## Context
M2 polled `EnumWindows` every 100 ms: up to 100 ms latency, and a snapshot even when nothing
changed. M3 needs < 30 ms from a Windows change to the Mac message, and an agent that packs
top-level windows on the canvas without fighting apps that position themselves.

`SetWinEventHook(WINEVENT_OUTOFCONTEXT)` delivers events on the thread that registered the
hook, and only while that thread pumps messages. Events are noisy: a drag fires
`EVENT_OBJECT_LOCATIONCHANGE` at frame rate, and child controls and carets fire too.

## Decision
- **Hooks only signal "something changed".** A dedicated agent thread (in `win.rs`) registers
  hooks for create/destroy/show/hide, location, name, cloak/uncloak, foreground and minimize,
  pumps messages, and sends an `Instant` down an `mpsc` channel for relevant events
  (`OBJID_WINDOW`/`CHILDID_SELF`, and only top-level windows for the noisy location/name events).
- **The poll thread stays the single place state is read.** It waits on that channel with the
  poll interval as timeout (default 1 s: the safety net), drains everything queued, takes one
  snapshot and diffs it with the existing `Tracker`. Bursts are coalesced into one snapshot.
  No per-event state reconstruction; the snapshot/diff code path is unchanged and keeps its tests.
- **Latency is measured** from the first event of a batch to the moment the resulting messages
  are queued for clients, and logged as a summary (count, median, max) every 10 s.
- **Layout is a pure function** in `hostcore::layout`: given the canvas and windows, keep every
  top-level window that fits and doesn't overlap one already placed; move the others to the
  first free spot, top-left first. Owned windows move by their root owner's offset.
- **The move policy is a pure, time-injected type** (`hostcore::arranger::Arranger`): place
  windows that have been stable longest first, don't move a window whose rect changed in the
  last `settle` (user drag, animation), at most one move per window per `min_interval`, and after
  `max_moves` within `fight_window` stop moving that window for `pause` (the app moves itself
  back). A window in continuous motion for over `max_motion` stops holding the others up and is
  left where it is. Moves use `SWP_ASYNCWINDOWPOS` (a hung app can't stall the poll loop), and
  maximized windows are refused. The poll thread applies the moves through `WindowSource::move_window`.
- Layout is **off by default** (`--layout`) while the canvas is still the user's real desktop.
  That canvas is the bounding box of all monitors, so free spots can straddle two of them or fall
  in a gap between them.
  It becomes the default once the agent runs against the Apollo virtual display (M4).

## Consequences
- The hook thread holds no state and needs no lock; a missed event costs at most one poll interval.
- Every snapshot costs an `EnumWindows` plus one `OpenProcess` per window. If latency
  measurements show that's too slow, cache process names by pid.
- Layout moves look exactly like user moves to the Mac client today. ADR-0004 (M6) must
  separate them before the Mac stops mirroring canvas positions.
- Time-based policy is tested with injected `Instant`s; only `SetWindowPos` itself needs Windows.

## Measured (2026-12-10, Windows 11 box over Wi-Fi/LAN)
- Agent log, hook callback → messages queued: median 0.4 ms, max 0.6 ms (19 window moves).
- From the Mac, `focus_window` → `focus_changed` round trip (a real foreground change, hook,
  snapshot, both network legs): median 10.1 ms, max 13.3 ms over 20 toggles. One-way change → Mac
  is below that, well under the 30 ms target. Repeat with `./tools/win.sh client --rtt 20`
  (alternates `focus_window` between two windows, times each until its `focus_changed`).

## Alternatives considered
- Rebuild state from individual events: lower cost per event, but a second source of truth
  that must agree with snapshots; drift bugs are worse than a 1–5 ms snapshot.
- Hooks in-context (DLL injected into every process): faster delivery, but needs a 32- and
  64-bit DLL and is fragile; out-of-context latency is already a few ms.
- Layout on the Mac side: the Mac doesn't know which windows Windows lets us move, and the
  canvas is the host's resource.
