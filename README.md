<p align="center">
  <img src="docs/logo.svg" width="128" height="128" alt="Mosaic logo: a grid of tiles, one lifted out as a Mac window">
</p>

<h1 align="center">Mosaic</h1>

<p align="center">
  Windows apps on your Mac, each in its own native window, streamed from a real Windows PC.
</p>

<p align="center">
  <a href="https://github.com/William1307/mosaic/actions/workflows/ci.yml"><img src="https://github.com/William1307/mosaic/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="License: GPL-3.0"></a>
</p>

Mosaic is like Parallels Coherence, but the apps run on a real Windows PC with its own GPU, and their
pixels arrive through a low-latency game stream ([Apollo](https://github.com/ClassicOldSong/Apollo) /
[Moonlight](https://moonlight-stream.org)) instead of from a VM. Each Windows window gets its own Mac
window: it moves, stacks, focuses and closes like a Mac app.

> **Status:** early. Window sync and video work end to end (milestones M0–M4). Input and focus (M5),
> popups and menus (M6) and macOS integration (M7) are next. See [docs/MILESTONES.md](docs/MILESTONES.md).

## How it works

```
 Windows PC                                     Mac
┌────────────────────────────────┐        ┌──────────────────────────────────────┐
│ apps ─► virtual display        │ video  │ moonlight-common-c ─► VideoToolbox   │
│         (the "canvas")         │ (HEVC) │                          │           │
│ Apollo: capture ► NVENC ► RTP ─┼───────►│              one Metal texture       │
│                                │        │                          │ crop      │
│ mosaic-agent: window list,     │ NDJSON │ HostConnection ─► one NSWindow per   │
│ positions, focus ──────────────┼───────►│                   Windows window     │
└────────────────────────────────┘ :48100 └──────────────────────────────────────┘
```

1. **Apollo** creates a virtual display the size of your Mac screen and streams it. During a session
   it is the only display, so every window is on it.
2. **mosaic-agent** (Rust, on Windows) tracks every top-level window and sends where each one is, plus
   focus changes, over a small side channel: [protocol/PROTOCOL.md](protocol/PROTOCOL.md).
3. **MosaicClient** (Swift, on the Mac) decodes the stream once, and each Mac window draws only its own
   window's rectangle of the frame. One canvas pixel is one Mac pixel.

More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); the decisions behind it are in [docs/adr/](docs/adr/).

## Requirements

| | |
|---|---|
| **Mac** | macOS 14+, Swift 5.10+ toolchain (Xcode or Command Line Tools), Homebrew `openssl@3` |
| **Windows** | Windows 10/11 x64 with a GPU encoder. The [installer](#install) brings Vibepollo; Rust only to build the agent yourself |

## Install

**On the Windows PC**, run `MosaicHostSetup-<version>.exe` (one UAC prompt). There is no release yet:
take it from the "MosaicHostSetup" artifact of a [CI run](https://github.com/William1307/mosaic/actions/workflows/ci.yml),
or build it on Windows with Inno Setup 6: `pwsh installer/build.ps1` (output in `installer/out/`).
It installs:

- [Vibepollo](https://github.com/Nonary/Vibepollo) 2.18.9, the streaming server, if that version isn't
  there yet. A newer Vibepollo gets replaced by 2.18.9.
- `mosaic-agent.exe` in `C:\Program Files\Mosaic`.
- A "Mosaic" app in Vibepollo that starts and stops the agent with each session. Your other Vibepollo
  apps are kept.
- A firewall rule for the agent (TCP 48100, private networks only).

Unattended: `MosaicHostSetup-<version>.exe /VERYSILENT /SUPPRESSMSGBOXES /LOG=setup.log`. Uninstall
from Settings > Apps ("Mosaic Host"): it removes the agent, its app and its firewall rule, and keeps
Vibepollo. The installer isn't signed yet, so SmartScreen warns on first run.

**On the Mac** (no app bundle yet; build from source, see [Requirements](#requirements)):

```bash
cd mac-client
swift run MosaicClient --pair WINPC                    # type the printed PIN in Vibepollo's web UI
swift run MosaicClient --host WINPC --stream WINPC
```

In Vibepollo's web UI (`https://WINPC:47990`), Client Management, give the Mac the "Launch" permission,
or starting a session fails with 403.

## Quick start

Try it on the Mac alone, with a scripted fake host and synthetic video:

```bash
./tools/bootstrap.sh                                   # submodules, toolchains, openssl@3
cd host && cargo run -p mosaic-fake-host -- --speed 2  # terminal 1: a scripted "Windows"
cd mac-client && swift run MosaicClient --identity ../protocol/test-identity  # terminal 2: windows follow the script
```

With a Windows PC ([docs/windows-setup.md](docs/windows-setup.md) once, then `./tools/win.sh run`
starts the agent):

```bash
cd mac-client
swift run MosaicClient --pair WINPC                    # type the printed PIN in Apollo's web UI
swift run MosaicClient --host WINPC --stream WINPC --app Desktop  # the agent is already running; Ctrl-C ends the session
```

`--size WxH` picks another canvas size, and `--probe-moves` logs how far window moves and video are
apart. `swift run MosaicClient --help` lists every option.

## Performance

On a wired LAN at 3456x2234 (a 14" MacBook Pro screen): about 6 ms from capture to send on the host,
0.6–5 Mbit/s for ordinary desktop work (Apollo only sends frames when something changes), and window moves show up within 2 frames.
Details and method: [docs/perf.md](docs/perf.md).

## Repository

| Path | What |
|---|---|
| [`protocol/`](protocol/) | Side-channel spec, fixtures and replayable scenarios: the source of truth |
| [`host/`](host/) | Rust workspace: `proto`, `hostcore` (testable logic), `agent` (Win32), `fake-host`, `fake-client` |
| [`mac-client/`](mac-client/) | Swift package: `MosaicCore` (pure, tested), `MosaicStream` (Apollo), `MosaicClient` (the app) |
| [`vendor/`](vendor/) | Upstream submodules (Vibepollo, moonlight-common-c, moonlight-ios), never edited |
| [`patches/`](patches/) | Changes to vendor code, as patch files |
| [`tools/`](tools/) | `check.sh` (all checks), `win.sh` (drive the Windows PC over SSH), `snap.sh` (screenshots + state) |
| [`docs/`](docs/) | Architecture, milestones, ADRs, Windows setup, performance |

## Development

`./tools/check.sh` runs everything that can run on your machine: Rust format, lint and tests,
a type-check of the Windows agent, and Swift build and tests. CI runs the same on Linux, Windows and
macOS. Every behaviour has a test that runs without Windows, using the fake host or a scenario.

Working with a coding agent? Start with [CLAUDE.md](CLAUDE.md).

## License

GPL-3.0-or-later, like Apollo and Moonlight, which Mosaic builds on.
