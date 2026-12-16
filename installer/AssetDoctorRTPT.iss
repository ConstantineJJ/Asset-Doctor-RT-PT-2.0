; ADR-0076 P9.4 (owner 2026-12-10: an installer and the zip).
; Per-user install into %LOCALAPPDATA%\Programs\AssetDoctorRTPT: no
; administrator rights, and the updater (ADR-0049) can replace the program
; files. The program keeps its own files in {app}\data (ADR-0076 P9.1); the
; uninstaller removes them only when the owner says so.
;
; Build (CI, after "Package program folder"):
;   ISCC /DAppVersion=2.22.0 /DSourceDir=..\dist\AssetDoctorRTPT /DOutputDir=..\release installer\AssetDoctorRTPT.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\AssetDoctorRTPT"
#endif
#ifndef OutputDir
  #define OutputDir "..\release"
#endif
#define AppName "Asset Doctor RT-PT"
#define AppExe "AssetDoctorRTPT.exe"

[Setup]
AppId={{FAD24845-5FE6-40B0-9EE5-391FE19FDA4C}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=ConstantineJJ
AppPublisherURL=https://github.com/ConstantineJJ/Asset-Doctor-RT-PT-2.0
DefaultDirName={localappdata}\Programs\AssetDoctorRTPT
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=AssetDoctorRTPT-Setup-{#AppVersion}
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
ChangesAssociations=yes
LicenseFile={#SourceDir}\LICENSE

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "Ярлык на рабочем столе"; Flags: unchecked
Name: "openwith"; Description: "Добавить в «Открыть с помощью» для файлов .glb"

[Files]
; Only the program: the owner's data folder is never part of a package.
Source: "{#SourceDir}\*"; DestDir: "{app}"; Excludes: "data\*"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; «Открыть с помощью» for .glb (the default program for .glb is not taken).
Root: HKCU; Subkey: "Software\Classes\AssetDoctorRTPT.glb"; ValueType: string; ValueData: "GLB-модель (Asset Doctor RT-PT)"; Flags: uninsdeletekey; Tasks: openwith
Root: HKCU; Subkey: "Software\Classes\AssetDoctorRTPT.glb\DefaultIcon"; ValueType: string; ValueData: "{app}\{#AppExe},0"; Tasks: openwith
Root: HKCU; Subkey: "Software\Classes\AssetDoctorRTPT.glb\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" --open ""%1"""; Tasks: openwith
Root: HKCU; Subkey: "Software\Classes\.glb\OpenWithProgids"; ValueType: string; ValueName: "AssetDoctorRTPT.glb"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith
Root: HKCU; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".glb"; ValueData: ""; Flags: uninsdeletekey; Tasks: openwith

[Run]
Filename: "{app}\{#AppExe}"; Description: "Запустить {#AppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Files a later update brought in (the updater copies new files too).
Type: files; Name: "{app}\*.exe"
Type: files; Name: "{app}\LICENSE"
Type: filesandordirs; Name: "{app}\assets"

[Code]
// The data folder (settings, keys, history, logs, automatic copies) stays
// unless the owner asks to remove it; a silent uninstall keeps it.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    Data := ExpandConstant('{app}\data');
    if DirExists(Data) and not UninstallSilent then
      if MsgBox('Удалить также настройки, журналы и автосохранения программы (папка data)?' + #13#10 +
                'Если оставить, они пригодятся при повторной установке.',
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Data, True, True, True);
    RemoveDir(ExpandConstant('{app}'));
  end;
end;
