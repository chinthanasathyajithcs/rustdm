; rustdm's Windows setup (phase 4a), built with Inno Setup 6:
;   iscc /DAppVersion=0.1.0 installer\rustdm.iss
; It asks once: "for all users" (the default, into Program Files, with one
; admin prompt) or "just for me" (into %LOCALAPPDATA%\Programs, no admin).
; /ALLUSERS or /CURRENTUSER on the command line answers it ahead. A later
; setup keeps the mode of the install it finds. The download queue and
; settings live in each user's data folder; uninstalling asks whether to
; delete them too.
; `rdm update` runs a newer setup with /VERYSILENT: the tasks chosen the first
; time are used again, but the steps that ask something (Claude Desktop's
; extension window) only run when someone is watching. For an all-users
; install Windows still shows its admin prompt once.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
; A test build passes its own /DAppGuid so it never touches a real install.
#ifndef AppGuid
  #define AppGuid "6B3D2C41-8E0A-4F7B-9C5D-1A2B3C4D5E6F"
#endif
#ifndef AppName
  #define AppName "rustdm"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif
; Where Windows keeps this user's PATH. A test build passes a key of its own.
#ifndef UserEnvironment
  #define UserEnvironment "Environment"
#endif

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName=rustdm {#AppVersion}
AppPublisher=ChinthanaSathyajith
AppPublisherURL=https://github.com/chinthanasathyajithcs/rustdm
DefaultDirName={autopf}\{#AppName}
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
UsePreviousPrivileges=yes
OutputDir=..\target\installer
OutputBaseFilename=rustdm-setup-{#AppVersion}
SetupIconFile=..\assets\icon\rustdm.ico
UninstallDisplayIcon={app}\rdm.exe
UninstallDisplayName={#AppName}
; The folder holds rdm.exe, extension\, ai-apps\, LICENSE.txt and uninstall\ only.
UninstallFilesDir={app}\uninstall
LicenseFile=..\LICENSE
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Dashboards and `rdm mcp` still running are closed before files are replaced.
CloseApplications=force
RestartApplications=no
; Windows is told that the PATH may have changed (see SetOnPath).
ChangesEnvironment=yes

[Tasks]
Name: "startmenu"; Description: "Create a Start menu shortcut"; GroupDescription: "Shortcuts:"
Name: "desktop"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"
Name: "path"; Description: "Make the rdm command available in PowerShell and Command Prompt"; GroupDescription: "Command line:"
Name: "autostart"; Description: "Start rustdm automatically when you sign in to Windows"; GroupDescription: "Startup:"
Name: "startnow"; Description: "Start rustdm in the background after installation"; GroupDescription: "Startup:"

[Files]
; rdm.exe is the whole program: the dashboard, the daemon (`rdm daemon run`),
; the tray icon (`rdm tray`) and the browser host.
Source: "{#BinDir}\rdm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\extension\*"; DestDir: "{app}\extension"; Excludes: "test\*,node_modules\*,package.json,package-lock.json"; Flags: recursesubdirs ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[InstallDelete]
; Versions before one program shipped these as separate programs.
Type: files; Name: "{app}\rdmd.exe"
Type: files; Name: "{app}\rdm-nmhost.exe"
Type: files; Name: "{app}\rdm-tray.exe"
Type: files; Name: "{app}\LICENSE"
; `rdm mcp install` used to make the Claude Desktop extension file here.
Type: files; Name: "{app}\rustdm.mcpb"
; Its uninstaller now lives in uninstall\.
Type: files; Name: "{app}\unins000.exe"
Type: files; Name: "{app}\unins000.dat"
; Installed again with a box cleared: its shortcut goes. An update without
; questions leaves the shortcuts the user made as they are.
Type: files; Name: "{autoprograms}\rustdm.lnk"; Tasks: not startmenu; Check: not WizardSilent
Type: files; Name: "{autodesktop}\rustdm.lnk"; Tasks: not desktop; Check: not WizardSilent
Type: files; Name: "{autostartup}\rustdm.lnk"; Tasks: not autostart; Check: not WizardSilent

[Icons]
; Through the console host, so the dashboard opens in a window of its own
; with rustdm's icon (as `rdm shortcut install` does).
Name: "{autoprograms}\rustdm"; Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; IconFilename: "{app}\rdm.exe"; Tasks: startmenu
Name: "{autodesktop}\rustdm"; Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; IconFilename: "{app}\rdm.exe"; Tasks: desktop
; In the Startup folder, so Windows lists it under Startup apps, where the
; user can turn it off. Its console closes again at once.
Name: "{autostartup}\rustdm"; Filename: "{app}\rdm.exe"; Parameters: "daemon start"; WorkingDir: "{app}"; Flags: runminimized; Tasks: autostart

[Run]
; The files that connect any AI app by hand (Claude Desktop's extension, the
; JSON other apps read, and the steps), whatever was ticked. Made by this
; Setup itself: a normal user can't write in Program Files.
Filename: "{app}\rdm.exe"; Parameters: "mcp files --to ""{app}\ai-apps"""; Flags: runhidden
; As the user who started the setup, not the admin account it may run as:
; the browser, the AI apps and the daemon belong to that user. The user
; chooses what to connect in rustdm itself, the first time it opens; the
; setup only makes sure that what is connected uses this copy.
Filename: "{app}\rdm.exe"; Parameters: "reconnect"; Flags: runhidden runasoriginaluser
; Never as an administrator: when the setup was started as one, rustdm is
; left for the user to open (see RunsAsUser).
Filename: "{app}\rdm.exe"; Parameters: "daemon start"; Flags: runhidden nowait runasoriginaluser; Tasks: startnow; Check: RunsAsUser
Filename: "{sys}\conhost.exe"; Parameters: """{app}\rdm.exe"""; WorkingDir: "{app}"; Description: "Launch rustdm"; Flags: postinstall nowait skipifsilent runasoriginaluser; Check: RunsAsUser

; For an app rustdm doesn't know, or one that could not be set up.
Filename: "{win}\explorer.exe"; Parameters: """{app}\ai-apps"""; Description: "View the connection files for other AI applications"; Flags: postinstall nowait skipifsilent unchecked runasoriginaluser; Check: RunsAsUser

[UninstallDelete]
Type: filesandordirs; Name: "{app}\ai-apps"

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

// True when the steps marked runasoriginaluser really run as the user: Setup
// is not elevated, or it elevated itself (then it is started again with
// /SPAWNWND= and the first, non-elevated Setup runs those steps). Setup
// started as an administrator (an admin PowerShell, "Run as administrator")
// has no such user, and the daemon must never run elevated.
// The whole command line is read, not ParamStr: Inno Setup leaves the
// parameters it adds itself out of that.
function RunsAsUser: Boolean;
begin
  Result := (not IsAdmin) or (Pos(' /SPAWNWND=', ' ' + Uppercase(GetCmdTail)) > 0);
end;

// The uninstall key a "just for me" install of rustdm leaves for this user.
const
  PerUserKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{{#AppGuid}}_is1';
  // How long to wait for the old copy's uninstaller (it runs from a copy of
  // itself, so Exec returns before it is done).
  UninstallWaitSteps = 60;
  UninstallStepMs = 500;
  // Tells an uninstaller that another copy takes over, so the browsers and AI
  // apps stay connected. `rdm reconnect` then points them at that copy.
  MovingParam = '/MOVING';

// Installing for all users over this user's "just for me" copy: remove that
// copy first, so there are not two. Its settings, downloads and connections
// stay.
procedure RemovePerUserCopy;
var
  Uninstaller: String;
  OldDir: String;
  Code, Step: Integer;
begin
  if not IsAdminInstallMode then
    exit;
  if not RegQueryStringValue(HKCU, PerUserKey, 'UninstallString', Uninstaller) then
    exit;
  Uninstaller := RemoveQuotes(Uninstaller);
  if RegQueryStringValue(HKCU, PerUserKey, 'InstallLocation', OldDir) then
    StopRustdm(RemoveBackslashUnlessRoot(OldDir));
  if not Exec(Uninstaller, '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART ' + MovingParam, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    exit;
  for Step := 1 to UninstallWaitSteps do begin
    if not RegKeyExists(HKCU, PerUserKey) then
      break;
    Sleep(UninstallStepMs);
  end;
  // The old Claude Desktop extension file is not the uninstaller's to remove.
  if OldDir <> '' then begin
    DeleteFile(AddBackslash(OldDir) + 'rustdm.mcpb');
    RemoveDir(OldDir);
  end;
end;

// Put rustdm's folder on the PATH, so `rdm` works in any terminal, or take it
// off again: everyone's PATH, or this user's for a "just for me" install. The
// other entries stay as they are, and a PATH that can't be read is left alone.
procedure SetOnPath(Wanted: Boolean);
var
  Root, At: Integer;
  Key, Path, Dir, Rest, Entry, Others: String;
  IsFirst, Found: Boolean;
begin
  if IsAdminInstallMode then begin
    Root := HKLM;
    Key := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  end else begin
    Root := HKCU;
    Key := '{#UserEnvironment}';
  end;
  Path := '';
  if (not RegQueryStringValue(Root, Key, 'Path', Path)) and RegValueExists(Root, Key, 'Path') then
    exit;
  Dir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  Others := '';
  IsFirst := True;
  Found := False;
  Rest := Path + ';';
  while Rest <> '' do begin
    At := Pos(';', Rest);
    Entry := Copy(Rest, 1, At - 1);
    Delete(Rest, 1, At);
    if CompareText(RemoveBackslashUnlessRoot(Entry), Dir) = 0 then
      Found := True
    else begin
      if not IsFirst then
        Others := Others + ';';
      Others := Others + Entry;
      IsFirst := False;
    end;
  end;
  if Wanted = Found then
    exit;
  if not Wanted then
    Path := Others
  else begin
    if (Path <> '') and (Path[Length(Path)] <> ';') then
      Path := Path + ';';
    Path := Path + Dir;
  end;
  // As an expandable value: entries such as %USERPROFILE%\bin need that.
  if not RegWriteExpandStringValue(Root, Key, 'Path', Path) then
    Log('The PATH could not be changed.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    SetOnPath(WizardIsTaskSelected('path'));
end;

// Before files are replaced.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  StopRustdm(ExpandConstant('{app}'));
  RemovePerUserCopy;
end;

procedure Disconnect(Command: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{app}\rdm.exe'), Command + ' uninstall', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Before anything is removed, stop rustdm and disconnect it; once it is gone, offer to delete
// this user's settings and download list too (the downloaded files stay).
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
begin
  if CurUninstallStep = usUninstall then begin
    StopRustdm(ExpandConstant('{app}'));
    SetOnPath(False);
    if Pos(MovingParam, Uppercase(GetCmdTail)) = 0 then begin
      Disconnect('browser');
      Disconnect('mcp');
    end;
  end;
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then begin
    DataDir := ExpandConstant('{localappdata}\rustdm');
    if DirExists(DataDir) and
       (MsgBox('Do you also want to remove the rustdm settings and download list?' #13#10 +
               'Your downloaded files will not be removed.' #13#10#13#10 + DataDir,
               mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES) then
      DelTree(DataDir, True, True, True);
  end;
end;
