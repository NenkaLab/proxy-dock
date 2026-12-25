; RouteDock Windows installer (Inno Setup 6). Built by: python tools/build_rust.py
; which passes AppVersion, SourceDir (dist\rust\RouteDock), OutputDir and OutputName.
; Per-user install (no administrator): %LOCALAPPDATA%\Programs\RouteDock. Settings stay in %APPDATA%\RouteDock
; and are kept on uninstall.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist\rust\RouteDock"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist\release"
#endif
#ifndef OutputName
  #define OutputName "RouteDock-setup"
#endif

[Setup]
AppId={{6F1B7E2A-3C4D-4E8F-9A1B-2C3D4E5F6A7B}
AppName=RouteDock
AppVersion={#AppVersion}
AppVerName=RouteDock {#AppVersion}
AppPublisher=NenkaLab
AppPublisherURL=https://github.com/NenkaLab
DefaultDirName={autopf}\RouteDock
DefaultGroupName=RouteDock
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
; /ALLUSERS (used by the "Program Files" button) restarts setup as administrator
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
LicenseFile=..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
Compression=lzma2/ultra64
LZMAUseSeparateProcess=yes
LZMADictionarySize=1048576
LZMANumFastBytes=273
SolidCompression=yes
UninstallDisplayIcon={app}\RouteDock.exe
UninstallDisplayName=RouteDock
; running RouteDock / sing-box / hysteria lock files in {app}: close them (and kill them if they will not close)
CloseApplications=force
RestartApplications=no
; (numbers only: "4.1.0-rn" -> 4.1.0)
#if Pos("-", AppVersion) > 0
VersionInfoVersion={#Copy(AppVersion, 1, Pos("-", AppVersion) - 1)}
#else
VersionInfoVersion={#AppVersion}
#endif
ShowLanguageDialog=auto
; (RouteDock's files: .rdconf and the others)
ChangesAssociations=yes
; Inno Setup 6.7 turns on Windows' RedirectionGuard by default (Windows 11 / 10 22H2); on some Windows 10 PCs setup
; then would not start unless run in Windows 8 compatibility mode (which skips it). Per-user install: little to gain.
RedirectionGuard=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
; Inno Setup 6 has no Chinese: copies from its repository (tools\innosetup\README.md)
Name: "zh_CN"; MessagesFile: "innosetup\ChineseSimplified.isl"
Name: "zh_TW"; MessagesFile: "innosetup\ChineseTraditional.isl"

[CustomMessages]
en.DirProgramFiles=Program Files (all users)
en.StartMenuIcon=Create a Start menu shortcut
en.DirUser=AppData (this user only)
en.NeedAdmin=Installing to Program Files needs administrator rights.%n%nRestart setup as administrator?
en.RelaunchFailed=Could not restart setup as administrator. Right-click the setup file and choose 'Run as administrator'.
en.WaitApp=Waiting for RouteDock to close...
en.CloseApp=RouteDock is still running with administrator rights, so setup cannot replace its files.%n%nClose RouteDock and update? (Windows will ask for permission.)
en.AppRunning=RouteDock is still running. Quit it from its tray icon and run setup again.
ko.DirProgramFiles=Program Files (모든 사용자)
ko.StartMenuIcon=시작 메뉴에 바로 가기 만들기
ko.DirUser=AppData (현재 사용자만)
ko.NeedAdmin=Program Files에 설치하려면 관리자 권한이 필요합니다.%n%n관리자 권한으로 설치를 다시 시작할까요?
ko.RelaunchFailed=관리자 권한으로 설치를 다시 시작하지 못했습니다. 설치 파일을 마우스 오른쪽 버튼으로 클릭하고 '관리자 권한으로 실행'을 선택하세요.
ko.WaitApp=RouteDock이 종료되기를 기다리는 중...
ko.CloseApp=RouteDock이 관리자 권한으로 실행 중이라 파일을 바꿀 수 없습니다.%n%nRouteDock을 종료하고 업데이트할까요? (Windows가 권한을 묻습니다.)
ko.AppRunning=RouteDock이 아직 실행 중입니다. 트레이 아이콘에서 종료한 뒤 설치를 다시 실행하세요.
ja.DirProgramFiles=Program Files (すべてのユーザー)
ja.StartMenuIcon=スタート メニューにショートカットを作成する
ja.DirUser=AppData (現在のユーザーのみ)
ja.NeedAdmin=Program Files にインストールするには管理者権限が必要です。%n%n管理者としてセットアップを再起動しますか?
ja.RelaunchFailed=管理者としてセットアップを再起動できませんでした。セットアップ ファイルを右クリックし、「管理者として実行」を選んでください。
ja.WaitApp=RouteDock の終了を待っています...
ja.CloseApp=RouteDock が管理者権限で実行中のため、ファイルを置き換えられません。%n%nRouteDock を終了して更新しますか? (Windows が許可を求めます。)
ja.AppRunning=RouteDock がまだ実行中です。トレイ アイコンから終了し、セットアップをもう一度実行してください。
de.DirProgramFiles=Program Files (alle Benutzer)
de.StartMenuIcon=Verknüpfung im Startmenü erstellen
de.DirUser=AppData (nur dieser Benutzer)
de.NeedAdmin=Für die Installation in Program Files sind Administratorrechte nötig.%n%nSetup als Administrator neu starten?
de.RelaunchFailed=Setup konnte nicht als Administrator neu gestartet werden. Klicken Sie mit der rechten Maustaste auf die Setup-Datei und wählen Sie „Als Administrator ausführen“.
de.WaitApp=Warten, bis RouteDock beendet ist...
de.CloseApp=RouteDock läuft noch mit Administratorrechten, daher kann Setup seine Dateien nicht ersetzen.%n%nRouteDock beenden und aktualisieren? (Windows fragt nach der Berechtigung.)
de.AppRunning=RouteDock läuft noch. Beenden Sie es über das Symbol im Infobereich und starten Sie Setup erneut.
fr.DirProgramFiles=Program Files (tous les utilisateurs)
fr.StartMenuIcon=Créer un raccourci dans le menu Démarrer
fr.DirUser=AppData (cet utilisateur)
fr.NeedAdmin=L'installation dans Program Files nécessite des droits administrateur.%n%nRelancer l'installation en tant qu'administrateur ?
fr.RelaunchFailed=Impossible de relancer l'installation en tant qu'administrateur. Faites un clic droit sur le fichier d'installation et choisissez « Exécuter en tant qu'administrateur ».
fr.WaitApp=En attente de la fermeture de RouteDock...
fr.CloseApp=RouteDock s'exécute encore avec des droits administrateur : l'installation ne peut pas remplacer ses fichiers.%n%nFermer RouteDock et mettre à jour ? (Windows demandera l'autorisation.)
fr.AppRunning=RouteDock est toujours en cours d'exécution. Quittez-le depuis son icône de la zone de notification et relancez l'installation.
es.DirProgramFiles=Program Files (todos los usuarios)
es.StartMenuIcon=Crear un acceso directo en el menú Inicio
es.DirUser=AppData (solo este usuario)
es.NeedAdmin=Instalar en Program Files requiere permisos de administrador.%n%n¿Reiniciar la instalación como administrador?
es.RelaunchFailed=No se pudo reiniciar la instalación como administrador. Haz clic derecho en el archivo de instalación y elige «Ejecutar como administrador».
es.WaitApp=Esperando a que RouteDock se cierre...
es.CloseApp=RouteDock sigue ejecutándose con permisos de administrador, así que la instalación no puede reemplazar sus archivos.%n%n¿Cerrar RouteDock y actualizar? (Windows pedirá permiso.)
es.AppRunning=RouteDock sigue en ejecución. Ciérralo desde su icono de la bandeja y vuelve a ejecutar la instalación.
zh_CN.DirProgramFiles=Program Files (所有用户)
zh_CN.StartMenuIcon=在开始菜单中创建快捷方式
zh_CN.DirUser=AppData (仅当前用户)
zh_CN.NeedAdmin=安装到 Program Files 需要管理员权限。%n%n以管理员身份重新启动安装程序?
zh_CN.RelaunchFailed=无法以管理员身份重新启动安装程序。请右键单击安装文件并选择“以管理员身份运行”。
zh_CN.WaitApp=正在等待 RouteDock 退出...
zh_CN.CloseApp=RouteDock 仍以管理员权限运行，安装程序无法替换其文件。%n%n关闭 RouteDock 并更新?(Windows 会请求权限。)
zh_CN.AppRunning=RouteDock 仍在运行。请从托盘图标退出它，然后重新运行安装程序。
zh_TW.DirProgramFiles=Program Files (所有使用者)
zh_TW.StartMenuIcon=在開始功能表中建立捷徑
zh_TW.DirUser=AppData (僅目前使用者)
zh_TW.NeedAdmin=安裝到 Program Files 需要系統管理員權限。%n%n以系統管理員身分重新啟動安裝程式?
zh_TW.RelaunchFailed=無法以系統管理員身分重新啟動安裝程式。請在安裝檔案上按滑鼠右鍵，然後選擇「以系統管理員身分執行」。
zh_TW.WaitApp=正在等待 RouteDock 結束...
zh_TW.CloseApp=RouteDock 仍以系統管理員權限執行，安裝程式無法取代其檔案。%n%n關閉 RouteDock 並更新?(Windows 會要求權限。)
zh_TW.AppRunning=RouteDock 仍在執行。請從系統匣圖示結束它，然後重新執行安裝程式。

[Tasks]
Name: "startmenuicon"; Description: "{cm:StartMenuIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; files of an older version that the new one no longer ships (the Python app's runtime)
Type: filesandordirs; Name: "{app}\_internal"
; the programs and shortcuts under the app's name up to 4.1.0 (the same AppId: setup installs over it)
Type: files; Name: "{app}\ProxyDock.exe"
Type: files; Name: "{app}\proxydock-ui.exe"
Type: files; Name: "{app}\proxydock-ctl.exe"
Type: files; Name: "{app}\proxydock-update.exe"
Type: files; Name: "{autoprograms}\ProxyDock.lnk"
Type: files; Name: "{autodesktop}\ProxyDock.lnk"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Registry]
; RouteDock's files (settings, a profile, a snippet, a prefab) open with RouteDock, which shows them and asks; the app
; (their icons: app/app.rc) writes the same after an update in place, which does not run setup (core/src/platform.rs register_file_type)
Root: HKA; Subkey: "Software\Classes\.rdconf"; ValueType: string; ValueName: ""; ValueData: "RouteDock.Settings"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\RouteDock.Settings"; ValueType: string; ValueName: ""; ValueData: "RouteDock settings"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\RouteDock.Settings\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"",-7"
Root: HKA; Subkey: "Software\Classes\RouteDock.Settings\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.rdprofile"; ValueType: string; ValueName: ""; ValueData: "RouteDock.Profile"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\RouteDock.Profile"; ValueType: string; ValueName: ""; ValueData: "RouteDock profile"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\RouteDock.Profile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"",-8"
Root: HKA; Subkey: "Software\Classes\RouteDock.Profile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.rdsnippet"; ValueType: string; ValueName: ""; ValueData: "RouteDock.Snippet"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\RouteDock.Snippet"; ValueType: string; ValueName: ""; ValueData: "RouteDock snippet"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\RouteDock.Snippet\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"",-9"
Root: HKA; Subkey: "Software\Classes\RouteDock.Snippet\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.rdprefab"; ValueType: string; ValueName: ""; ValueData: "RouteDock.Prefab"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\RouteDock.Prefab"; ValueType: string; ValueName: ""; ValueData: "RouteDock prefab"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\RouteDock.Prefab\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"",-10"
Root: HKA; Subkey: "Software\Classes\RouteDock.Prefab\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\RouteDock.exe"" ""%1"""

[Icons]
Name: "{autoprograms}\RouteDock"; Filename: "{app}\RouteDock.exe"; Tasks: startmenuicon
Name: "{autodesktop}\RouteDock"; Filename: "{app}\RouteDock.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\RouteDock.exe"; Description: "{cm:LaunchProgram,RouteDock}"; Flags: nowait postinstall skipifsilent
; in-app update (RouteDock runs setup with /SILENT ... /RELAUNCH=1, routedock/update.py): start the new version again,
; as the user who started setup (not the administrator of an /ALLUSERS install)
Filename: "{app}\RouteDock.exe"; Flags: nowait runasoriginaluser; Check: RelaunchRequested

[UninstallDelete]
; left by in-place updates (routedock-update.exe renames a running program to <name>.old before replacing it)
Type: files; Name: "{app}\*.old"
Type: files; Name: "{app}\*.old-new"
Type: files; Name: "{app}\bin\windows-amd64\*.old"
Type: files; Name: "{app}\bin\windows-amd64\*.old-new"

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /T /IM RouteDock.exe"; Flags: runhidden; RunOnceId: "StopRouteDock"

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

  GENERIC_WRITE = $40000000;
  OPEN_EXISTING = 3;
  EVENT_MODIFY_STATE = 2;

var
  Relaunching: Boolean;

function CreateFile(Name: String; Access, Share, Security, Disposition, Flags, Template: Cardinal): THandle;
  external 'CreateFileW@kernel32.dll stdcall';
function OpenEvent(Access: Cardinal; Inherit: BOOL; Name: String): THandle; external 'OpenEventW@kernel32.dll stdcall';
function SetEvent(Event: THandle): BOOL; external 'SetEvent@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL; external 'CloseHandle@kernel32.dll stdcall';

{ a program of the install folder is running: its file cannot be opened for writing (a missing file is not in use) }
function FileInUse(Path: String): Boolean;
var
  H: THandle;
begin
  Result := False;
  if not FileExists(Path) then
    Exit;
  H := CreateFile(Path, GENERIC_WRITE, 7, 0, OPEN_EXISTING, 0, 0);
  if (H = 0) or (H = THandle(-1)) then
    Result := True
  else
    CloseHandle(H);
end;

function AppInUse: Boolean;
var
  Bin: String;
begin
  Bin := ExpandConstant('{app}\bin\windows-amd64\');
  Result := FileInUse(ExpandConstant('{app}\RouteDock.exe')) or FileInUse(ExpandConstant('{app}\routedock-ui.exe')) or
    FileInUse(ExpandConstant('{app}\ProxyDock.exe')) or FileInUse(ExpandConstant('{app}\proxydock-ui.exe')) or
    FileInUse(Bin + 'sing-box.exe') or FileInUse(Bin + 'hysteria.exe');
end;

{ RouteDock (ProxyDock 3.8 and later) quits cleanly when this event is set (main.rs quit_event_name builds the same
  name); False: no such program runs }
function AskToQuit(Event: String): Boolean;
var
  Name: String;
  H: THandle;
begin
  Name := Lowercase(RemoveBackslash(ExpandConstant('{app}')));
  StringChangeEx(Name, '\', '/', True);
  H := OpenEvent(EVENT_MODIFY_STATE, False, 'Local\' + Event + ':' + Name);
  Result := (H <> 0) and (H <> THandle(-1));
  if Result then
  begin
    SetEvent(H);
    CloseHandle(H);
  end;
end;

function AskAppToQuit: Boolean;
var
  Old: Boolean;
begin
  Old := AskToQuit('ProxyDockQuit');
  Result := AskToQuit('RouteDockQuit') or Old;
end;

{ up to Seconds for the install folder's programs to end, asking RouteDock to quit every second }
function WaitUntilFree(Seconds: Integer): Boolean;
var
  I: Integer;
begin
  for I := 0 to Seconds * 4 do
  begin
    Result := not AppInUse;
    if Result then
      Exit;
    if I mod 4 = 0 then
      AskAppToQuit;
    Sleep(250);
  end;
end;

{ close the install folder's programs with PowerShell; as administrator (Windows asks first) for what runs elevated.
  Through Exec and a script file: ShellExec here (before the copy) made the copy fail later ("Out of memory"), so the
  script elevates itself (Start-Process -Verb RunAs). }
function CloseApp(Elevated: Boolean): Boolean;
var
  Code: Integer;
  Script, Params: String;
begin
  Script := ExpandConstant('{tmp}\close-routedock.ps1');
  SaveStringToFile(Script,
    'param([string]$Dir, [switch]$Admin)' + #13#10 +
    'if ($Admin) {' + #13#10 +
    '  try { $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList @(' +
      '''-NoProfile'', ''-ExecutionPolicy'', ''Bypass'', ''-File'', "`"$PSCommandPath`"", ''-Dir'', "`"$Dir`"")' +
      '; exit $p.ExitCode } catch { exit 1223 }' + #13#10 +
    '}' + #13#10 +
    '$Dir = $Dir.TrimEnd(''\'') + ''\''' + #13#10 +
    'Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($Dir, ''OrdinalIgnoreCase'') } | ' +
      'Stop-Process -Force -ErrorAction SilentlyContinue' + #13#10, False);
  Params := '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + Script + '" -Dir "' +
    RemoveBackslash(ExpandConstant('{app}')) + '"';
  if Elevated then
    Params := Params + ' -Admin';
  { (64-bit PowerShell: in the 32-bit one, setup's own kind, a 64-bit process has no Path) }
  Result := Exec(ExpandConstant('{sysnative}\WindowsPowerShell\v1.0\powershell.exe'), Params, '', SW_HIDE,
    ewWaitUntilTerminated, Code) and (Code = 0);
  Log(Format('Closing RouteDock (elevated: %d): exit code %d', [Ord(Elevated), Code]));
end;

{ Before anything is copied (Restart Manager's own close comes later and cannot close a program running as
  administrator: the copy then failed and setup rolled back). RouteDock 3.8+ quits cleanly when asked; an older one is
  closed; its elevated TUN / direct-line helper then stops its VMs and ends by itself. What still runs (RouteDock
  started as administrator) is closed as administrator if the user agrees (Yes is also a silent in-app update's
  answer). Otherwise setup stops here with nothing changed. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Desc: String;
begin
  Result := '';
  if not AppInUse then
    Exit;
  Log('RouteDock is running: asking it to quit');
  Desc := WizardForm.PageDescriptionLabel.Caption;
  WizardForm.PageDescriptionLabel.Caption := CustomMessage('WaitApp');
  if not (AskAppToQuit and WaitUntilFree(10)) then
  begin
    CloseApp(False);
    if not WaitUntilFree(30) then
    begin
      Log('RouteDock did not end: offering to close it as administrator');
      if SuppressibleMsgBox(CustomMessage('CloseApp'), mbConfirmation, MB_YESNO, IDYES) = IDYES then
        if CloseApp(True) then
          WaitUntilFree(15);
    end;
  end;
  WizardForm.PageDescriptionLabel.Caption := Desc;
  if AppInUse then
    Result := CustomMessage('AppRunning');
end;

function RelaunchRequested: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:RELAUNCH|0}') = '1');
end;

function ProgramFilesDir: String;
begin
  Result := ExpandConstant('{commonpf}\RouteDock');
end;

function UserDir: String;
begin
  Result := ExpandConstant('{userpf}\RouteDock');
end;

function IsUnder(Path, Base: String): Boolean;
begin
  Path := Lowercase(AddBackslash(Path));
  Base := Lowercase(AddBackslash(Base));
  Result := Copy(Path, 1, Length(Base)) = Base;
end;

{ start setup again with /ALLUSERS: Inno Setup asks for administrator rights itself (UAC), so the
  "launch RouteDock" checkbox at the end still runs the app as the normal user.
  Through "cmd /c start": starting the setup file directly from here (ShellExec or Exec) fails with
  error 5 (access denied) while this setup is running. }
procedure RelaunchAsAdmin(Dir: String);
var
  Code: Integer;
begin
  if MsgBox(CustomMessage('NeedAdmin'), mbConfirmation, MB_YESNO) <> IDYES then
    Exit;
  if Exec(ExpandConstant('{cmd}'), '/c start "" "' + ExpandConstant('{srcexe}') + '" /ALLUSERS /LANG=' + ActiveLanguage +
          ' /DIR="' + Dir + '"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
  begin
    Relaunching := True;
    WizardForm.Close;
  end
  else
    MsgBox(CustomMessage('RelaunchFailed') + #13#10#13#10 + SysErrorMessage(Code), mbError, MB_OK);
end;

procedure ProgramFilesClick(Sender: TObject);
begin
  if IsAdminInstallMode then
    WizardForm.DirEdit.Text := ProgramFilesDir
  else
    RelaunchAsAdmin(ProgramFilesDir);
end;

procedure UserClick(Sender: TObject);
begin
  WizardForm.DirEdit.Text := UserDir;
end;

procedure InitializeWizard;
var
  Pf, User: TNewButton;
  W: Integer;
begin
  { two buttons under "Browse...", right-aligned with it }
  W := WizardForm.DirBrowseButton.Width;
  if W < ScaleX(190) then
    W := ScaleX(190);
  Pf := TNewButton.Create(WizardForm);
  Pf.Parent := WizardForm.DirBrowseButton.Parent;
  Pf.Caption := CustomMessage('DirProgramFiles');
  Pf.Width := W;
  Pf.Height := WizardForm.DirBrowseButton.Height;
  Pf.Left := WizardForm.DirBrowseButton.Left + WizardForm.DirBrowseButton.Width - W;
  Pf.Top := WizardForm.DirBrowseButton.Top + WizardForm.DirBrowseButton.Height + ScaleY(8);
  Pf.OnClick := @ProgramFilesClick;
  User := TNewButton.Create(WizardForm);
  User.Parent := Pf.Parent;
  User.Caption := CustomMessage('DirUser');
  User.Width := W;
  User.Height := Pf.Height;
  User.Left := Pf.Left;
  User.Top := Pf.Top + Pf.Height + ScaleY(6);
  User.OnClick := @UserClick;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  { a folder under Program Files typed or browsed by hand: same as the button }
  if (CurPageID = wpSelectDir) and not IsAdminInstallMode and
     (IsUnder(WizardDirValue, ExpandConstant('{commonpf64}')) or IsUnder(WizardDirValue, ExpandConstant('{commonpf32}'))) then
  begin
    RelaunchAsAdmin(WizardDirValue);
    Result := False;
  end;
end;

procedure CancelButtonClick(CurPageID: Integer; var Cancel, Confirm: Boolean);
begin
  if Relaunching then
    Confirm := False;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Cmd: String;
begin
  { remove "start at login" only if it points at this installation }
  if (CurUninstallStep = usUninstall) and RegQueryStringValue(HKCU, RunKey, 'RouteDock', Cmd) then
    if Pos(Lowercase(ExpandConstant('{app}')), Lowercase(Cmd)) > 0 then
      RegDeleteValue(HKCU, RunKey, 'RouteDock');
end;
