# ADR-0003: One full-canvas stream, cropped per window on the Mac

- Status: accepted
- Date: 2026-12-08

## Context
Each Windows window must appear as its own Mac window. Options: one video stream per window,
or one stream of the whole canvas that the client slices.

## Decision
One stream of the canvas; the agent keeps windows from overlapping on the canvas; the Mac decodes
once and each NSWindow samples its rectangle from the shared texture.

## Consequences
- Reuses Apollo/Moonlight unchanged: one session, one decoder, one encoder.
- Overlap on the canvas = one window's pixels showing inside another → the layout engine (M3) is required.
- Large canvas = more pixels to encode; static regions are cheap but resolution limits of the
  hardware encoder cap the canvas size. Measure in M4.

## Alternatives considered
- One stream per window (per-window capture with Windows.Graphics.Capture): exact pixels, no layout
  problem, but N encoders (consumer GPUs limit concurrent sessions), N decoders, and a deep Apollo fork.
