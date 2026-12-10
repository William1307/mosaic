# ADR-0007: Ship the host as one package built on Vibepollo, fork only when we must

- Status: accepted
- Date: 2026-12-10

## Context
- End users must install two things today: Apollo (the streamer) and mosaic-agent (the window list),
  and the agent is started by a scheduled task so it lands in the interactive session (rule 5).
- Apollo is stalling: last release v0.4.6 (2025-07-13), last push 2026-05-21. **Vibepollo**
  (`Nonary/Vibepollo`, a GPL-3 fork of Apollo) is active: release 2.18.9 on 2026-11-19, pushed daily.
  The dev PC already runs it (service `ApolloService`, `C:\Program Files\Apollo`, version 2.18.9).
- The side channel (TCP 48100) has **no authentication**: anyone on the LAN can read every window
  title and close windows.
- The agent infers sessions from canvas changes (`DisplaySwitch`), because it can't see Apollo's state.

How Apollo-family hosts run commands (vendor-explorer on `vendor/apollo/src`; Vibepollo documents
the same `global_prep_cmd` / per-app `prep-cmd`, `detached` and `state-cmd` settings):
- **prep-cmd** `{do, undo, elevated}`: global and per-app entries are merged per app
  (`process.cpp:1273-1298`). `do` runs **after** the virtual display is created and configured
  (`process.cpp:291, 337, 434`), **blocks** until it exits, and a non-zero exit aborts the launch
  (`:458-463`). `undo` runs in reverse when the app is terminated: `/cancel`, Apollo shutdown, a new
  launch (`process.cpp:719-742`, `nvhttp.cpp:1215`). It does not run on pause or disconnect.
- **User and session:** when the service runs as SYSTEM, commands start with `CreateProcessAsUserW` on
  the active **console** user's token (`platform/windows/misc.cpp:312-371, 1008-1033`), so they land in
  the interactive desktop, which is what rule 5 needs. There's no RDP session and nothing runs without a
  logged-in user. Console programs get a visible console (`CREATE_NEW_CONSOLE`, `misc.cpp:979`); the
  agent is a GUI-subsystem exe, so it doesn't.
- **detached** commands are spawned after `do`, never waited on and never killed (`process.cpp:468-479`).
  **state-cmd** `do`/`undo` runs on resume/pause without blocking (`process.cpp:604-704`).
- **Environment:** `APOLLO_CLIENT_UUID`, `APOLLO_CLIENT_NAME`, `APOLLO_CLIENT_WIDTH/HEIGHT/FPS`,
  `APOLLO_APP_STATUS` and more (`process.cpp:370-413`). There's no display name.

## Decision
1. **Base on Vibepollo, not Apollo.** `vendor/apollo` becomes `vendor/vibepollo` at a pinned release
   tag. This supersedes ADR-0002's choice of Apollo, not its approach: unmodified upstream, and patch
   files only when unavoidable.
2. **One installer, no fork (now):** "Mosaic Host" installs a pinned Vibepollo release, mosaic-agent
   and their configuration. Updating Vibepollo means bumping the pin after the checks pass on it.
3. **Vibepollo runs the agent.** The installer adds a "Mosaic" app to `apps.json`. Its `detached`
   command starts the agent (Vibepollo doesn't wait for it, so `do` never blocks), and prep-cmd `undo`
   runs `mosaic-agent --stop`. `do` runs `--stop` too, to clear an agent left by a session whose
   `undo` never ran. The Mac client launches that app instead of "Desktop", then connects to the
   side channel, retrying until the agent listens. The agent then only runs during a session, in the
   console user's session, and knows the session's client from `APOLLO_CLIENT_UUID`. The scheduled task
   stays as a developer tool.
4. **Authenticate the side channel before shipping it:** TLS, accepting only the paired client that
   launched the session. This changes the protocol's transport, so it gets its own ADR and goes first
   and alone (rule 1).
5. **Fork only when a feature can't live outside the streamer**, for example routing input to one
   window, the cursor shape or per-window capture. The fork would be a numbered patch series in `patches/`
   on the pinned Vibepollo tag, built by CI, never a diverging branch. Offer generic hooks upstream
   first (for example an `APOLLO_DISPLAY_NAME` variable, a one-line change after `process.cpp:327`).

## Consequences
- The user installs one thing. The agent no longer listens while nobody streams, and the session
  start and end become facts instead of inferences.
- Mosaic becomes a Vibepollo distribution. Its release pace (several a month) is ours to track: pin
  it, run the checks and a real session on each bump. If Vibepollo stalls, the base can change in one
  place, the pin.
- We own an installer and code signing. The SudoVDA driver comes signed with Vibepollo.
- Mosaic needs a logged-in console user and doesn't work over RDP, like the agent today.
- `undo` doesn't run on pause, so a paused session keeps the agent running until `/cancel` (state-cmd
  can stop and restart it if that matters).

## Live test on Vibepollo 2.18.9 (2026-12-10)
A temporary "Mosaic" app whose prep-cmd `do`/`undo` logged its context, launched with
`MosaicClient --stream HOST --app Mosaic`:
- `do` ran as the console user (`desktop-ovvedfh\kris`, session 1) with the user's TEMP and USERPROFILE,
  with the virtual display already the only screen, and `APOLLO_APP_STATUS=STARTING`.
- `undo` ran on the client's `/cancel`, 53 s later, with `APOLLO_APP_STATUS=TERMINATING`.
- Variables: `APOLLO_CLIENT_UUID`, `_NAME`, `_WIDTH`/`_HEIGHT`, `_RENDER_WIDTH`/`_HEIGHT`, `_FPS` (×1000),
  `_SCALE_FACTOR`, `_HDR`, `_HOST_AUDIO`, `_ENABLE_SOPS`, `_GCMAP`, `_AUDIO_CONFIGURATION`, and
  `APOLLO_APP_ID`, `_UUID`, `_NAME`, `_STATUS`. Still no display name.
- **A hand edit of apps.json is not seen until the service restarts** (or the web UI saves). A new app
  needs a `uuid` in a version-2 file. The installer writes apps.json and then restarts `ApolloService`.
- **A console command shows a window and takes focus**, even with `powershell -WindowStyle Hidden`:
  Windows Terminal is the default console. So `do`/`undo` call the GUI-subsystem agent directly
  (`mosaic-agent.exe`, `mosaic-agent.exe --stop`), never a shell.
- `/applist` IDs come from a hash of the name and image, so clients look the app up by name (or
  `UUID`) and launch it by the ID they just read.

## Alternatives considered
- **Two separate installs (today):** simplest for us, worst for users, and it leaves the agent running
  and listening all the time.
- **Hard fork of Vibepollo with the agent built in, now:** the tightest integration and the side channel
  inside the paired connection, but a large C++ codebase to rebase several times a month and its whole
  Windows build to own, before any feature needs it.
- **Stay on Apollo:** no release in 17 months.
