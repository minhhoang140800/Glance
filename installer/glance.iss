; Glance installer: one setup .exe for Windows x64.
; Build: scripts/build-installer.sh (passes /DAppVersion). Fetch dependencies with
; scripts/fetch-redist.sh and scripts/fetch-ocr.py.
#ifndef AppVersion
  #error Pass /DAppVersion=<workspace version> from scripts/build-installer.sh.
#endif
#define PawnDir "redist\pawnio"
#define HavePawnIO FileExists(SourcePath + PawnDir + "\PawnIO_setup.exe")

#define OcrDir "redist\ocr"
#if !FileExists(SourcePath + OcrDir + "\tesseract.exe") || !FileExists(SourcePath + OcrDir + "\tessdata\vie.traineddata") || !FileExists(SourcePath + OcrDir + "\tessdata\eng.traineddata")
  #error Missing OCR redistributables. Run python scripts/fetch-ocr.py before building Glance.
#endif

[Setup]
AppId={{2A550C96-9395-42AC-94B7-93EC64C15126}
AppName=Glance
AppVersion={#AppVersion}
AppVerName=Glance {#AppVersion}
AppPublisher=Glance
AppPublisherURL=https://github.com/minhhoang140800/Glance
AppSupportURL=https://github.com/minhhoang140800/Glance/issues
AppUpdatesURL=https://github.com/minhhoang140800/Glance/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\Glance
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.17763
LicenseFile=..\LICENSE
#ifexist "..\assets\glance.ico"
SetupIconFile=..\assets\glance.ico
#endif
UninstallDisplayIcon={app}\glance.exe
UninstallDisplayName=Glance
OutputDir=..\dist
; One stable file name: the setup checks GitHub and installs the newest release when run.
OutputBaseFilename=Glance-Setup
WizardStyle=modern
SolidCompression=yes
Compression=lzma2/max
; Glance is stopped by [Code] before files are replaced and started again through its task.
CloseApplications=yes
CloseApplicationsFilter=glance.exe
RestartApplications=no
UsePreviousTasks=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Start Glance when I sign in"
Name: "printscreen"; Description: "Use the Print Screen key for Glance capture"
#if HavePawnIO
Name: "sensordriver"; Description: "Install the PawnIO sensor driver (CPU temperature)"
#endif

[InstallDelete]
; OCR files of the previous version (DLL names change between Tesseract builds).
Type: filesandordirs; Name: "{app}\ocr"
Type: files; Name: "{app}\glance.exe.old"

[Files]
Source: "..\target\release\glance.exe"; DestDir: "{app}"; Flags: ignoreversion; AfterInstall: RegisterTasks
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "..\third_party\batteryhub\LICENSE"; DestDir: "{app}\licenses"; DestName: "BatteryHub-LICENSE.txt"
Source: "{#OcrDir}\*"; DestDir: "{app}\ocr"; Excludes: "\licenses"; Flags: recursesubdirs ignoreversion
Source: "{#OcrDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: recursesubdirs ignoreversion
#if HavePawnIO
Source: "{#PawnDir}\IntelMSR.bin"; DestDir: "{app}\pawnio"; Flags: ignoreversion
Source: "{#PawnDir}\AMDFamily17.bin"; DestDir: "{app}\pawnio"; Flags: ignoreversion
Source: "{#PawnDir}\PawnIO.Modules-COPYING.txt"; DestDir: "{app}\licenses"
Source: "{#PawnDir}\PawnIO_setup.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Tasks: sensordriver
#endif

[Icons]
Name: "{autoprograms}\Glance"; Filename: "{app}\glance.exe"
Name: "{autodesktop}\Glance"; Filename: "{app}\glance.exe"

[Registry]
; Print Screen opens Snipping Tool by default on Windows 11; give the key to Glance for this user.
Root: HKCU; Subkey: "Control Panel\Keyboard"; ValueType: dword; ValueName: "PrintScreenKeyForSnippingEnabled"; ValueData: 0; Tasks: printscreen

[Run]
#if HavePawnIO
Filename: "{tmp}\PawnIO_setup.exe"; Parameters: "-install -silent"; StatusMsg: "Installing the PawnIO sensor driver..."; Flags: runhidden waituntilterminated; Tasks: sensordriver; Check: not PawnIOInstalled
#endif
; Start through the on-demand task so Glance runs elevated without a UAC prompt.
Filename: "{sys}\schtasks.exe"; Parameters: "/Run /TN Glance"; Flags: runhidden nowait; StatusMsg: "Starting Glance..."

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM glance.exe"; Flags: runhidden waituntilterminated; RunOnceId: "StopGlance"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN Glance /F"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteGlanceTask"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""Glance Update"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteGlanceUpdate"
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""Glance Autostart"" /F"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteGlanceAutostart"

[UninstallDelete]
Type: files; Name: "{app}\base.id"
Type: files; Name: "{app}\glance.exe.old"
Type: files; Name: "{app}\glance.exe.new"

[Code]
const
  LatestApi = 'https://api.github.com/repos/minhhoang140800/Glance/releases/latest';
  LatestSetup = 'https://github.com/minhhoang140800/Glance/releases/latest/download/Glance-Setup.exe';

function HasParam(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then Result := True;
end;

{ 'v1.2.3' or '1.2.3' -> comparable number, 0 when unreadable. }
function VersionNumber(V: String): Int64;
var
  Part: String;
  I, P: Integer;
begin
  Result := 0;
  if (Length(V) > 0) and (V[1] = 'v') then Delete(V, 1, 1);
  for I := 1 to 3 do
  begin
    P := Pos('.', V);
    if P = 0 then begin Part := V; V := ''; end else begin Part := Copy(V, 1, P - 1); Delete(V, 1, P); end;
    Result := Result * 100000 + StrToInt64Def(Part, 0);
  end;
end;

{ Tag of the newest GitHub release, '' when offline. }
function LatestTag: String;
var
  Http: Variant;
  Body: String;
  P: Integer;
begin
  Result := '';
  try
    Http := CreateOleObject('WinHttp.WinHttpRequest.5.1');
    Http.SetTimeouts(5000, 5000, 5000, 8000);
    Http.Open('GET', LatestApi, False);
    Http.SetRequestHeader('User-Agent', 'Glance-Setup');
    Http.Send('');
    if Http.Status <> 200 then Exit;
    Body := Http.ResponseText;
    P := Pos('"tag_name"', Body);
    if P = 0 then Exit;
    Delete(Body, 1, P + 9);
    P := Pos('"', Body);
    Delete(Body, 1, P);
    P := Pos('"', Body);
    Result := Copy(Body, 1, P - 1);
  except
    Result := '';
  end;
end;

{ An older Glance-Setup.exe (kept in Downloads) fetches and runs the newest one instead. }
function InitializeSetup: Boolean;
var
  Tag, Target, Params: String;
  I, Code: Integer;
begin
  Result := True;
  if HasParam('/NOCHECK') then Exit;
  Tag := LatestTag;
  if (Tag = '') or (VersionNumber(Tag) <= VersionNumber('{#AppVersion}')) then Exit;
  try
    DownloadTemporaryFile(LatestSetup, 'Glance-Setup-latest.exe', '', nil);
    Target := ExpandConstant('{%TEMP}\Glance-Setup-latest.exe');
    if not FileCopy(ExpandConstant('{tmp}\Glance-Setup-latest.exe'), Target, False) then Exit;
    Params := '/NOCHECK';
    for I := 1 to ParamCount do
      Params := Params + ' "' + ParamStr(I) + '"';
    if Exec(Target, Params, '', SW_SHOW, ewNoWait, Code) then
      Result := False;
  except
    Result := True;
  end;
end;

function PawnIOInstalled: Boolean;
begin
  Result := RegKeyExists(HKLM64, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO');
end;

function EscapeXml(Value: String): String;
begin
  StringChangeEx(Value, '&', '&amp;', True);
  StringChangeEx(Value, '<', '&lt;', True);
  StringChangeEx(Value, '>', '&gt;', True);
  Result := Value;
end;

function Schtasks(Params: String): Integer;
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{sys}\schtasks.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  Result := Code;
end;

{ SID of the user running setup (ASCII, so the task XML needs no encoding declaration). }
function CurrentUserSid: String;
var
  OutFile: String;
  Lines: AnsiString;
  Code, P: Integer;
begin
  Result := '';
  OutFile := ExpandConstant('{tmp}\glance-sid.txt');
  if Exec(ExpandConstant('{cmd}'), '/C ' + ExpandConstant('{sys}\whoami.exe') + ' /user /fo csv /nh > "' + OutFile + '"', '', SW_HIDE, ewWaitUntilTerminated, Code)
     and (Code = 0) and LoadStringFromFile(OutFile, Lines) then
  begin
    P := Pos('"S-1-', Lines);
    if P > 0 then
    begin
      Result := Copy(Lines, P + 1, Length(Lines));
      P := Pos('"', Result);
      if P > 0 then Result := Copy(Result, 1, P - 1) else Result := '';
    end;
  end;
  DeleteFile(OutFile);
end;

{ Registers one task. Logon = True adds a sign-in trigger (autostart); False is on-demand only,
  used by Glance itself to restart elevated from the Start menu without UAC.
  schtasks rejects an XML encoding declaration in a UTF-8 file, so none is written. }
procedure RegisterTask(Name: String; Logon: Boolean; Enabled: Boolean);
var
  Account, AppDir, TaskFile, Trigger, EnabledText: String;
  Code: Integer;
begin
  Account := CurrentUserSid;
  if Account = '' then
  begin
    Account := GetEnv('USERDOMAIN');
    if Account = '' then
      Account := GetComputerNameString;
    Account := Account + '' + GetUserNameString;
  end;
  Account := EscapeXml(Account);
  AppDir := EscapeXml(ExpandConstant('{app}'));
  TaskFile := ExpandConstant('{tmp}\glance-task.xml');
  if Enabled then EnabledText := 'true' else EnabledText := 'false';
  if Logon then
    Trigger := '  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>' + Account + '</UserId><Delay>PT5S</Delay></LogonTrigger></Triggers>'
  else
    Trigger := '';
  if not SaveStringsToUTF8FileWithoutBOM(TaskFile, [
    '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">',
    '  <RegistrationInfo><Description>Glance (machine metrics and device batteries)</Description></RegistrationInfo>',
    Trigger,
    '  <Principals><Principal id="GlanceUser"><UserId>' + Account + '</UserId>',
    '    <LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel>',
    '  </Principal></Principals>',
    '  <Settings>',
    '    <Enabled>' + EnabledText + '</Enabled>',
    '    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>',
    '    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>',
    '    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>',
    '    <AllowHardTerminate>true</AllowHardTerminate>',
    '    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>',
    '    <Priority>5</Priority>',
    '  </Settings>',
    '  <Actions Context="GlanceUser"><Exec><Command>"' + AppDir + '\glance.exe"</Command>',
    '    <WorkingDirectory>' + AppDir + '</WorkingDirectory></Exec></Actions>',
    '</Task>'], False) then
    RaiseException('Could not write the scheduled task file.');
  try
    Code := Schtasks('/Create /TN "' + Name + '" /XML "' + TaskFile + '" /F');
    if Code <> 0 then
      RaiseException(Format('Could not register the scheduled task "%s" (%d).', [Name, Code]));
  finally
    DeleteFile(TaskFile);
  end;
end;

procedure RegisterTasks;
begin
  RegisterTask('Glance', False, True);
  RegisterTask('Glance Autostart', True, WizardIsTaskSelected('autostart'));
end;

procedure StopGlance;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM glance.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    StopGlance;
#ifdef BaseId
  if CurStep = ssPostInstall then
    if not SaveStringToFile(ExpandConstant('{app}\base.id'), '{#BaseId}' + #13#10, False) then
      RaiseException('Could not write base.id.');
#endif
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  SettingsDir: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    SettingsDir := ExpandConstant('{userappdata}\Glance');
    if not UninstallSilent and DirExists(SettingsDir) then
      if MsgBox('Remove Glance settings and snippets?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(SettingsDir, True, True, True);
  end;
end;
