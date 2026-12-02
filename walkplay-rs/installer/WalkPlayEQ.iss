; Inno Setup script: produces installer\Output\WalkPlayEQ-Setup.exe
#define AppVersion "0.1.1"

[Setup]
AppId={{6B0E5C9A-3F7D-4E2B-9C1A-57A2D4E8B301}
AppName=WalkPlay EQ
AppVersion={#AppVersion}
AppPublisher=WalkPlay EQ contributors
DefaultDirName={autopf}\WalkPlay EQ
DefaultGroupName=WalkPlay EQ
UninstallDisplayIcon={app}\WalkPlayEQ.exe
OutputBaseFilename=WalkPlayEQ-Setup-{#AppVersion}
SetupIconFile=..\assets\icon.ico
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
WizardStyle=modern

[Files]
Source: "..\target\release\WalkPlayEQ.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\WalkPlay EQ"; Filename: "{app}\WalkPlayEQ.exe"
Name: "{autodesktop}\WalkPlay EQ"; Filename: "{app}\WalkPlayEQ.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked

[Run]
Filename: "{app}\WalkPlayEQ.exe"; Description: "Launch WalkPlay EQ"; Flags: nowait postinstall skipifsilent
