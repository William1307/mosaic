# mac-client/ — Swift package

```bash
swift build
swift test                                   # MosaicCore tests incl. protocol fixtures
swift run MosaicClient --host 127.0.0.1 --identity ../protocol/test-identity --dump-state /tmp/mosaic-state.json --exit-after 15
```

Typical loop without Windows: start `cargo run -p mosaic-fake-host -- --speed 2` in `host/`,
then run the client with `--dump-state`, then `../tools/snap.sh <name>` to capture
screenshot + state, and compare `canvasRect` with `macFrame` in the JSON. snap.sh also captures each
window and checks it shows its own canvas colours (`CROP` lines = wrong crop).

## Targets

- `MosaicCore` — Foundation only (no AppKit, no Network). Messages, `LineFramer`/`WireCodec`,
  `WindowRegistry` (state + changes), `CanvasMapping` (all coordinate math). **Put logic here and test it.**
- `MosaicClient` — the app. `HostConnection` (Network.framework), `WindowManager` (one NSWindow per
  remote window, reacts only to `WindowRegistry.Change`), `CropView` + `CanvasRenderer` (each window
  draws its rectangle of the shared canvas texture), `VideoDecoder` (VideoToolbox → Metal texture),
  `SyntheticVideo` (paints the fake host's windows and encodes them, so the video path runs without
  Apollo), `StateDump`.
- `MosaicStream` — talking to Apollo, no AppKit, tested: `ClientIdentity` (client cert, PKCS#12 →
  `SecIdentity`), `Apollo` (pair via moonlight-common-c's state machine, serverinfo, launch, cancel;
  HTTPS pinned to the cert from pairing), `StreamConnection` (moonlight video → `VideoFrame`).
  `CMosaicCrypto` makes the certificate with OpenSSL.
- `CMoonlight` — moonlight-common-c compiled from `vendor/` via the `Sources/CMoonlight/moonlight-common-c`
  symlink (ADR-0006). Needs `brew install openssl@3` and the nested submodules (`tools/bootstrap.sh`).

## Conventions

- Everything in `MosaicClient` runs on the main thread; classes touching AppKit are `@MainActor`.
- Swift 5 language mode (Package.swift). Don't switch to Swift 6 mode without an ADR.
- AppKit coordinates are bottom-left; flip before calling `CanvasMapping` (it uses top-left).
- `WindowManager` must not parse messages itself: new behaviour = new `WindowRegistry.Change` + test.
- Opening a remote window never steals focus; focus only follows `focus_changed` from the host.
- The app needs a real display: it can't run in CI. CI runs `swift build` and `swift test` only.
