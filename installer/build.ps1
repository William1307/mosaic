# Builds installer/out/MosaicHostSetup-<version>.exe (ADR-0009), on Windows with Inno Setup 6.
# Used by CI and `./tools/win.sh installer`. From the repo root:  pwsh installer/build.ps1
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The Vibepollo release Mosaic Host ships. Keep in step with the vendor/vibepollo submodule tag
# (ADR-0007); a bump also needs a real session test.
$VibepolloVersion = '2.18.9'
$VibepolloSha256 = 'cc840f867ed4b4462f10d12a5572e8a17748e75aefd495b5af54951a81278bed'

$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $PSScriptRoot 'out'
New-Item -ItemType Directory -Force $out | Out-Null

$setup = Join-Path $out "VibepolloSetup-v$VibepolloVersion.exe"
if (-not (Test-Path $setup)) {
    $url = "https://github.com/Nonary/Vibepollo/releases/download/$VibepolloVersion/VibepolloSetup-v$VibepolloVersion.exe"
    Write-Host "downloading $url"
    Invoke-WebRequest $url -OutFile "$setup.part"
    Move-Item "$setup.part" $setup -Force
}
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
if ($hash -ne $VibepolloSha256) {
    Remove-Item $setup # never ship or reuse a file that doesn't match the pin
    throw "VibepolloSetup hash $hash doesn't match the pinned $VibepolloSha256"
}

Push-Location (Join-Path $root 'host')
try {
    cargo build --release -p mosaic-agent
    if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" }
} finally { Pop-Location }
$agent = Join-Path $root 'host\target\release\mosaic-agent.exe'
$version = (Select-String -Path (Join-Path $root 'host\Cargo.toml') -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value

$iscc = Get-Command iscc -ErrorAction SilentlyContinue | ForEach-Object Source  # StrictMode: no .Source on $null
if (-not $iscc) { $iscc = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
if (-not (Test-Path $iscc)) { throw "Inno Setup 6 not found (ISCC.exe); install it from https://jrsoftware.org/isdl.php" }

& $iscc /Qp "/DAppVersion=$version" "/DVibepolloVersion=$VibepolloVersion" "/DVibepolloSetup=$setup" "/DAgentExe=$agent" "/O$out" (Join-Path $PSScriptRoot 'mosaic-host.iss')
if ($LASTEXITCODE) { throw "ISCC failed ($LASTEXITCODE)" }
Write-Host "built $(Join-Path $out "MosaicHostSetup-$version.exe")"
