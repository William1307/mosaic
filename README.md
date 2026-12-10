# Mosaic

Windows apps on your Mac, one native window each, streamed at game-streaming quality.
Think Parallels Coherence, but the apps run on a real Windows PC (with its GPU) and are streamed
Moonlight-style through [Apollo](https://github.com/ClassicOldSong/Apollo).

> Status: scaffold (M0). Window sync works against a scripted fake host; no video yet.
> See `docs/MILESTONES.md`.

## Quick start (Mac)

```bash
./tools/bootstrap.sh        # git init, submodules, toolchains, tools/win.env
./tools/check.sh            # everything that can run here

# Terminal 1: a scripted "Windows" host
cd host && cargo run -p mosaic-fake-host -- --speed 2
# Terminal 2: the Mac client (windows follow the script, showing synthetic video)
cd mac-client && swift run MosaicClient --dump-state /tmp/mosaic-state.json
```

Windows side: `docs/windows-setup.md`, then `./tools/win.sh run` and `./tools/win.sh state`.

## Layout

`protocol/` spec + fixtures · `host/` Rust (agent, fake host/client) · `mac-client/` Swift ·
`vendor/` upstream submodules (read-only) · `patches/` · `tools/` · `docs/` (architecture, milestones, ADRs)

Working with coding agents: start with `CLAUDE.md`.

## License

GPL-3.0-or-later (Apollo and Moonlight are GPL-3).
