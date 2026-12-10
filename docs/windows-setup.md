# Windows host setup (once)

Run in an **elevated PowerShell** on the Windows desktop unless noted.

## 1. OpenSSH server with key login and PowerShell 7

```powershell
winget install --id Microsoft.PowerShell -e
Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0
Set-Service sshd -StartupType Automatic; Start-Service sshd
# Make PowerShell 7 the shell for SSH sessions (win.sh relies on this)
New-ItemProperty -Path "HKLM:\SOFTWARE\OpenSSH" -Name DefaultShell -Value "C:\Program Files\PowerShell\7\pwsh.exe" -PropertyType String -Force
```

Key login: from the Mac, `ssh-copy-id` doesn't work with Windows. Append your Mac's
`~/.ssh/id_ed25519.pub` to:
- `C:\Users\<you>\.ssh\authorized_keys` for a normal user, or
- `C:\ProgramData\ssh\administrators_authorized_keys` if the account is an administrator
  (then: `icacls C:\ProgramData\ssh\administrators_authorized_keys /inheritance:r /grant "Administrators:F" /grant "SYSTEM:F"`).

Test from the Mac: `ssh you@win-desktop.lan '$PSVersionTable.PSVersion'` → 7.x, no password prompt.

## 2. Toolchain (normal PowerShell, as your user)

```powershell
winget install --id Git.Git -e
winget install --id Rustlang.Rustup -e
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
rustup default stable-msvc
```

## 3. Repo checkout that the Mac pushes into

```powershell
git clone <your GitHub remote> $env:USERPROFILE\mosaic   # or: git init $env:USERPROFILE\mosaic
cd $env:USERPROFILE\mosaic
git config receive.denyCurrentBranch ignore   # win.sh pushes then resets the working tree itself
```

On the Mac:

```bash
git remote add win ssh://you@win-desktop.lan/C:/Users/you/mosaic
# If push/fetch says "not a git repository", tell git how to start the remote side:
git config remote.win.receivepack "git receive-pack"
git config remote.win.uploadpack "git upload-pack"
cp tools/win.env.example tools/win.env   # then edit
./tools/win.sh build
```

## 4. Scheduled task so the agent runs in your desktop session

SSH sessions can't see your windows. The task runs the agent inside the logged-in session.
Elevated PowerShell, as the user who will be logged in. The task runs the agent with your admin token
(`RunLevel Highest`), because it reads Vibepollo's TLS key, which only administrators can read (ADR-0008):

```powershell
$exe = "$env:USERPROFILE\mosaic\host\target\debug\mosaic-agent.exe"
$log = "$env:USERPROFILE\mosaic-agent.log"
$action = New-ScheduledTaskAction -Execute $exe -Argument "--listen 0.0.0.0:48100 --log `"$log`""
$principal = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName MosaicAgent -Action $action -Principal $principal -Settings $settings
```

`./tools/win.sh run` builds, stops any old agent, and starts this task. `LogonType Interactive`
means it only runs while you're logged in on the desktop, which is exactly what we want.
Stream with `--app Desktop` then: the default app, Mosaic, would start and stop its own agent.

### Or let Vibepollo start it with the session (ADR-0007)

Add this app to `C:\Program Files\Apollo\config\apps.json` (elevated; give it a new `uuid`), then
`Restart-Service ApolloService`, since Vibepollo reads the file only at start. Then
`swift run MosaicClient --host WINPC --stream WINPC` (`--app Mosaic` is the default) starts the agent with the session
and stops it at the end. `"elevated": true` starts the agent with your admin token (no UAC prompt)
so it can read Vibepollo's TLS key. Stop the scheduled-task agent first, or `do` will stop it for you.

```json
{
  "name": "Mosaic", "uuid": "<New-Guid>", "image-path": "desktop.png", "elevated": true,
  "prep-cmd": [{ "do": "C:\\Users\\YOU\\mosaic\\host\\target\\debug\\mosaic-agent.exe --stop",
                 "undo": "C:\\Users\\YOU\\mosaic\\host\\target\\debug\\mosaic-agent.exe --stop",
                 "elevated": false }],
  "detached": ["C:\\Users\\YOU\\mosaic\\host\\target\\debug\\mosaic-agent.exe --log C:\\Users\\YOU\\mosaic-agent.log"]
}
```

## 5. Firewall (elevated)

```powershell
New-NetFirewallRule -DisplayName "Mosaic agent" -Direction Inbound -Protocol TCP -LocalPort 48100 -Action Allow -Profile Private
```

Keep the network profile Private. Don't open 48100 to the internet. The side channel is TLS and
only Vibepollo's paired clients get in (ADR-0008), but it doesn't need to be reachable from outside. For remote use, go through Tailscale.

## 6. Apollo (needed from M4)

Install Apollo from its GitHub releases (it installs SudoVDA). Pair it with Moonlight once to
confirm streaming works before the Mac client tries to.

## 7. Safety net

Create a restore point before installing drivers (SudoVDA):
`Checkpoint-Computer -Description "before Mosaic/SudoVDA" -RestorePointType MODIFY_SETTINGS` (elevated).
