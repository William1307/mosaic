# Milestones

Each milestone is small enough for one focused agent session (or a few in parallel worktrees).
"Done when" items are what the `verifier` subagent checks. Don't start a milestone before the
previous one's list is all DONE, except where marked parallel.

## M0 — Scaffold ✅

- [x] Protocol v1 spec, fixtures, `basic` scenario
- [x] Rust: proto, hostcore (tracker, server, MemorySource), fake-host, fake-client, agent (polling)
- [x] Swift: MosaicCore (messages, framer, registry, mapping) + tests; MosaicClient placeholder app
- [x] tools/, CLAUDE.md files, subagents, CI

## M1 — Window sync works end-to-end with the fake host (Mac only) ✅

Done when:
- [x] `./tools/check.sh` passes on the Mac, including `swift test`
- [x] With `mosaic-fake-host --speed 2` running, `swift run MosaicClient --dump-state /tmp/mosaic-state.json`
      shows one placeholder window per scenario window, and they open/close in step with the scenario
- [x] `./tools/snap.sh m1` reports `problems=0` while the Save As dialog is open
- [x] The dialog (owner 1001) stays attached to Notepad when you drag Notepad on the Mac
- [x] Clicking a Mac window sends `focus_window`, and the fake host's resulting `focus_changed` doesn't bounce back (no loop in the logs)
- [x] The red close button sends `close_window` and the window disappears only after `window_closed`

## M2 — Real agent on Windows (parallel with M1) ✅

Done when:
- [x] `docs/windows-setup.md` completed once; `./tools/win.sh run` starts the agent; `./tools/win.sh logs` shows "listening"
- [x] `./tools/win.sh state` lists the real open windows (Notepad, Explorer, Settings…) with correct process names
- [x] No shell junk in the list: no taskbar, desktop, Start menu, invisible tool windows (add any found to the filter in `win.rs` with a comment)
- [x] Opening a right-click menu in Notepad shows a `Popup` with an owner (or document why Windows doesn't give one)
- [x] `--focus ID` from the Mac brings the window to the front on Windows; failures are logged, not silent
- [x] Scenario `protocol/scenarios/recorded-*.json` captured from a real session (write a small recorder in fake-client if useful)

## M3 — Event hooks and canvas layout ✅

Done when:
- [x] Polling replaced by `SetWinEventHook` (create/destroy/show/hide/location/name/foreground) with a slow poll as a safety net; ADR written
- [x] Latency from Windows change to Mac message < 30 ms (measured, logged)
- [x] Layout engine in `hostcore` (pure, tested): given window sizes and canvas size, place top-level windows so none overlap; owned windows stay near their owner
- [x] Agent moves windows on the canvas per layout (`SetWindowPos`), without fighting apps that move themselves (rate-limit, tests for the policy)

## M4 — Video: crop windows out of a real Apollo stream ✅

Done when:
- [x] ADR on how the Mac client embeds moonlight-common-c and moonlight-ios decode code
- [x] Client connects to Apollo, pairs, and decodes the canvas into a Metal texture (one decoder, one texture)
- [x] `PlaceholderView` replaced by a Metal view drawing `CanvasMapping.textureRect(of:canvas:)`
- [x] Each Mac window shows only its own app; dragging/resizing on Windows is reflected within 2 frames
  (measured on window moves: video 10.8–29.6 ms after the rect, docs/perf.md; resizes and continuous
  drags not sampled, same rect path; about one frame of stale pixels per move until rects are applied on
  the next decoded frame)
- [x] Measured: bandwidth and encode time at 3 canvas sizes, written to docs/perf.md

## M5 — Input and focus

Done when:
- [ ] Mouse in a Mac window → canvas coordinates via `CanvasMapping.canvasPoint` → Moonlight input packets; clamped to the window
- [ ] Keyboard goes to the host's foreground window, which always matches the Mac key window (test with two Notepads)
- [ ] Mac↔Windows key mapping with Cmd→Ctrl for common shortcuts; documented table
- [ ] Focus edge cases have scenarios: focus to a window that's closing, dialog stealing focus, app activation from Dock

## M6 — Popups, menus, dialogs

Done when:
- [ ] Context menus, dropdowns, tooltips and modal dialogs appear at the right place above the right window, with scenarios for each
- [ ] ADR-0004 decided (chrome + position ownership) and implemented

## M7 — macOS integration

Done when:
- [ ] Host sends installed apps (name, icon); new protocol messages + fixtures (protocol change, alone)
- [ ] Per-app stub `.app` bundles in `~/Applications/Mosaic/` launch the Windows app via the client
- [ ] Each Windows app appears separately in Dock / Cmd-Tab (investigate: one process per app vs. NSRunningApplication tricks; ADR)
