# Mosaic

Mac app that shows individual Windows apps from a Windows host as native-looking Mac windows
(like Parallels Coherence), streamed Moonlight-style. Video/audio/input go through a
Vibepollo (an Apollo/Sunshine fork, ADR-0007) stream; this repo adds a **window-sync side channel** and a Mac client
that crops each window out of the stream.

Read `docs/ARCHITECTURE.md` once per session if you're touching more than one module.
Current milestone and its "done when" criteria: `docs/MILESTONES.md`.

## Layout

| Path | What | Language | Runs on |
|---|---|---|---|
| `protocol/` | Side-channel spec + fixtures + scenarios. **Source of truth.** | JSON | — |
| `host/` | Cargo workspace: `proto`, `hostcore`, `agent`, `fake-host`, `fake-client` | Rust | agent: Windows; rest: anywhere |
| `mac-client/` | Swift package: `MosaicCore` (pure, tested) + `MosaicClient` (AppKit app) | Swift | macOS 14+ |
| `vendor/` | Upstream submodules (Vibepollo, moonlight-common-c, moonlight-ios). **Read-only.** | C/C++/ObjC | — |
| `patches/` | Our changes to vendor code, as patch files | — | — |
| `tools/` | Scripts below | bash | macOS/Linux |
| `docs/adr/` | One file per design decision | — | — |

## Commands

```bash
./tools/check.sh                 # EVERYTHING that can run on this machine. Must pass before you say "done".
./tools/check.sh host            # Rust only: fmt, clippy, tests
./tools/check.sh mac             # Swift only: swift build + swift test (macOS)
./tools/check.sh wincheck        # type-check the Windows agent from the Mac (no Windows box needed)

cd host && cargo run -p mosaic-fake-host                 # scripted host on 127.0.0.1:48100
cd host && cargo run -p mosaic-fake-client -- --once     # print a host's current windows and exit
cd mac-client && swift run MosaicClient --identity ../protocol/test-identity --dump-state /tmp/mosaic-state.json

./tools/win.sh build|test|run|stop|logs|state   # do things on the Windows box over SSH
./tools/snap.sh NAME             # Mac screenshot + client state dump into .snapshots/NAME.*
```

## Rules

1. **Protocol changes go first and alone.** Change `protocol/PROTOCOL.md`, the fixture, the Rust
   type and the Swift type in one commit, nothing else in it. Both sides' tests decode every fixture.
2. **Never edit `vendor/`.** Change upstream code with a patch in `patches/` (see `patches/README.md`).
3. **Every behaviour gets a test that runs without Windows**, using `MemorySource`, the fake host,
   or a scenario in `protocol/scenarios/`. Win32-only code stays thin, inside `host/crates/agent/src/win.rs`.
4. **Win32 code**: a plain `cargo check` on the Mac skips `cfg(windows)`. `./tools/check.sh wincheck`
   type-checks it for the Windows target in seconds (no linking). Behaviour still needs
   `./tools/win.sh test` / `run`. Never claim Windows code *works* when it only compiled.
5. **The agent must run in the interactive desktop session.** Started straight from SSH it sees no
   windows. `./tools/win.sh run` starts it through the `MosaicAgent` scheduled task. Don't "fix" this.
6. Coordinates: canvas = host pixels, origin top-left, y down. AppKit = points, origin bottom-left.
   Conversions live in `MosaicCore/CanvasMapping.swift` only.
7. Big decision (new dependency, protocol shape, threading model) → write an ADR in `docs/adr/` first.
8. Commits: small, one concern, imperative subject. Don't push or open PRs unless asked.

## Subagents

- `vendor-explorer`: questions about Vibepollo/Moonlight source ("where does Vibepollo pick the capture display?").
  Use it instead of reading vendor code yourself; it returns file:line references.
- `protocol-keeper`: run after any change under `protocol/`, `host/crates/proto`, or `MosaicCore/Messages.swift`.
- `verifier`: run when you think a task is done. It checks the work against the milestone's
  "done when" list without having written it.
