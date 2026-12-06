#ifndef AppVersion
  #error AppVersion must be supplied by build.ps1
#endif
#ifndef PayloadDir
  #error PayloadDir must be supplied by build.ps1
#endif

[Setup]
AppId=GrandHonor
AppName=GrandHonor
AppVersion={#AppVersion}
AppVerName=GrandHonor {#AppVersion}
AppPublisher=GrandHonor
DefaultDirName={commonpf64}\GrandHonor
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
DisableReadyPage=no
UsePreviousAppDir=no
; The wizard asks for its language first (preselected from Windows); GrandHonor then uses it too.
ShowLanguageDialog=yes
LanguageDetectionMethod=uilanguage
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
UninstallDisplayName=GrandHonor
UninstallDisplayIcon={app}\GrandHonor.ico
UninstallFilesDir={app}
; GrandHonor's own processes are closed by CloseRunningHost (twice: before preparing and right
; before copying, since a browser restarts its native helpers). Restart Manager would wait for
; these windowless helpers to answer before it forced them, which looked like a hang.
CloseApplications=no
CloseApplicationsFilter=*.exe
RestartApplications=no
Compression=lzma2/ultra64
SolidCompression=yes
LZMANumFastBytes=273
OutputDir=..\dist
OutputBaseFilename=GrandHonor-Setup-x64
SetupIconFile=..\Assets\GrandHonor.ico
WizardStyle=modern dynamic windows11 includetitlebar hidebevels
; Windows 11 window backgrounds (the Mica base tones of the light and dark themes).
WizardBackColor=#F3F3F3
WizardBackColorDynamicDark=#202020
WizardSizePercent=108,104
#ifdef BrandDir
WizardImageFile={#BrandDir}\hero-light.png
WizardImageFileDynamicDark={#BrandDir}\hero-dark.png
WizardSmallImageFile={#BrandDir}\mark-light.png
WizardSmallImageFileDynamicDark={#BrandDir}\mark-dark.png
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "chinese"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Messages]
english.WelcomeLabel1=GrandHonor {#AppVersion}
russian.WelcomeLabel1=GrandHonor {#AppVersion}
chinese.WelcomeLabel1=GrandHonor {#AppVersion}
english.WelcomeLabel2=A light, ad-free replacement for HONOR PC Manager: sensors, power modes, charge limits, keyboard light, touchpad gestures and Fn keys, from the Windows tray.%n%nGrandHonor will be installed in Program Files. Setup works offline.
russian.WelcomeLabel2=Лёгкая замена HONOR PC Manager без рекламы: датчики, режимы питания, лимиты заряда, подсветка, жесты тачпада и клавиши Fn — из трея Windows.%n%nGrandHonor будет установлен в Program Files. Подключение к интернету не требуется.
chinese.WelcomeLabel2=轻量、无广告的荣耀电脑管家替代品：传感器、电源模式、充电上限、键盘背光、触控板手势和 Fn 键，都在 Windows 托盘中。%n%nGrandHonor 将安装到 Program Files，无需联网。
english.ConfirmUninstall=Remove GrandHonor from this PC? Your settings will be kept unless you choose to clear them.
russian.ConfirmUninstall=Удалить GrandHonor с этого компьютера? Настройки сохранятся, если вы не выберете их очистку.
chinese.ConfirmUninstall=从此电脑中删除 GrandHonor？除非选择清除，否则设置会保留。

[CustomMessages]
english.StartupTask=Start GrandHonor with Windows (recommended: Fn keys, touchpad gestures and charge limits work only while it runs)
chinese.StartupTask=随 Windows 启动 GrandHonor（推荐：Fn 键、触控板手势和充电上限仅在其运行时有效）
russian.StartupTask=Запускать GrandHonor вместе с Windows (рекомендуется: клавиши Fn, жесты тачпада и лимиты заряда работают, только пока он запущен)
english.ShortcutComment=Fn keys, sensors, power and battery for HONOR MagicBook
chinese.ShortcutComment=荣耀 MagicBook 的 Fn 键、传感器、电源与电池
russian.ShortcutComment=Клавиши Fn, датчики, питание и батарея для HONOR MagicBook
english.StartupStatus=Registering GrandHonor to start with Windows...
russian.StartupStatus=Включение автозапуска GrandHonor...
chinese.StartupStatus=正在设置 GrandHonor 随 Windows 启动...
english.LanguageStatus=Setting GrandHonor's language...
russian.LanguageStatus=Установка языка GrandHonor...
chinese.LanguageStatus=正在设置 GrandHonor 的语言...

[Tasks]
Name: "startup"; Description: "{cm:StartupTask}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#PayloadDir}\GrandHonor.exe"; DestDir: "{app}"; Flags: ignoreversion; Check: CopyHost
Source: "{#PayloadDir}\GrandHonor.Panel.exe"; DestDir: "{app}"; Flags: ignoreversion; Check: CopyPanel
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Excludes: "GrandHonor.exe,GrandHonor.Panel.exe"; Flags: ignoreversion recursesubdirs skipifsourcedoesntexist

[Icons]
; The shortcuts run the panel executable with normal rights: it asks the running GrandHonor to
; open its panel, or starts it through its sign-in task, so no UAC prompt appears.
; Shortcut names carry the version; the AppUserModelID matches the one GrandHonor.exe sets,
; so Windows ties notifications, Start search and taskbar pins to this app.
Name: "{commonprograms}\GrandHonor {#AppVersion}"; Filename: "{app}\GrandHonor.Panel.exe"; Parameters: "--open"; WorkingDir: "{app}"; IconFilename: "{app}\GrandHonor.ico"; AppUserModelID: "GrandHonor.App"; Comment: "{cm:ShortcutComment}"
Name: "{autodesktop}\GrandHonor {#AppVersion}"; Filename: "{app}\GrandHonor.Panel.exe"; Parameters: "--open"; WorkingDir: "{app}"; IconFilename: "{app}\GrandHonor.ico"; AppUserModelID: "GrandHonor.App"; Comment: "{cm:ShortcutComment}"; Tasks: desktopicon

[Registry]
; App Paths: Windows Search and Win+R find "GrandHonor" whatever the shortcut is called.
Root: HKLM; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\GrandHonor.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\GrandHonor.exe"; Flags: uninsdeletekey
Root: HKLM; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\GrandHonor.exe"; ValueType: string; ValueName: "Path"; ValueData: "{app}"

[InstallDelete]
; Shortcuts of earlier versions (their names contain the old version number).
Type: files; Name: "{commonprograms}\GrandHonor*.lnk"
Type: files; Name: "{app}\GrandHonor*.lnk"
Type: files; Name: "{autodesktop}\GrandHonor*.lnk"
; The Intel video layer of earlier test builds is no longer shipped.
Type: files; Name: "{app}\GrandHonor.VideoHost.json"
; Earlier versions embedded the Inter font and shipped its licence.
Type: files; Name: "{app}\Inter-OFL.txt"

[Run]
; The language chosen for setup becomes GrandHonor's own (not on a silent update from the panel).
Filename: "{app}\GrandHonor.exe"; Parameters: "--set-language {code:AppLanguage}"; WorkingDir: "{app}"; StatusMsg: "{cm:LanguageStatus}"; Check: not WizardSilent; Flags: runhidden waituntilterminated
Filename: "{app}\GrandHonor.exe"; Parameters: "--install-privileged-tasks"; WorkingDir: "{app}"; Tasks: startup; StatusMsg: "{cm:StartupStatus}"; Flags: runhidden waituntilterminated
Filename: "{app}\GrandHonor.exe"; Description: "{cm:LaunchProgram,GrandHonor}"; Flags: runascurrentuser nowait postinstall skipifsilent

[Code]
const
  AppReg = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\GrandHonor_is1';
  WM_CLOSE = $0010;

var
  InstalledVersion: String;
  VersionOrder: Integer;
  OperationPage: TInputOptionWizardPage;
  Removed: Boolean;
  { The uninstall progress form is already destroyed at usPostUninstall, so the completion
    dialog keeps its own copy of the logo (taken while the form still exists). }
  UninstallLogo: TBitmap;
  RemovalRecoverySucceeded: Boolean;

function GetFileAttributes(FileName: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function FindWindowEx(Parent, ChildAfter: HWND; ClassName, WindowName: String): HWND;
  external 'FindWindowExW@user32.dll stdcall';

function PostMessageWnd(Wnd: HWND; Msg: LongWord; WParam, LParam: LongInt): BOOL;
  external 'PostMessageW@user32.dll stdcall';

function GetWindowProcessId(Wnd: HWND; var ProcessId: Cardinal): Cardinal;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function OpenWindowProcess(Access: Cardinal; Inherit: BOOL; ProcessId: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function ProcessImage(Process: THandle; Flags: Cardinal; Buffer: String; var Size: Cardinal): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function CloseProcessHandle(Process: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

function GetWindowsAccent(var Color: LongWord; var OpaqueBlend: LongBool): Integer;
  external 'DwmGetColorizationColor@dwmapi.dll stdcall';

const
  TEXT_FACE = 'Segoe UI Variable Text';
  TITLE_FACE = 'Segoe UI Variable Display Semibold';

{ Windows 11 type: Segoe UI Variable Text for text, its Display Semibold cut for titles. }
procedure ApplyType(Body: TFont; Title: TFont; Page: TFont);
begin
  Body.Name := TEXT_FACE;
  if Title <> nil then begin
    Title.Name := TITLE_FACE;
    Title.Style := Title.Style - [fsBold];
  end;
  if Page <> nil then begin
    Page.Name := TITLE_FACE;
    Page.Style := Page.Style - [fsBold];
  end;
end;

function DarkApps: Boolean;
var
  Light: LongWord;
begin
  Light := 1;
  RegQueryDWordValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Themes\Personalize', 'AppsUseLightTheme', Light);
  Result := Light = 0;
end;

{ The accent chosen in Windows, in the shade Windows 11 uses for its own controls:
  AccentPalette holds eight RGBA colours from Light3 to Dark3; Light2 on dark, Dark1 on light. }
function WindowsAccent(DefaultColor: TColor): TColor;
var
  Palette: AnsiString;
  Color: LongWord;
  Ignored: LongBool;
  At: Integer;
begin
  Result := DefaultColor;
  if RegQueryBinaryValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Explorer\Accent', 'AccentPalette', Palette)
    and (Length(Palette) >= 32) then begin
    if DarkApps then At := 5 else At := 17;
    Result := Ord(Palette[At]) or (Ord(Palette[At + 1]) shl 8) or (Ord(Palette[At + 2]) shl 16);
    Exit;
  end;
  if RegQueryDWordValue(HKCU, 'Software\Microsoft\Windows\DWM', 'AccentColor', Color) then
    Color := ((Color and 255) shl 16) or (Color and $FF00) or ((Color shr 16) and 255)
  else if GetWindowsAccent(Color, Ignored) < 0 then Exit
  else Color := Color and $FFFFFF;
  { Colour is 0xRRGGBB here; TColor is 0xBBGGRR. }
  Result := ((Color shr 16) and 255) or (Color and $FF00) or ((Color and 255) shl 16);
end;

function AppLanguage(Param: String): String;
begin
  if ActiveLanguage = 'russian' then Result := 'ru'
  else if ActiveLanguage = 'chinese' then Result := 'zh'
  else Result := 'en';
end;

function Local(const Ru, En, Zh: String): String;
begin
  if ActiveLanguage = 'russian' then Result := Ru
  else if ActiveLanguage = 'chinese' then Result := Zh
  else Result := En;
end;

function FixedRoot: String;
begin
  Result := ExpandConstant('{commonpf64}\GrandHonor');
end;

function InstalledHostWindow: HWND;
var
  Wnd: HWND;
  Process: THandle;
  ProcessId, Size: Cardinal;
  Image: String;
begin
  Result := 0;
  Wnd := FindWindowEx(0, 0, 'GrandHonorHostWindow', '');
  while Wnd <> 0 do begin
    ProcessId := 0;
    if (GetWindowProcessId(Wnd, ProcessId) <> 0) and (ProcessId <> 0) then begin
      Process := OpenWindowProcess($1000, False, ProcessId);
      if Process <> 0 then begin
        try
          Size := 32768;
          SetLength(Image, Size);
          if ProcessImage(Process, 0, Image, Size) then begin
            SetLength(Image, Size);
            if CompareText(Image, FixedRoot + '\GrandHonor.exe') = 0 then begin
              Result := Wnd;
              Exit;
            end;
          end;
        finally
          CloseProcessHandle(Process);
        end;
      end;
    end;
    Wnd := FindWindowEx(0, Wnd, 'GrandHonorHostWindow', '');
  end;
end;

function CloseRunningHost: Boolean;
var
  Wnd: HWND;
  Retries, Code: Integer;
  WasRunning: Boolean;
  AppDir: String;
begin
  Retries := 0;
  Wnd := InstalledHostWindow;
  WasRunning := Wnd <> 0;
  while (Wnd <> 0) and (Retries < 10) do begin
    PostMessageWnd(Wnd, WM_CLOSE, 0, 0);
    Sleep(200);
    Wnd := InstalledHostWindow;
    Retries := Retries + 1;
  end;
  { The window goes first; the process then saves and ends (2.5.3 and later within 5 s).
    GrandHonor 2.5.2 and earlier could hang after the window closed, keeping its files in
    use, so whatever is left of GrandHonor is ended. }
  if WasRunning then Sleep(1500);
  // Only the copy installed here: a portable copy elsewhere keeps running.
  { Exact folder match, quotes doubled for PowerShell. }
  AppDir := FixedRoot;
  StringChangeEx(AppDir, '''', '''''', True);
  { 64-bit PowerShell: a 32-bit one cannot read the path of GrandHonor's 64-bit processes
    and would end none of them. }
  Result := Exec(ExpandConstant('{sysnative}\WindowsPowerShell\v1.0\powershell.exe'), '-NoProfile -NonInteractive -Command "try { Get-Process GrandHonor,GrandHonor.Panel,GrandHonor.Video -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ([IO.Path]::GetDirectoryName($_.Path) -eq ''' + AppDir + ''') } | Stop-Process -Force -ErrorAction Stop } catch { exit 1 }; exit 0"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
  Log('Closing GrandHonor processes in ' + AppDir + ': exit code ' + IntToStr(Code));
end;

function CloseFailure: String;
begin
  Result := Local('Не удалось закрыть установленный GrandHonor. Завершите его и повторите попытку.',
    'Could not close the installed GrandHonor. Quit it and try again.',
      '无法关闭已安装的 GrandHonor。请退出后重试。');
end;

function InitializeSetup: Boolean;
var
  Existing, FileVersion, Target: Int64;
  FileVersionText: String;
begin
  Result := True;
  VersionOrder := -1;
  RegQueryStringValue(HKLM64, AppReg, 'DisplayVersion', InstalledVersion);
  Existing := 0;
  StrToVersion(InstalledVersion, Existing);
  if GetVersionNumbersString(FixedRoot + '\GrandHonor.exe', FileVersionText) and
    StrToVersion(FileVersionText, FileVersion) and (ComparePackedVersion(FileVersion, Existing) > 0) then begin
    InstalledVersion := FileVersionText;
    Existing := FileVersion;
  end;
  if InstalledVersion = '' then Exit;
  if not StrToVersion('{#AppVersion}', Target) then begin
    Result := False;
    Exit;
  end;
  VersionOrder := ComparePackedVersion(Existing, Target);
  if VersionOrder > 0 then begin
    SuppressibleMsgBox(
      Local('Уже установлена более новая версия GrandHonor ' + InstalledVersion + ' (текущий установщик: {#AppVersion}).',
            'A newer version of GrandHonor ' + InstalledVersion + ' is already installed (installer: {#AppVersion}).',
      '已安装更新版本的 GrandHonor ' + InstalledVersion + '（当前安装程序：{#AppVersion}）。'),
      mbInformation, MB_OK, IDOK);
    Result := False;
  end;
end;

function SafeInstallPath(const Path: String): Boolean;
var
  Attributes: LongWord;
begin
  Attributes := GetFileAttributes(Path);
  Result := (Attributes = $FFFFFFFF) or ((Attributes and $400) = 0);
end;

procedure InitializeWizard;
begin
  ApplyType(WizardForm.Font, WizardForm.WelcomeLabel1.Font, WizardForm.PageNameLabel.Font);
  WizardForm.WelcomeLabel2.Font.Name := TEXT_FACE;
  WizardForm.PageDescriptionLabel.Font.Name := TEXT_FACE;
  WizardForm.FinishedHeadingLabel.Font.Name := TITLE_FACE;
  WizardForm.FinishedHeadingLabel.Font.Style := WizardForm.FinishedHeadingLabel.Font.Style - [fsBold];
  WizardForm.FinishedLabel.Font.Name := TEXT_FACE;
  WizardForm.FinishedHeadingLabel.Font.Color := WindowsAccent(WizardForm.FinishedHeadingLabel.Font.Color);
  WizardForm.Caption := Local('Установка GrandHonor', 'GrandHonor Setup', 'GrandHonor 安装');
  WizardForm.PageNameLabel.Font.Color := WindowsAccent(WizardForm.PageNameLabel.Font.Color);
  WizardForm.WelcomeLabel1.Font.Color := WindowsAccent(WizardForm.WelcomeLabel1.Font.Color);

  if (InstalledVersion <> '') and (VersionOrder < 0) then begin
    WizardForm.WelcomeLabel1.Caption := Local('Обновление GrandHonor', 'Update GrandHonor', '更新 GrandHonor');
    WizardForm.WelcomeLabel2.Caption := Local(
      'Обнаружена установленная версия ' + InstalledVersion + '.'#13#10#13#10 +
      'Мастер обновит файлы в Program Files\GrandHonor до версии {#AppVersion} с сохранением всех настроек.',
      'Installed version ' + InstalledVersion + ' detected.'#13#10#13#10 +
      'Setup will update GrandHonor in Program Files\GrandHonor to {#AppVersion} while keeping your settings.',
      '检测到已安装的版本 ' + InstalledVersion + '。'#13#10#13#10 +
      '安装程序会将 Program Files\GrandHonor 中的 GrandHonor 更新到 {#AppVersion}，并保留所有设置。');
  end;

  OperationPage := CreateInputOptionPage(wpWelcome,
    Local('Обслуживание GrandHonor', 'GrandHonor Maintenance', 'GrandHonor 维护'),
    Local('Установлена версия ' + InstalledVersion, 'Installed version: ' + InstalledVersion, '已安装版本：' + InstalledVersion),
    Local('GrandHonor уже установлен в Program Files\GrandHonor. Выберите нужное действие:',
          'GrandHonor is already installed in Program Files\GrandHonor. Choose an action:',
      'GrandHonor 已安装在 Program Files\GrandHonor 中。请选择操作：'),
    True, False);
  OperationPage.Add(Local('Восстановить отсутствующие или повреждённые файлы',
                          'Repair missing or damaged files',
      '修复缺失或损坏的文件'));
  OperationPage.Add(Local('Переустановить приложение целиком',
                          'Reinstall all application files',
      '重新安装全部程序文件'));
  OperationPage.Add(Local('Удалить GrandHonor с компьютера',
                          'Uninstall GrandHonor from this PC',
      '从此电脑中删除 GrandHonor'));
  OperationPage.SelectedValueIndex := 0;
  if WizardSilent and (CompareText(ExpandConstant('{param:maintenance|repair}'), 'reinstall') = 0) then
    OperationPage.SelectedValueIndex := 1;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  if VersionOrder = 0 then
    Result := (PageID = wpWelcome)
  else
    Result := (PageID = OperationPage.ID);
end;

function IsRepair: Boolean;
begin
  Result := (VersionOrder = 0) and (OperationPage.SelectedValueIndex = 0);
end;

{ After "Roll back", Program Files holds the version kept in the protected rollback folder,
  not this setup's build: that copy is trusted for the privileged clean-up too. }
function MatchesRollbackCopy: Boolean;
var
  Kept: String;
begin
  Result := False;
  Kept := ExpandConstant('{commonappdata}\GrandHonor\rollback\GrandHonor.exe');
  if not FileExists(Kept) or not FileExists(FixedRoot + '\GrandHonor.exe') then Exit;
  try
    Result := CompareText(GetSHA256OfFile(Kept), GetSHA256OfFile(FixedRoot + '\GrandHonor.exe')) = 0;
  except
    Log(GetExceptionMessage);
  end;
end;

function Matches(const Name, Expected: String): Boolean;
var
  Path: String;
begin
  Path := FixedRoot + '\' + Name;
  Result := False;
  if not SafeInstallPath(FixedRoot) or not SafeInstallPath(Path) or not FileExists(Path) then Exit;
  try
    Result := CompareText(GetSHA256OfFile(Path), Expected) = 0;
  except
    Log(GetExceptionMessage);
  end;
end;

function CopyHost: Boolean;
begin
  Result := not IsRepair or not Matches('GrandHonor.exe', '{#HostHash}');
end;

function CopyPanel: Boolean;
begin
  Result := not IsRepair or not Matches('GrandHonor.Panel.exe', '{#PanelHash}');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if (CompareText(ExpandConstant('{app}'), FixedRoot) <> 0) or not SafeInstallPath(FixedRoot) or
    not SafeInstallPath(FixedRoot + '\GrandHonor.exe') or not SafeInstallPath(FixedRoot + '\GrandHonor.Panel.exe') then begin
    Result := Local('Доступна только защищённая папка Program Files\GrandHonor.',
      'Only the protected Program Files\GrandHonor directory is supported.',
      '仅支持受保护的 Program Files\GrandHonor 文件夹。');
    Exit;
  end;
  if not CloseRunningHost then
    Result := CloseFailure;
end;

{ A browser starts GrandHonor.Panel and GrandHonor.Video as its native helpers, and may start
  them again a moment after they are ended. A running program cannot be replaced but can be
  renamed, so each one is moved aside to <name>.old before copying; the new file then goes in
  place whatever the browser does, and the old copies are deleted afterwards (or next time). }
procedure MoveAside(const Name: String);
var
  Path, Old: String;
begin
  Path := FixedRoot + '\' + Name;
  Old := Path + '.old';
  if FileExists(Old) and not DeleteFile(Old) then
    Old := Path + '.' + GetDateTimeString('yyyymmddhhnnss', #0, #0) + '.old';
  if FileExists(Path) and not RenameFile(Path, Old) then
    Log('Could not move ' + Path + ' aside.');
end;

function MoveFileEx(Existing: String; NewName: Cardinal; Flags: Cardinal): Boolean;
  external 'MoveFileExW@kernel32.dll stdcall';

procedure DeleteMovedAside;
var
  Found: TFindRec;
begin
  if FindFirst(FixedRoot + '\*.old', Found) then
  try
    repeat
      { Still held by a browser: Windows deletes it at the next restart (MOVEFILE_DELAY_UNTIL_REBOOT). }
      if not DeleteFile(FixedRoot + '\' + Found.Name) then
        if not MoveFileEx(FixedRoot + '\' + Found.Name, 0, 4) then
          Log('Still in use, left for the next setup: ' + Found.Name);
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  StartupCode: Integer;
begin
  if CurStep = ssInstall then begin
    if not CloseRunningHost then
      Log('Could not close a GrandHonor process before copying files.');
    MoveAside('GrandHonor.Panel.exe');
    MoveAside('GrandHonor.Video.exe');
  end else if CurStep = ssPostInstall then begin
    { Earlier test builds registered the Intel video layer; it is no longer shipped. }
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Google\Chrome\NativeMessagingHosts\com.grandhonor.video');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Microsoft\Edge\NativeMessagingHosts\com.grandhonor.video');
    DeleteFile(FixedRoot + '\GrandHonor.Video.exe');
    { Start with Windows unticked on an update or repair: remove the task an earlier setup made. }
    if not WizardIsTaskSelected('startup') then
      if not Exec(FixedRoot + '\GrandHonor.exe', '--uninstall-privileged-tasks', FixedRoot, SW_HIDE, ewWaitUntilTerminated, StartupCode) then
        Log('Could not remove the GrandHonor startup task.');
    DeleteMovedAside;
  end;
end;

function UpdateReadyMemo(Space, NewLine, UserInfo, DirInfo, TypeInfo, ComponentsInfo, GroupInfo, TasksInfo: String): String;
begin
  if InstalledVersion = '' then
    Result := Local('Установка версии ', 'Installing version ', '安装版本 ') + '{#AppVersion}'
  else if VersionOrder < 0 then
    Result := Local('Обновление ', 'Updating ', '更新 ') + InstalledVersion + ' → ' + '{#AppVersion}'
  else if IsRepair then
    Result := Local('Восстановление версии ', 'Repairing version ', '修复版本 ') + '{#AppVersion}'
  else
    Result := Local('Переустановка версии ', 'Reinstalling version ', '重新安装版本 ') + '{#AppVersion}';
  Result := Result + NewLine + NewLine + FixedRoot;
end;

function NextButtonClick(PageID: Integer): Boolean;
var
  Code, Quote: Integer;
  Uninstaller, Command, Name: String;
begin
  Result := True;
  if (PageID <> OperationPage.ID) or (OperationPage.SelectedValueIndex <> 2) then Exit;
  Result := False;
  Uninstaller := FixedRoot + '\unins000.exe';
  if RegQueryStringValue(HKLM64, AppReg, 'UninstallString', Command) and (Copy(Command, 1, 1) = '"') then begin
    Delete(Command, 1, 1);
    Quote := Pos('"', Command);
    if Quote > 0 then Uninstaller := Copy(Command, 1, Quote - 1);
  end;
  Name := Lowercase(ExtractFileName(Uninstaller));
  if (CompareText(ExtractFileDir(Uninstaller), FixedRoot) <> 0) or not SafeInstallPath(FixedRoot)
    or not SafeInstallPath(Uninstaller) or (Length(Name) <> 12) or (Copy(Name, 1, 5) <> 'unins')
    or (StrToIntDef(Copy(Name, 6, 3), -1) < 0) or (Copy(Name, 9, 4) <> '.exe')
    or not FileExists(Uninstaller) then begin
    MsgBox(Local('Деинсталлятор отсутствует. Выполните переустановку.',
      'The uninstaller is missing. Reinstall GrandHonor first.',
      '卸载程序缺失。请先重新安装 GrandHonor。'), mbError, MB_OK);
    Exit;
  end;
  if Exec(Uninstaller, '', FixedRoot, SW_SHOWNORMAL, ewWaitUntilTerminated, Code) then begin
    if Code = 0 then begin
      Removed := True;
      WizardForm.Close;
    end;
  end else begin
    MsgBox(Local('Не удалось завершить удаление GrandHonor.',
      'GrandHonor could not complete removal.',
      'GrandHonor 未能完成删除。'), mbError, MB_OK);
  end;
end;

procedure CancelButtonClick(PageID: Integer; var Cancel, Confirm: Boolean);
begin
  if Removed then Confirm := False;
end;

procedure ShowUninstallCompleteDialog;
var
  Form: TSetupForm;
  Logo: TBitmapImage;
  TitleLbl, BodyLbl: TNewStaticText;
  WipeBox: TNewCheckBox;
  DoneBtn: TNewButton;
  DataDir: String;
begin
  Form := CreateCustomForm(420, 208, False, True);
  try
    Form.Caption := Local('Деинсталлятор GrandHonor', 'GrandHonor Uninstaller', 'GrandHonor 卸载程序');

    Logo := TBitmapImage.Create(Form);
    Logo.Parent := Form;
    Logo.Left := ScaleX(22);
    Logo.Top := ScaleY(20);
    Logo.Width := ScaleX(48);
    Logo.Height := ScaleY(48);
    Logo.Stretch := True;
    if UninstallLogo <> nil then Logo.Bitmap := UninstallLogo;

    TitleLbl := TNewStaticText.Create(Form);
    TitleLbl.Parent := Form;
    TitleLbl.Left := ScaleX(84);
    TitleLbl.Top := ScaleY(20);
    TitleLbl.Width := Form.ClientWidth - ScaleX(104);
    TitleLbl.Font.Name := TITLE_FACE;
    TitleLbl.Font.Size := 14;
    TitleLbl.Font.Style := [];
    TitleLbl.Font.Color := WindowsAccent(TitleLbl.Font.Color);
    TitleLbl.Caption := Local('Удаление завершено', 'Removal complete', '删除完成');

    BodyLbl := TNewStaticText.Create(Form);
    BodyLbl.Parent := Form;
    BodyLbl.Left := ScaleX(84);
    BodyLbl.Top := ScaleY(50);
    BodyLbl.Width := Form.ClientWidth - ScaleX(104);
    BodyLbl.Height := ScaleY(36);
    BodyLbl.WordWrap := True;
    BodyLbl.Font.Name := TEXT_FACE;
    BodyLbl.Caption := Local(
      'Файлы приложения удалены. Вы можете также очистить данные GrandHonor для текущего пользователя.',
      'Application files were removed. You can also clear GrandHonor data for the current user.',
      '程序文件已删除。你还可以清除当前用户的 GrandHonor 数据。');

    WipeBox := TNewCheckBox.Create(Form);
    WipeBox.Parent := Form;
    WipeBox.Left := ScaleX(22);
    WipeBox.Top := ScaleY(112);
    WipeBox.Width := Form.ClientWidth - ScaleX(44);
    WipeBox.Height := ScaleY(22);
    WipeBox.Checked := False;
    WipeBox.Enabled := RemovalRecoverySucceeded;
    WipeBox.Font.Name := TEXT_FACE;
    WipeBox.Caption := Local(
      'Также удалить сохранённые настройки и журнал работы',
      'Also remove saved user preferences and logs',
      '同时删除保存的设置和日志');

    DoneBtn := TNewButton.Create(Form);
    DoneBtn.Parent := Form;
    DoneBtn.Caption := Local('Готово', 'Finish', '完成');
    DoneBtn.Font.Name := TEXT_FACE;
    DoneBtn.Width := Form.CalculateButtonWidth([DoneBtn.Caption]) + ScaleX(24);
    DoneBtn.Height := ScaleY(30);
    DoneBtn.Left := Form.ClientWidth - DoneBtn.Width - ScaleX(22);
    DoneBtn.Top := Form.ClientHeight - DoneBtn.Height - ScaleY(18);
    DoneBtn.ModalResult := mrOk;
    DoneBtn.Default := True;

    Form.FlipAndCenterIfNeeded(True, nil, False);
    if (Form.ShowModal = mrOk) and WipeBox.Checked and RemovalRecoverySucceeded then begin
      RegDeleteKeyIncludingSubkeys(HKCU, 'Software\GrandHonor');
      DataDir := ExpandConstant('{localappdata}\GrandHonor');
      if SafeInstallPath(DataDir) then begin
        DeleteFile(DataDir + '\GrandHonor.log');
        DeleteFile(DataDir + '\GrandHonor.log.1');
        DeleteFile(DataDir + '\settings-backup.json');
        DeleteFile(DataDir + '\settings-before-import.json');
        DeleteFile(ExpandConstant('{localappdata}\Temp\grandhonor-video.log'));
        RemoveDir(DataDir);
      end;
      DataDir := ExpandConstant('{userappdata}\GrandHonor');
      if SafeInstallPath(DataDir) then begin
        DeleteFile(DataDir + '\settings.json');
        DeleteFile(DataDir + '\settings.json.tmp');
        DeleteFile(DataDir + '\settings.json.broken');
        RemoveDir(DataDir);
      end;
    end;
  finally
    Form.Free;
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
end;

procedure InitializeUninstallProgressForm;
begin
  UninstallLogo := TBitmap.Create;
  UninstallLogo.Assign(UninstallProgressForm.WizardSmallBitmapImage.Bitmap);
  UninstallProgressForm.Caption := Local('Деинсталлятор GrandHonor {#AppVersion}', 'GrandHonor Uninstaller {#AppVersion}', 'GrandHonor 卸载程序 {#AppVersion}');
  UninstallProgressForm.PageNameLabel.Font.Color := WindowsAccent(UninstallProgressForm.PageNameLabel.Font.Color);
  ApplyType(UninstallProgressForm.Font, nil, UninstallProgressForm.PageNameLabel.Font);
  UninstallProgressForm.PageDescriptionLabel.Font.Name := TEXT_FACE;
  UninstallProgressForm.PageNameLabel.Caption := Local('Удаление GrandHonor', 'Uninstalling GrandHonor', '正在删除 GrandHonor');
  UninstallProgressForm.PageDescriptionLabel.Caption :=
    Local('Очистка файлов в Program Files\GrandHonor и задачи автозапуска...',
          'Removing files from Program Files\GrandHonor and startup task...',
      '正在删除 Program Files\GrandHonor 中的文件和自动启动任务...');
end;

{ Explorer keeps a tray-icon entry per program in HKCU\Control Panel\NotifyIconSettings (GrandHonor
  marks it IsPromoted on first run). Removes the entries for this installation's GrandHonor.exe,
  stored either as a plain path or with the Program Files known-folder GUID. }
procedure RemoveTrayIconEntries;
var
  Keys: TArrayOfString;
  I: Integer;
  Path, Plain, Known, Pf: String;
begin
  Plain := Lowercase(FixedRoot + '\GrandHonor.exe');
  Known := '';
  Pf := ExpandConstant('{commonpf64}');
  if CompareText(Copy(FixedRoot, 1, Length(Pf)), Pf) = 0 then
    Known := Lowercase('{6D809377-6AF0-444B-8957-A3773F02200E}' + Copy(FixedRoot, Length(Pf) + 1, MaxInt) + '\GrandHonor.exe');
  if not RegGetSubkeyNames(HKCU, 'Control Panel\NotifyIconSettings', Keys) then Exit;
  for I := 0 to GetArrayLength(Keys) - 1 do
    if RegQueryStringValue(HKCU, 'Control Panel\NotifyIconSettings\' + Keys[I], 'ExecutablePath', Path) then begin
      Path := Lowercase(Path);
      if (Path = Plain) or ((Known <> '') and (Path = Known)) then
        RegDeleteKeyIncludingSubkeys(HKCU, 'Control Panel\NotifyIconSettings\' + Keys[I]);
    end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Code: Integer;
  Startup: String;
begin
  if Step = usUninstall then begin
    { The browser's link first, so the browser does not start GrandHonor again while it closes. }
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Google\Chrome\NativeMessagingHosts\com.grandhonor.vsr');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Microsoft\Edge\NativeMessagingHosts\com.grandhonor.vsr');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Google\Chrome\NativeMessagingHosts\com.grandhonor.video');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Microsoft\Edge\NativeMessagingHosts\com.grandhonor.video');
    if not CloseRunningHost then
      RaiseException(CloseFailure);
    RemovalRecoverySucceeded := False;
    if not (Matches('GrandHonor.exe', '{#HostHash}') or MatchesRollbackCopy) then
      RaiseException(Local(
        'Не удалось проверить GrandHonor для восстановления системных настроек. Сначала восстановите установку и повторите удаление. Настройки сохранены.',
        'GrandHonor could not be verified for system-setting recovery. Repair the installation, then retry removal. Settings were preserved.',
        '无法验证 GrandHonor 以恢复系统设置。请先修复安装，再重试卸载。设置已保留。'));
    if not Exec(FixedRoot + '\GrandHonor.exe', '--uninstall-privileged-tasks', FixedRoot,
      SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
      RaiseException(Local(
        'Восстановление исходных системных настроек не завершено. GrandHonor и журнал восстановления сохранены. Повторите удаление после устранения ошибки.',
        'Original system settings could not be fully restored. GrandHonor and its recovery journal were kept. Resolve the error and retry removal.',
        '原始系统设置尚未完全恢复。GrandHonor 和恢复记录已保留。请解决错误后重试卸载。'));
    RemovalRecoverySucceeded := True;
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'GrandHonor', Startup)
      and (CompareText(Startup, '"' + FixedRoot + '\GrandHonor.exe" --background') = 0) then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'GrandHonor');
    RemoveTrayIconEntries;
    { The browser extension's link to GrandHonor (registered from the panel). }
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Google\Chrome\NativeMessagingHosts\com.grandhonor.vsr');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Microsoft\Edge\NativeMessagingHosts\com.grandhonor.vsr');
    DeleteFile(FixedRoot + '\GrandHonor.BrowserHost.json');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Google\Chrome\NativeMessagingHosts\com.grandhonor.video');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Microsoft\Edge\NativeMessagingHosts\com.grandhonor.video');
    DeleteFile(FixedRoot + '\GrandHonor.VideoHost.json');
    { Copies an update moved aside while the browser was running them. }
    DeleteMovedAside;
    { The previous version kept for rollback belongs to this installation. }
    DelTree(ExpandConstant('{commonappdata}\GrandHonor\rollback'), True, True, True);
    DelTree(ExpandConstant('{commonappdata}\GrandHonor\rollback-preparing'), True, True, True);
    DelTree(ExpandConstant('{commonappdata}\GrandHonor\rollback-previous'), True, True, True);
    { --uninstall-privileged-tasks above removed the SDR gamma display profile; this is its build folder. }
    DelTree(ExpandConstant('{commonappdata}\GrandHonor\color'), True, True, True);
    RemoveDir(ExpandConstant('{commonappdata}\GrandHonor'));
  end else if (Step = usPostUninstall) and not UninstallSilent then begin
    ShowUninstallCompleteDialog;
  end;
end;
