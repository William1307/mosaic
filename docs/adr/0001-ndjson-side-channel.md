# ADR-0001: NDJSON over TCP for the side channel; std threads on the host

- Status: accepted
- Date: 2026-12-08

## Context
The side channel carries window metadata: a few messages per second, bursts of tens when apps
open. It must be easy to debug by hand and by agents, and implemented twice (Rust, Swift).

## Decision
Newline-delimited JSON over plain TCP on port 48100. Spec in `protocol/PROTOCOL.md`, one fixture
per message type decoded by both implementations. Host uses std threads (no async runtime).

## Consequences
- `nc host 48100` shows the protocol; fixtures are readable; no code generation step.
- Both sides hand-maintain types → fixtures + `protocol-keeper` subagent guard against drift.
- No auth or encryption in v1: LAN/Tailscale only. Must be revisited before any wider use.

## Alternatives considered
- Protobuf: schema-first and compact, but needs protoc + codegen in two toolchains; size doesn't matter here.
- Extending Sunshine's control stream: one connection fewer, but couples us to Apollo internals and to Moonlight's encryption layer early.
- tokio: fine, but more concepts for no benefit at this message rate.
