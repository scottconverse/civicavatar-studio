; CivicAvatar Studio installer (Inno Setup 6 or later).
;
; Built by installer/build-release.ps1, which passes:
;   /DAppVersion=<x.y.z> /DStageDir=<stage folder> /DOutDir=<release folder>
;
; Per-user install, no admin prompt. Uninstalling removes the program folder
; only; the data in %LOCALAPPDATA%\CivicAvatar stays.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef StageDir
  #define StageDir "..\stage"
#endif
#ifndef OutDir
  #define OutDir "..\release"
#endif

[Setup]
; A fixed AppId keeps upgrades and uninstall in one entry. Do not change it.
AppId={{B6E1C0A2-7F3D-4A9B-8C2E-5D4F6A7B8C90}
AppName=CivicAvatar Studio
AppVersion={#AppVersion}
AppVerName=CivicAvatar Studio {#AppVersion}
VersionInfoVersion={#AppVersion}
VersionInfoProductName=CivicAvatar Studio
AppPublisher=CivicAvatar Studio
DefaultDirName={localappdata}\Programs\CivicAvatar Studio
DefaultGroupName=CivicAvatar Studio
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
LicenseFile={#StageDir}\LICENSE
OutputDir={#OutDir}
OutputBaseFilename=CivicAvatar-Studio-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=CivicAvatar Studio
UninstallDisplayIcon={app}\civic-avatar.exe
; The signed release embeds the separately signed Inno uninstaller.
#ifdef SignedRelease
SignedUninstaller=yes
SignedUninstallerDir={#SignedRelease}
#endif
SetupLogging=yes

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

; The launcher is a GUI-subsystem Rust binary that starts civic-avatar.exe with
; no console window, so no VBScript (removed from Windows) is needed.
[Icons]
Name: "{group}\CivicAvatar Studio"; Filename: "{app}\civic-avatar-launcher.exe"; WorkingDir: "{app}"; IconFilename: "{app}\civic-avatar.exe"
Name: "{group}\Uninstall CivicAvatar Studio"; Filename: "{uninstallexe}"
Name: "{autodesktop}\CivicAvatar Studio"; Filename: "{app}\civic-avatar-launcher.exe"; WorkingDir: "{app}"; IconFilename: "{app}\civic-avatar.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\civic-avatar-launcher.exe"; Description: "Start CivicAvatar Studio"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; The program folder only. %LOCALAPPDATA%\CivicAvatar is never touched.
Type: filesandordirs; Name: "{app}"

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
    MsgBox('CivicAvatar Studio has been removed.' + #13#10 + #13#10 +
      'Your presenters, clips and downloads in %LOCALAPPDATA%\CivicAvatar were kept. ' +
      'Delete that folder yourself if you want them gone.',
      mbInformation, MB_OK);
end;
