# ADR-0002: Build the host on Apollo, not plain Sunshine

- Status: accepted; the choice of Apollo is superseded by ADR-0007 (Vibepollo), the approach stands
- Date: 2026-12-08

## Context
We need a virtual display (the canvas) and clipboard sync. Sunshine needs a separately installed
virtual display driver and has no clipboard sync.

## Decision
Use Apollo (GPL-3 Sunshine fork) unmodified as long as possible. It ships SudoVDA, creates a
virtual display per client, and syncs the clipboard. Changes, when unavoidable, are patch files.

## Consequences
- GPL-3: Mosaic stays GPL-3 if we distribute anything that includes Apollo code.
- We follow a fork with a smaller community than Sunshine; keep patches tiny so rebasing is cheap.
- Canvas size must be fixed (not matched to the Mac screen); find out how via vendor-explorer in M4.

## Alternatives considered
- Plain Sunshine + a separate IDD driver: more moving parts, no clipboard.
- Writing our own capture/encode: months of work for no gain.
