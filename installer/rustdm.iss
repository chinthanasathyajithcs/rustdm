; rustdm's Windows setup (phase 4a), built with Inno Setup 6:
;   iscc /DAppVersion=0.1.0 installer\rustdm.iss
; It installs for the current user only (no admin), into
; %LOCALAPPDATA%\Programs\rustdm. The download queue and settings live in the
; user's data folder and stay when rustdm is uninstalled.
; `rdm update` runs a newer setup with /VERYSILENT: the tasks chosen the first
; time are used again, but the steps that ask something (Claude Desktop's
; extension window) only run when someone is watching.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif

[Setup]
AppId={{6B3D2C41-8E0A-4F7B-9C5D-1A2B3C4D5E6F}
AppName=rustdm
AppVersion={#AppVersion}
AppVerName=rustdm {#AppVersion}
AppPublisher=ChinthanaSathyajith
AppPublisherURL=https://github.com/chinthanasathyajithcs/rustdm
DefaultDirName={localappdata}\Programs\rustdm
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\target\installer
OutputBaseFilename=rustdm-setup-{#AppVersion}
SetupIconFile=..\assets\icon\rustdm.ico
UninstallDisplayIcon={app}\rdm.exe
UninstallDisplayName=rustdm
LicenseFile=..\LICENSE
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Dashboards and `rdm mcp` still running are closed before files are replaced.
CloseApplications=force
RestartApplications=no

[Tasks]
Name: "startmenu"; Description: "Add rustdm to the Start menu"
Name: "desktop"; Description: "Put rustdm on the Desktop"
Name: "browser"; Description: "Connect Chrome and Edge (the rustdm extension)"
Name: "aiapps"; Description: "Connect the AI apps on this computer (Claude, Codex, Cursor, Antigravity)"
Name: "startnow"; Description: "Start rustdm in the background (its icon sits by the clock)"

[Files]
; rdm.exe is the whole program: the dashboard, the daemon (`rdm daemon run`),
; the tray icon (`rdm tray`) and the browser host.
Source: "{#BinDir}\rdm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\extension\*"; DestDir: "{app}\extension"; Excludes: "test\*,node_modules\*,package.json,package-lock.json"; Flags: recursesubdirs ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Versions before one program shipped these as separate programs.
Type: files; Name: "{app}\rdmd.exe"
Type: files; Name: "{app}\rdm-nmhost.exe"
Type: files; Name: "{app}\rdm-tray.exe"

[Icons]
; Through the console host, so the dashboard opens in a window of its own
; with rustdm's icon (as `rdm shortcut install` does).
Name: "{autoprograms}\rustdm"; Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; IconFilename: "{app}\rdm.exe"; Tasks: startmenu
Name: "{autodesktop}\rustdm"; Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; IconFilename: "{app}\rdm.exe"; Tasks: desktop

[Run]
Filename: "{app}\rdm.exe"; Parameters: "browser install"; Flags: runhidden; Tasks: browser
Filename: "{app}\rdm.exe"; Parameters: "mcp install"; Flags: runhidden; Tasks: aiapps; Check: not WizardSilent
Filename: "{app}\rdm.exe"; Parameters: "daemon start"; Flags: runhidden nowait; Tasks: startnow
Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; Description: "Open rustdm now"; Flags: postinstall nowait skipifsilent

[UninstallRun]
; rustdm itself is stopped first, in CurUninstallStepChanged below.
Filename: "{app}\rdm.exe"; Parameters: "browser uninstall"; Flags: runhidden; RunOnceId: "Browser"; Tasks: browser
Filename: "{app}\rdm.exe"; Parameters: "mcp uninstall"; Flags: runhidden; RunOnceId: "AiApps"; Tasks: aiapps

[Code]
// Stop the rustdm installed in Dir: ask its daemon to stop (which pauses its
// downloads safely), then end what still runs from that folder: the tray,
// dashboards, `rdm mcp` servers and the browser host. Programs of the same
// name elsewhere (a test copy) are left alone. Older versions had separate
// rdmd, rdm-nmhost and rdm-tray programs, so those names are stopped too.
procedure StopRustdm(Dir: String);
var
  Code: Integer;
  Pattern: String;
begin
  if FileExists(Dir + '\rdm.exe') then
    Exec(Dir + '\rdm.exe', 'daemon stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // Inside a single-quoted PowerShell string a quote is written twice.
  Pattern := Dir + '\*';
  StringChangeEx(Pattern, '''', '''''', True);
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "Get-Process rdm,rdmd,rdm-nmhost,rdm-tray -ErrorAction SilentlyContinue' +
    ' | Where-Object { $_.Path -like ''' + Pattern + ''' } | Stop-Process -Force"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Before files are replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  StopRustdm(ExpandConstant('{app}'));
end;

// Before anything is removed.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopRustdm(ExpandConstant('{app}'));
end;
