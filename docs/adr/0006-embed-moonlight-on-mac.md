# ADR-0006: How the Mac client embeds moonlight-common-c and decodes the canvas

- Status: accepted
- Date: 2026-12-10

## Context
M4 needs the Mac client to pair with Apollo, start one stream of the canvas, decode it once and let
every NSWindow draw its own rectangle of the frame. Findings (vendor-explorer, paths under `vendor/`):

- **moonlight-common-c** is plain C11 with no configure step: `src/*.c` (22 files), `enet/`,
  `nanors/rs.c` + `nanors/deps/obl/oblas_{common,lite}.c`, define `HAS_SOCKLEN_T` (`CMakeLists.txt:19-97`).
  It needs **expat** (in the macOS SDK) and a **crypto backend**: OpenSSL by default, or MbedTLS/PSA
  (`USE_MBEDTLS`, `CMakeLists.txt:8,53-64`). `PlatformCrypto.h` needs AES-GCM/CBC/ECB, SHA, PEM
  certificates and RSA sign/verify. macOS ships no OpenSSL headers. The nested `enet` and `nanors`
  submodules aren't checked out yet.
- It now has its **own pairing state machine** (`LiAllocatePairingContext` / `LiNextPairingStep`,
  `Limelight.h:1038-1117`, `Pairing.c`): it gives the HTTP requests to send and does the crypto
  through PltCrypto. The client still generates its certificate/key and does HTTPS with mTLS.
- Video arrives as **Annex B** `DECODE_UNIT`s; on IDR the H.264/HEVC parameter sets are separate
  buffers (`Limelight.h:123-206`). Audio callbacks can be NULL (`FakeCallbacks.c:59-102`).
  Host timing per frame: `frameHostProcessingLatency` (0.1 ms, capture→send on Apollo, `stream.cpp:1388`).
- **moonlight-ios** has no macOS target. Its decoder uses `AVSampleBufferDisplayLayer`
  (`VideoDecoderRenderer.m:27`), one layer per stream. Reusable: Annex B→length-prefixed conversion
  and format descriptions from parameter sets (`VideoDecoderRenderer.m:148-183, 410-499, 531-595`),
  and `mkcert.c` (OpenSSL self-signed cert + PKCS12). Its OpenSSL/FFmpeg libs aren't in the repo and
  have no macOS slice.
- **Apollo** creates a SudoVDA virtual display sized from `/launch?mode=WxHxFPS` when the client
  passes `virtualDisplay=1`, and captures that display (`nvhttp.cpp:416-462`, `process.cpp:291-327`).
  No size cap found in Apollo itself; NVENC H.264 tops out at 4096 wide, so a 4K+ canvas means HEVC.
  Pairing waits for a PIN typed in Apollo's web UI (`nvhttp.cpp:793`), or an OTP from `POST /api/otp`.
- Today the agent's canvas is the bounding box of the real monitors (4480x1440 on the dev box),
  not something Apollo can capture as one display.

## Decision
- **Build**: a SwiftPM C target `CMoonlight` in `mac-client/` compiles moonlight-common-c, enet and
  nanors straight from `vendor/` through symlinks under `Sources/CMoonlight/` (SwiftPM only takes
  sources inside the package; `vendor/` stays untouched). No CMake. Warnings stay on, `-Werror` off.
- **Crypto**: OpenSSL 3 from Homebrew (`openssl@3`), linked statically, installed by
  `tools/bootstrap.sh`. A self-contained build (vendored OpenSSL or MbedTLS) is deferred until we
  ship an app bundle (M7).
- **Pairing and launch**: use moonlight-common-c's pairing state machine, not a port of the Obj-C
  `PairManager`. Certificate/key/PKCS12 generation is `mkcert.c`, copied (GPL-3, credited) into a
  small C target. HTTP is `URLSession` with the client identity from `SecPKCS12Import` and the
  server certificate pinned after pairing; `/serverinfo` and `/launch` XML is parsed with `XMLParser`.
- **Decode**: one `VTDecompressionSession` (not `AVSampleBufferDisplayLayer`, which can't be shared
  by several windows) fed from the default queued `submitDecodeUnit` thread. It outputs
  IOSurface-backed BGRA pixel buffers, wrapped as one `MTLTexture` per frame through
  `CVMetalTextureCache`. Request HEVC and H.264; HEVC is required above 4096 px wide.
- **Render**: each window's content view is a `CAMetalLayer` view that draws one quad sampling
  `CanvasMapping.textureRect(of:canvas:)` from the latest texture. All windows share one device and
  command queue, and redraw when a new frame arrives.
- **Canvas**: the client launches with `mode=<Mac screen width>x<height in pixels>x<fps>&virtualDisplay=1`,
  so one canvas pixel is one Mac pixel. Vibepollo turns the physical monitors off for the session
  and moves every window onto the virtual display, so the agent's canvas (the virtual screen,
  re-read on every snapshot) becomes that display. The renderer uses the launch size, not the
  hello canvas, which was measured before the display existed. The protocol has no canvas update.
- **Pure logic goes in MosaicCore** with tests: Annex B → length-prefixed NAL conversion and
  parameter-set extraction, `/serverinfo` and `/launch` response parsing, launch URL building.
- **Testing without Windows**: a synthetic video source on the Mac encodes frames with
  `VTCompressionSession`, painting each fake-host window's rectangle in a colour derived from its id, and
  feeds them through the same decode and crop path. `snap.sh` then checks the pixel colour inside
  each Mac window.

## Consequences
- No CMake and no binary blobs in the repo. Bumping the moonlight-common-c submodule is the upgrade.
- Developers need Homebrew's `openssl@3`. Its static `libcrypto.a` is built for the machine's own
  macOS version (the linker warns), so builds only run on that macOS or newer until M7 replaces it.
- We depend on moonlight-common-c's newer C pairing path, which is less exercised than
  moonlight-ios's Obj-C one. `PairManager.m` stays the behavioural reference if pairing fails.
- Streaming the virtual display changes the Windows desktop for the session's duration: a new
  display appears, and windows must move onto it to be seen on the Mac.
- One decoder and one texture for any number of windows. Cost is per-pixel of the whole canvas,
  measured in `docs/perf.md`.

## Alternatives considered
- **MbedTLS as a vendored submodule** built in SwiftPM: self-contained, but about 100 more C files
  to build and no PKCS12 for `URLSession`. Revisit in M7.
- **Port moonlight-ios Obj-C pairing/HTTP**: proven, but drags UIKit bits and a second crypto path
  next to the C one.
- **CMake build to a static library + xcframework**: a second build system and a CMake dependency.
- **One `AVSampleBufferDisplayLayer` per window**: N decoders for one stream, or no cropping at all.
- **Stream a physical monitor instead of a virtual display**: no desktop changes, but the canvas
  spans two monitors, so most windows wouldn't be in the stream.
