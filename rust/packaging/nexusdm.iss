; Nexus Download Manager 3.0 - Inno Setup installer (Standard)
; Requires compiled release binaries and browser extension zips in dist/.

#define MyAppName "Nexus Download Manager"
#ifndef MyAppVersion
  #define MyAppVersion "3.0.0"
#endif
#define MyAppPublisher "SebaG15"
#define MyAppExeName "nexusdm-gui.exe"

[Setup]
AppId={{6F0C4B7E-7C2A-4D31-9E28-5A7D3C1B9F40}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
OutputDir=..\dist
OutputBaseFilename=nexusdm-{#MyAppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\icons\nexusdm.ico
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
PrivilegesRequiredOverridesAllowed=dialog

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "Crear acceso directo en el escritorio"; GroupDescription: "Accesos directos:"; Flags: unchecked
Name: "browserhosts"; Description: "Registrar integración con navegadores (com.nexusdm.bridge)"; GroupDescription: "Navegadores:"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\nexusdm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\browser-extension\*"; DestDir: "{app}\browser-extension"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\nexusdm.exe"; Parameters: "install-browser-hosts"; Flags: runhidden waituntilterminated
Filename: "{app}\{#MyAppExeName}"; Description: "Iniciar {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\nexusdm.exe"; Parameters: "uninstall-browser-hosts"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterBrowserHosts"
