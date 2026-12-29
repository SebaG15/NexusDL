; Ultra Download Manager 3.0 - Inno Setup installer (Standard)
; Requires compiled release binaries and browser extension zips in dist/.

#define MyAppName "Ultra Download Manager"
#ifndef MyAppVersion
  #define MyAppVersion "3.0.0"
#endif
#define MyAppPublisher "SebaG15"
#define MyAppExeName "udm-gui.exe"

[Setup]
AppId={{6F0C4B7E-7C2A-4D31-9E28-5A7D3C1B9F40}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
OutputDir=..\dist
OutputBaseFilename=udm-{#MyAppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
PrivilegesRequiredOverridesAllowed=dialog

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "Crear acceso directo en el escritorio"; GroupDescription: "Accesos directos:"; Flags: unchecked
Name: "browserhosts"; Description: "Registrar integración con navegadores (com.udm.bridge)"; GroupDescription: "Navegadores:"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\udm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\browser-extension\*"; DestDir: "{app}\browser-extension"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\udm.exe"; Parameters: "install-browser-hosts"; Flags: runhidden waituntilterminated; Tasks: browserhosts
Filename: "{app}\{#MyAppExeName}"; Description: "Iniciar {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\udm.exe"; Parameters: "uninstall-browser-hosts"; Flags: runhidden waituntilterminated; RunOnceId: "UnregisterBrowserHosts"
