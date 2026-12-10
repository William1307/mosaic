# Mosaic window-sync protocol — v2

The side channel between the **host agent** (Windows) and the **Mac client**.
Video, audio and input do NOT go here: they use the normal Moonlight/Apollo stream.
This channel only says *which windows exist, where they are on the canvas, and who has focus*.

## Transport

- **TLS 1.3** over TCP, default port **48100** (Apollo/Sunshine use 47984–48010). Nothing is sent
  before the handshake completes. Why and how: `docs/adr/0008-side-channel-tls-with-pairing-certs.md`.
  - **Host certificate:** the host presents Vibepollo's server certificate, which the client pinned when
    it paired. The client accepts only a leaf certificate byte-equal to that pinned one: no CA chain
    and no hostname check.
  - **Client certificate:** required. The client presents its Moonlight pairing certificate. The host
    accepts only a certificate byte-equal (DER) to the `cert` of an `enabled` entry in Vibepollo's paired
    clients. When the host was started for a session (`APOLLO_CLIENT_UUID` set), that entry must also be
    the one whose `uuid` is `APOLLO_CLIENT_UUID`. Any other certificate fails the handshake.
  - Development tools (fake host, client) may speak plain TCP with an explicit `--plain` flag, on
    loopback only. The real agent never does.
- **NDJSON**: one JSON object per line, UTF-8, terminated by `\n`. No line may contain a raw newline.
- Every message has a `"type"` field. Field names are `snake_case`.
- Unknown `type` values must be logged and ignored, never fatal (forward compatibility).
- Unknown fields must be ignored.

Why JSON and not protobuf: see `docs/adr/0001-ndjson-side-channel.md`.

## Session flow

```
client                         host
  | ---- hello ----------------> |
  | <--- hello ----------------- |   (host name, canvas size)
  | <--- window_opened × N ----- |   (initial snapshot)
  | <--- focus_changed --------- |
  | <--- snapshot_complete ----- |   (client now has full state)
  | <--- window_* / focus_* ---- |   (live updates, forever)
  | ---- focus_window ---------> |
  | ---- close_window ---------> |
```

The host sends its `hello` right after accepting the connection; it does not wait for
the client's. A client must still send `hello` first thing.

## Messages

All coordinates are **physical pixels on the host canvas** (the virtual display), origin top-left.

### Both directions

| type | fields | notes |
|---|---|---|
| `hello` | `protocol` (int), `role` (`"host"`/`"client"`), `name` (string), `canvas` (Size, host only, optional) | `protocol` must equal 2 |
| `error` | `message` (string) | informational; the sender may close afterwards |

### Host → client

| type | fields | notes |
|---|---|---|
| `window_opened` | `window` (Window) | a new top-level window appeared |
| `window_updated` | `window` (Window) | **full** new state, not a diff |
| `window_closed` | `id` (u64) | |
| `focus_changed` | `id` (u64 or `null`) | `null` = no tracked window has focus |
| `snapshot_complete` | — | end of the initial snapshot |

### Client → host

| type | fields | notes |
|---|---|---|
| `focus_window` | `id` (u64) | bring window to foreground; host answers with `focus_changed` if it worked |
| `close_window` | `id` (u64) | polite close (WM_CLOSE); app may refuse or show a dialog |

### Shared types

```
Size   = { "width": u32, "height": u32 }
Rect   = { "x": i32, "y": i32, "width": u32, "height": u32 }
Window = {
  "id": u64,            // HWND value; stable for the window's lifetime
  "pid": u32,
  "process": string,    // executable file name, e.g. "notepad.exe"
  "title": string,
  "rect": Rect,         // visible bounds (no drop shadow) on the canvas
  "kind": "normal" | "dialog" | "popup" | "tool",
  "owner": u64 | null   // owning window for dialogs/popups/menus
}
```

## Changing the protocol

1. Edit this file first.
2. Add/adjust a fixture in `fixtures/` (one file per message type, named `<type>.json`).
3. Update `host/crates/proto` and `mac-client/Sources/MosaicCore/Messages.swift`.
4. `./tools/check.sh` must pass on both sides: each side decodes every fixture.
5. Breaking change → bump `protocol` and note it in the changelog below.

## Changelog

- **v2** — TLS 1.3 with pairing certificates on both sides (Transport). Messages unchanged.
- **v1** — initial: hello, error, window_opened/updated/closed, focus_changed, snapshot_complete, focus_window, close_window.
