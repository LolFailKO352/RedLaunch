#ifndef AppVersion
  #define AppVersion "0.1.1"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\launcher-ui.exe"
#endif

[Setup]
AppId={{7A9B4C2D-6E1F-4F8B-9D3A-2C5E8F1A4B7D}
AppName=RedLaunch
AppVersion={#AppVersion}
AppPublisher=Deeemon
AppPublisherURL=https://github.com/LolFailKO352/RedLaunch
AppSupportURL=https://github.com/LolFailKO352/RedLaunch/issues
AppUpdatesURL=https://github.com/LolFailKO352/RedLaunch/releases
DefaultDirName={autopf}\RedLaunch
DefaultGroupName=RedLaunch
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputBaseFilename=RedLaunch-v{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\icons\redlaunch.ico
UninstallDisplayIcon={app}\RedLaunch.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "czech"; MessagesFile: "compiler:Languages\Czech.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "RedLaunch.exe"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RedLaunch"; Filename: "{app}\RedLaunch.exe"
Name: "{autodesktop}\RedLaunch"; Filename: "{app}\RedLaunch.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\RedLaunch.exe"; Description: "{cm:LaunchProgram,RedLaunch}"; Flags: nowait postinstall skipifsilent
