# host/ — Rust workspace

```bash
cargo test --workspace                       # all cross-platform tests (no Windows needed)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p mosaic-fake-host -- --speed 4   # replay protocol/scenarios/basic.json fast (TLS, protocol/test-identity)
cargo run -p mosaic-fake-client -- --once --identity ../protocol/test-identity   # snapshot of the fake host
cargo run -p mosaic-fake-client -- --host WINPC --json --for 5   # watch the real agent (uses the Mac's pairing identity)
# --plain on both fake tools: plain TCP on loopback, for debugging the wire
```

## Crates

- `proto` — wire types + NDJSON framing. Mirrors `protocol/PROTOCOL.md` exactly. Tests decode every fixture.
- `hostcore` — everything that isn't Win32: `Tracker` (snapshot diff → events), `server` (TCP, threads),
  `MemorySource` (in-memory windows), `tls` (rustls with the pairing certificates, ADR-0008), `log`. **Put new logic here** so it's testable on any OS.
- `agent` — `main.rs` + `win.rs` (`Win32Source`). Only Win32 calls live in `win.rs`.
  Window filtering rules are heuristics, documented at the top of `win.rs`.
- `fake-host` — plays a scenario through the real server/tracker. Same code path as the agent.
- `fake-client` — CLI client. Exit code 3 if the host sent an `error`.

## Conventions

- std threads, no async runtime (ADR-0001). One poll thread, one accept thread, two threads per client.
- No `unwrap()` on I/O or user input outside tests; `lock().unwrap()` on our own mutexes is fine.
- Log with `hlog!` (stderr + optional file). The agent has no console when run as a scheduled task.
- Testing Win32 code: `../tools/win.sh test` (runs `cargo test` on the Windows box), then
  `../tools/win.sh run` and `cargo run -p mosaic-fake-client -- --host $WIN_HOST --once` from the Mac.
