# ADR-0009: Build the "Mosaic Host" installer with Inno Setup, chaining Vibepollo's own installer

- Status: accepted
- Date: 2026-12-11

## Context
ADR-0007 decided on one "Mosaic Host" installer: it installs a pinned Vibepollo release, the agent and
their configuration. ADR-0008 added that the agent runs elevated, from a Vibepollo app with
`"elevated": true`. What the installer has to deal with (vendor-explorer on `vendor/vibepollo` 2.18.9,
and the dev PC):

- **Vibepollo's installer:** `VibepolloSetup-v2.18.9.exe` is a C# bootstrapper around a CPack/WiX MSI
  (`cmake/packaging/windows_wix.cmake`, `packaging/windows/bootstrapper/VibeshineInstaller.cs`).
  - **Silent:** `/qn` installs without UI. It self-elevates, suppresses reboots and message boxes,
    returns msiexec's exit code (3010 = reboot needed) and logs to `%TEMP%`.
  - **Contents:** a silent install still installs SudoVDA (best effort: a driver failure doesn't fail
    the install) and `ApolloService`, which the MSI starts.
  - **Re-running:** an MSI major upgrade (`AllowDowngrades`), so running the same or another version
    replaces the installed one in one transaction. The bootstrapper also removes legacy Sunshine and
    Apollo installs, and that logic is only in the bootstrapper, not in the MSI.
- **Detecting it:** `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Vibepollo` has
  `DisplayVersion` (for example `2.18.9`) and `InstallLocation`. The MSI's own version is encoded
  differently (`2.18.999.0`), so don't compare that one.
- **apps.json:** Vibepollo's installer never writes `config\apps.json`, `credentials\*` or
  `sunshine_state.json`. The service creates them on its first start: apps.json as a copy of the
  default apps ("Desktop" and others), and only if the file is absent (`src/config.cpp:2210`). A hand
  edit needs a service restart (ADR-0007 live test). Uninstall keeps `config\`.
- **Firewall:** Vibepollo adds program rules for its own exes only.
- **Licensing:** Mosaic and Vibepollo are both GPL-3, so redistributing Vibepollo's installer needs a
  pointer to its source at the pinned tag.
- **Build machines:** GitHub's `windows-latest` image has Inno Setup 6 preinstalled. The dev PC has
  no installer tools.

## Decision
1. **Inno Setup 6** builds `MosaicHostSetup-<version>.exe` from one script,
   `installer/mosaic-host.iss`, in CI on `windows-latest` and with `./tools/win.sh installer`.
   It embeds the pinned `VibepolloSetup-v<pin>.exe`, downloaded at build time and checked against a
   SHA-256 in the repo, plus `mosaic-agent.exe` (release build).
2. **Install, elevated (one UAC prompt):**
   1. If Vibepollo is missing or its `DisplayVersion` isn't the pin, run
      `VibepolloSetup.exe /qn` and stop on any exit code except 0 and 3010. Its default options are
      kept.
   2. Copy `mosaic-agent.exe` to `{Program Files}\Mosaic`.
   3. Wait (up to 30 s) until `ApolloService` has created `config\apps.json`, then run
      `mosaic-agent --register-app`. It **merges** the Mosaic app into apps.json under a fixed
      uuid and keeps every other app. The app is `do`/`undo` = `--stop`, `detached` = the agent,
      `"elevated": true`, and a running install is updated in place.
   4. Restart `ApolloService` so Vibepollo reads the app.
   5. Add a firewall rule for `mosaic-agent.exe`: inbound TCP 48100, Private profile only.
3. **Uninstall:** `mosaic-agent --stop`, then `--unregister-app` (removes the app by its uuid), a
   service restart, and removing the rule and files. **Vibepollo stays installed**: it's a
   standalone product with its own pairing and apps. It shows in Apps & features under its own name.
4. **The JSON merge lives in Rust (hostcore), not in the installer script**, so it is tested without
   Windows against fixtures. Pascal in Inno Setup only copies files, runs commands and waits.
5. **Agent logs:** without `--log`, the agent writes to `%LOCALAPPDATA%\Mosaic\agent.log`, the
   user's folder (it runs as the console user). So apps.json carries no user path.
6. **Unsigned for now.** SmartScreen warns on the first run. Code signing (a certificate or Azure
   Trusted Signing) gets its own decision before a public release. Vibepollo's installer and SudoVDA
   are signed by their authors.
7. The installer shows a GPL-3 notice with links to Mosaic's and Vibepollo's source at the pinned tag.

## Consequences
- One download, one UAC prompt. Pairing still happens in Vibepollo's web UI, as today.
- Mosaic doesn't own the Vibepollo install logic (drivers, legacy cleanup, upgrades), so a Vibepollo
  update is a new pin and hash, plus a real session test (ADR-0007).
- Installing Mosaic on a PC with another Vibepollo version moves that PC to the pin, which is a
  downgrade if theirs is newer. The installer says so on its welcome page.
- If the user deletes the Mosaic app in Vibepollo's web UI, the Mac can't launch it. Running the
  installer again (repair) adds it back.
- An install over RDP or with no one logged in still works. The agent only runs when a console user
  streams (ADR-0007).

## Alternatives considered
- **WiX Burn bundle chaining Vibepollo's MSI:** native MSI, but it would skip Vibepollo's
  bootstrapper logic (legacy cleanup, message-box suppression) or chain the exe anyway, with more
  tooling (.NET, WiX extensions) for the same result.
- **NSIS:** similar to Inno Setup, with a weaker scripting language and no copy on the CI image.
- **A PowerShell script in a zip:** no installer tool at all, but there's no Apps & features entry,
  no uninstaller, and users run scripts by hand.
- **Write apps.json from the installer script:** JSON in Pascal is untestable here, and if the file
  were written before the service's first start, the default apps would be lost.
