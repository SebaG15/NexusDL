; Aria2DM All-in-One Windows Installer (Inno Setup)
; Compilado en CI con: iscc /DAppVersion=2.0.0 packaging\windows_installer.iss

#ifndef AppVersion
  #define AppVersion "2.0.0"
#endif

[Setup]
AppId={{8D6B4A7E-3B2F-4E91-9A2C-7F8B5C1D2E3F}
AppName=Aria2DM
AppVersion={#AppVersion}
AppPublisher=Aria2DM Project
DefaultDirName={localappdata}\Programs\Aria2DM
DefaultGroupName=Aria2DM
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\release-artifacts
OutputBaseFilename=aria2dm-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
UninstallDisplayIcon={app}\aria2dm.exe

; Limpieza de binarios viejos de la app en actualizaciones. No toca datos
; personales: historial (LOCALAPPDATA\Aria2DM\aria2dm.db), sidecars de
; usuario (LOCALAPPDATA\Aria2DM\bin) ni descargas.
[InstallDelete]
Type: filesandordirs; Name: "{app}\_internal"
Type: filesandordirs; Name: "{app}\bin"
Type: filesandordirs; Name: "{app}\lib"
Type: filesandordirs; Name: "{app}\browser-extension"
Type: files; Name: "{app}\aria2dm.exe"
Type: files; Name: "{app}\aria2dm-gui.cmd"
Type: files; Name: "{app}\aria2dm-bridge.cmd"

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"
Name: "startup"; Description: "Start Aria2DM automatically with Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\dist\aria2dm\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Aria2DM"; Filename: "{app}\aria2dm-gui.cmd"; WorkingDir: "{app}"
Name: "{group}\Aria2DM CLI"; Filename: "{app}\aria2dm.exe"; WorkingDir: "{app}"
Name: "{group}\Browser Extension Folder"; Filename: "{app}\browser-extension"
Name: "{group}\Uninstall Aria2DM"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Aria2DM"; Filename: "{app}\aria2dm-gui.cmd"; WorkingDir: "{app}"; Tasks: desktopicon
Name: "{userstartup}\Aria2DM"; Filename: "{app}\aria2dm-gui.cmd"; WorkingDir: "{app}"; Tasks: startup

[Run]
Filename: "{app}\aria2dm.exe"; Parameters: "install-browser-hosts"; Flags: runhidden waituntilterminated
Filename: "{app}\aria2dm-gui.cmd"; Description: "Launch Aria2DM"; Flags: nowait postinstall skipifsilent shellexec

[UninstallRun]
Filename: "{app}\aria2dm.exe"; Parameters: "uninstall-browser-hosts"; Flags: runhidden waituntilterminated
