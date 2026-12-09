# ADR-0004: Window chrome and who owns the Mac-side position

- Status: proposed (decide in M6)
- Date: 2026-12-08

## Context
Windows apps draw their own title bars. If the Mac window also has a native title bar, users see two.
If we hide the native one, dragging happens on the Windows title bar, which moves the window on the
canvas, which (if we mirror) moves the Mac window. But the layout engine (M3) also moves windows on
the canvas, and those moves must NOT move the Mac window.

## Current behaviour (placeholder, M1/M2)
Native titled NSWindows; the Mac frame mirrors the canvas rect on every update.

## Options to evaluate
1. Native Mac chrome, crop the Windows title bar out (needs the client-area rect from the agent).
2. Borderless Mac windows showing Windows chrome; the agent reports user-initiated moves
   (drag loop detection via EVENT_SYSTEM_MOVESIZESTART/END) separately from layout moves; only
   user moves shift the Mac window.
3. Hybrid per app.

Decide with real apps in M6. Whatever we choose, the rule lives in MosaicCore with tests.
