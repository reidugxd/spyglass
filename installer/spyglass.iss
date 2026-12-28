; Spyglass setup wizard (Inno Setup 6.7). Built by installer\package.ps1:
;   ISCC.exe /DAppVersion=0.1.0 installer\spyglass.iss  ->  dist\spyglass-<version>-setup-x64.exe
; Per machine, in Program Files: capturing needs an Administrator anyway.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Root ".."

[Setup]
; Never change AppId: Windows uses it to find an earlier install to upgrade.
AppId={{0A184BD2-9E94-4A5C-B695-FEC81F8E60D0}
AppName=Spyglass
AppVersion={#AppVersion}
AppVerName=Spyglass {#AppVersion}
AppPublisher=reidugxd
AppPublisherURL=https://github.com/reidugxd/spyglass
AppSupportURL=https://github.com/reidugxd/spyglass/issues
AppUpdatesURL=https://github.com/reidugxd/spyglass/releases
AppComments=See what any Windows program does, live. No driver: only ETW.
DefaultDirName={autopf}\Spyglass
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#Root}\LICENSE-MIT
OutputDir={#Root}\dist
OutputBaseFilename=spyglass-{#AppVersion}-setup-x64
Compression=lzma2/max
SolidCompression=yes
SetupIconFile=assets\spyglass.ico
UninstallDisplayIcon={app}\spyglass.ico
UninstallDisplayName=Spyglass
WizardStyle=modern dark polar includetitlebar
DisableWelcomePage=no
WizardImageFile=assets\wizard.png
WizardSmallImageFile=assets\wizard-small.png
ChangesEnvironment=yes
CloseApplications=yes

[Tasks]
Name: "addtopath"; Description: "Add the spyglass command to PATH (use it from any terminal)"
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\spyglass-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\target\release\spyglass.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "assets\spyglass.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Spyglass"; Filename: "{app}\spyglass-gui.exe"; IconFilename: "{app}\spyglass.ico"; Comment: "See what any program does, live"
Name: "{autodesktop}\Spyglass"; Filename: "{app}\spyglass-gui.exe"; IconFilename: "{app}\spyglass.ico"; Tasks: desktopicon

[Registry]
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NotInPath(ExpandConstant('{app}'))

[Run]
; runasoriginaluser: the window starts without admin rights, as it would from the Start menu.
Filename: "{app}\spyglass-gui.exe"; Description: "Open Spyglass"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
; Stops a capture session left by a killed spyglass, so nothing keeps running after removal.
Filename: "{app}\spyglass.exe"; Parameters: "--cleanup"; Flags: runhidden; RunOnceId: "StopLeftoverSessions"

[Code]
const
  EnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

function NotInPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then
    Result := True
  else
    Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Dir: string;
  P: Integer;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then
    Exit;
  Dir := ExpandConstant('{app}');
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
  if P = 0 then
    Exit;
  // P points at the ';' before Dir in ';' + Path + ';', which is Path[P - 1] (or the start).
  if P = 1 then
    Delete(Path, 1, Length(Dir) + 1)
  else
    Delete(Path, P - 1, Length(Dir) + 1);
  RegWriteExpandStringValue(HKLM, EnvKey, 'Path', Path);
end;
