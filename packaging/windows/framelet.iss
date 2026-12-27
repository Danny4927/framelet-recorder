; Installer for Framelet (ADR-0040). Build with:
;   ISCC /DVersion=0.1.0 /DStage=<folder made by stage.ps1> /O<output folder> framelet.iss
#ifndef Version
  #error Version is missing
#endif
#ifndef Stage
  #error Stage is missing
#endif

[Setup]
AppId={{6E0B4C0E-6C39-4B0C-9A57-3B7C0C0F4D51}
AppName=Framelet
AppVersion={#Version}
AppPublisher=Framelet contributors
DefaultDirName={autopf}\Framelet
DefaultGroupName=Framelet
DisableProgramGroupPage=yes
; For all users, into a folder only administrators can write to: Framelet
; loads its plugins from there (REQ-SEC-03). There is no other choice.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputBaseFilename=framelet-{#Version}-windows-x86_64-setup
SetupIconFile=..\..\apps\desktop\assets\framelet.ico
UninstallDisplayIcon={app}\framelet.exe
LicenseFile=..\..\LICENSE-MIT
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; A running recording must be finished by the user, never cut off.
CloseApplications=no

[Languages]
Name: "german"; MessagesFile: "compiler:Languages\German.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
; An update must not leave plugins behind that the new version does not ship.
Type: filesandordirs; Name: "{app}\gstreamer-1.0"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\Framelet"; Filename: "{app}\framelet.exe"
Name: "{autodesktop}\Framelet"; Filename: "{app}\framelet.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\framelet.exe"; Description: "{cm:LaunchProgram,Framelet}"; Flags: nowait postinstall skipifsilent
