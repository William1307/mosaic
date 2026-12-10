#!/usr/bin/env bash
# Drive the Windows host over SSH from the Mac, so agents can build and test Windows code alone.
# One-time setup: docs/windows-setup.md. Config: tools/win.env (copy tools/win.env.example).
#
#   ./tools/win.sh sync     push the current HEAD (plus uncommitted and new files, as a temp commit) to the box
#   ./tools/win.sh build    sync + cargo build -p mosaic-agent
#   ./tools/win.sh test     sync + cargo test --workspace (on Windows)
#   ./tools/win.sh installer  sync + build installer/out/MosaicHostSetup-*.exe (needs Inno Setup 6, ADR-0009)
#   ./tools/win.sh run      build + (re)start the agent in the interactive session (scheduled task)
#   ./tools/win.sh stop     stop the agent
#   ./tools/win.sh logs [N] last N lines of the agent log (default 50)
#   ./tools/win.sh state    snapshot of the agent's windows, via fake-client from this machine
#   ./tools/win.sh client ARGS...        fake-client against the agent, e.g. --focus ID --for 3
#   ./tools/win.sh shell "<powershell>"   run any PowerShell command in the repo checkout
#   ./tools/win.sh open EXE [ARGS]       start a program on the desktop (e.g. notepad.exe, explorer.exe ms-settings:)
#        scripts: open conhost.exe "--headless powershell.exe -Command ..."  (no window, so it doesn't steal focus)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ENV_FILE="$ROOT/tools/win.env"
[[ -f "$ENV_FILE" ]] || { echo "missing $ENV_FILE (copy tools/win.env.example)"; exit 2; }
# shellcheck source=/dev/null
source "$ENV_FILE"
: "${WIN_HOST:?set WIN_HOST in tools/win.env}"
: "${WIN_REPO:?set WIN_REPO in tools/win.env}"
WIN_PORT="${WIN_PORT:-48100}"
SYNC_BRANCH="agent-sync"

# Run PowerShell in the repo checkout. The box's OpenSSH default shell must be PowerShell 7
# (docs/windows-setup.md). Native commands report failure through $LASTEXITCODE, checked by `ok`.
wps() {
  ssh -o BatchMode=yes -o ConnectTimeout=10 "$WIN_HOST" "Set-Location '$WIN_REPO'; $1"
}
OK='; if ($LASTEXITCODE) { exit $LASTEXITCODE }'


sync() {
  cd "$ROOT"
  local rev
  if [[ -n "$(git status --porcelain)" ]]; then
    # Snapshot the working tree (new files too, minus .gitignore) into a dangling commit through
    # a throwaway index; the real index and working tree are untouched.
    # New files go to the box too: list them so nothing is pushed silently. Secrets belong in
    # .gitignore.
    local tree new  # idx stays global: the EXIT trap reads it after sync returns
    new="$(git ls-files --others --exclude-standard)"
    [[ -z "$new" ]] || printf 'sync: including new file %s\n' $new
    idx="$(mktemp)"
    trap 'rm -f "$idx"' EXIT
    cp "$(git rev-parse --git-path index)" "$idx"
    GIT_INDEX_FILE="$idx" git add -A
    tree="$(GIT_INDEX_FILE="$idx" git write-tree)"
    rev="$(git commit-tree "$tree" -p HEAD -m "win.sh sync")"
  else
    rev="$(git rev-parse HEAD)"
  fi
  git push -q --force "win" "$rev:refs/heads/$SYNC_BRANCH"
  wps "git checkout -q --force $SYNC_BRANCH$OK; git reset -q --hard $SYNC_BRANCH$OK; git log -1 --format='synced %h %s'"
}

cmd="${1:-}"; shift || true
case "$cmd" in
  sync) sync ;;
  build) sync; wps "Set-Location host; cargo build -p mosaic-agent$OK" ;;
  test) sync; wps "Set-Location host; cargo test --workspace$OK" ;;
  run)
    sync
    wps "Set-Location host; Stop-Process -Name mosaic-agent -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 300; cargo build -p mosaic-agent$OK; Start-ScheduledTask -TaskName MosaicAgent"
    sleep 2
    wps "Get-Process mosaic-agent | Select-Object Id,StartTime | Format-Table -HideTableHeaders; Get-Content \$env:USERPROFILE\\mosaic-agent.log -Tail 5"
    ;;
  installer) sync; wps "pwsh -NoProfile -File installer\\build.ps1$OK" ;;
  stop) wps "Stop-Process -Name mosaic-agent -ErrorAction SilentlyContinue; 'stopped'" ;;
  logs) wps "Get-Content \$env:USERPROFILE\\mosaic-agent.log -Tail ${1:-50}" ;;
  state) "$0" client --once ;;
  client) cd "$ROOT/host" && cargo run -q -p mosaic-fake-client -- --host "${WIN_ADDR:-${WIN_HOST#*@}}:$WIN_PORT" "$@" ;;
  open)
    # Start-Process from SSH would land in the SSH session, invisible; a one-off task runs it on the desktop.
    q="'"; args="${2:-}"; args="${args//$q/$q$q}"  # PowerShell escapes ' by doubling it
    wps "\$ErrorActionPreference = 'Stop'; \$a = New-ScheduledTaskAction -Execute '${1:?usage: win.sh open EXE [ARGS]}'$( [[ -n "$args" ]] && printf " -Argument '%s'" "$args" ); Register-ScheduledTask -TaskName MosaicOpen -Action \$a -Principal (New-ScheduledTaskPrincipal -UserId \$env:USERNAME -LogonType Interactive) -Settings (New-ScheduledTaskSettingsSet -MultipleInstances Parallel -ExecutionTimeLimit 0) -Force | Out-Null; Start-ScheduledTask -TaskName MosaicOpen; 'opened $1'"
    ;;
  shell) wps "${1:?usage: win.sh shell '<powershell>'}" ;;
  *) sed -n '2,15p' "$0"; exit 2 ;;
esac
