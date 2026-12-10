# protocol/

- `PROTOCOL.md` — the spec. Change it **before** code.
- `fixtures/<type>.json` — exactly one example per message type, file name = `type`.
  Rust (`host/crates/proto`) and Swift (`MosaicCoreTests/FixtureTests`) both decode every file
  and fail on missing or extra fixtures.
- `test-identity/` — public TLS test certificates and a fixture of Vibepollo's paired clients
  (ADR-0008); the fake host serves TLS with it. Nothing real trusts these keys.
- `scenarios/*.json` — timelines the fake host replays. Steps may only contain host→client
  messages (`window_opened`, `window_updated`, `window_closed`, `focus_changed`), with
  non-decreasing `at_ms`. Add a scenario for every tricky case you fix (popups, focus races,
  windows that move while a menu is open, ...). The fake host validates scenarios on load.

Checklist for a protocol change (the `protocol-keeper` subagent runs it):
spec updated → fixture added/changed → Rust type → Swift type → `ALL_TYPES`/`allTypes` lists →
changelog entry in `PROTOCOL.md` → version bump if breaking → `./tools/check.sh` green.
