; Mosaic Host installer (ADR-0009). Build with installer/build.ps1, which passes the defines below.
; It installs the pinned Vibepollo (its own silent installer), the agent, Vibepollo's "Mosaic" app
; (through mosaic-agent --register-app: no JSON here) and a firewall rule. Uninstall keeps Vibepollo.

#ifndef AppVersion
  #error Build with installer/build.ps1
#endif

[Setup]
AppId={{D92D0E05-73E8-42DE-BAF4-196B73EE7C51}
AppName=Mosaic Host
AppVersion={#AppVersion}
AppPublisher=Mosaic
AppPublisherURL=https://github.com/William1307/mosaic
DefaultDirName={autopf}\Mosaic
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=MosaicHostSetup-{#AppVersion}
InfoBeforeFile=notice.txt
UninstallDisplayName=Mosaic Host
; We stop the agent ourselves; Restart Manager would ask the user to close it.
CloseApplications=no
SetupLogging=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "{#VibepolloSetup}"; DestName: "VibepolloSetup.exe"; Flags: dontcopy
Source: "{#AgentExe}"; DestDir: "{app}"; Flags: ignoreversion

[Code]
const
  VibepolloKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Vibepollo';
  RuleName = 'Mosaic Host agent';

function InstalledVibepollo(): String;
begin
  if not RegQueryStringValue(HKLM64, VibepolloKey, 'DisplayVersion', Result) then
    Result := '';
end;

function Run(const Exe, Params: String): Integer;
begin
  if not Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
end;

procedure StopAgent();
var
  Agent: String;
begin
  Agent := ExpandConstant('{app}\mosaic-agent.exe');
  if FileExists(Agent) then
    Run(Agent, '--stop');
end;

procedure RestartVibepollo();
begin
  Run(ExpandConstant('{sys}\net.exe'), 'stop ApolloService');
  Run(ExpandConstant('{sys}\net.exe'), 'start ApolloService');
end;

// Before any file is copied: a failure here aborts setup with nothing of ours installed.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Result := '';
  StopAgent(); // an update must replace a running agent's exe
  if InstalledVibepollo() <> '{#VibepolloVersion}' then begin
    WizardForm.PreparingLabel.Caption := 'Installing Vibepollo {#VibepolloVersion}...';
    ExtractTemporaryFile('VibepolloSetup.exe');
    Code := Run(ExpandConstant('{tmp}\VibepolloSetup.exe'), '/qn');
    if Code = 3010 then
      NeedsRestart := True
    else if Code <> 0 then
      Result := Format('Vibepollo''s installer failed (exit code %d). Its log is in %%TEMP%%.', [Code]);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Agent: String;
begin
  if CurStep <> ssPostInstall then
    exit;
  Agent := ExpandConstant('{app}\mosaic-agent.exe');
  // Waits up to 30 s for Vibepollo's first start to create apps.json.
  if Run(Agent, '--register-app') <> 0 then
    SuppressibleMsgBox('Mosaic could not add its app to Vibepollo. Restart Windows, then run this setup again.'
      + #13#10 + 'Details: ' + ExpandConstant('{localappdata}\Mosaic\agent.log'), mbError, MB_OK, IDOK)
  else
    RestartVibepollo(); // Vibepollo reads apps.json only at start
  Run(ExpandConstant('{sys}\netsh.exe'), 'advfirewall firewall delete rule name="' + RuleName + '"');
  if Run(ExpandConstant('{sys}\netsh.exe'), 'advfirewall firewall add rule name="' + RuleName
      + '" dir=in action=allow protocol=TCP localport=48100 profile=private program="' + Agent + '"') <> 0 then
    SuppressibleMsgBox('Could not add the firewall rule for port 48100; the Mac may not reach the agent.', mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Agent: String;
begin
  if CurUninstallStep <> usUninstall then
    exit; // before our files are removed
  Agent := ExpandConstant('{app}\mosaic-agent.exe');
  Run(Agent, '--stop');
  if Run(Agent, '--unregister-app') = 0 then
    RestartVibepollo();
  Run(ExpandConstant('{sys}\netsh.exe'), 'advfirewall firewall delete rule name="' + RuleName + '"');
end;
