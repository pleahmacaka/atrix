[Setup]
AppId=Atrix
AppName=Atrix
AppVersion={#Version}
AppPublisher=pleahmacaka
AppPublisherURL=https://github.com/pleahmacaka/atrix
DefaultDirName={autopf}\Atrix
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupArchitecture=x64
OutputBaseFilename=atrix-{#Version}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=atrix.ico
UninstallDisplayName=Atrix
UninstallDisplayIcon={app}\atrix.exe
; the background host has no window, so Restart Manager can only close it by force
CloseApplications=force

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\atrix.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Atrix"; Filename: "{app}\atrix.exe"
Name: "{autodesktop}\Atrix"; Filename: "{app}\atrix.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\atrix.exe"; Description: "{cm:LaunchProgram,Atrix}"; Flags: nowait postinstall skipifsilent

[Code]
// the uninstaller skips Restart Manager, so a running Atrix would keep atrix.exe locked
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe: String;
  ResultCode: Integer;
begin
  if CurUninstallStep <> usUninstall then
    Exit;

  Exe := ExpandConstant('{app}\atrix.exe');
  StringChangeEx(Exe, '''', '''''', True);
  Exec('powershell.exe',
    '-NoProfile -NonInteractive -Command "Get-Process atrix -ErrorAction SilentlyContinue | Where-Object Path -eq ''' + Exe + ''' | ForEach-Object { $_.Kill(); [void]$_.WaitForExit(5000) }"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;
