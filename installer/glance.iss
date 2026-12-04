#ifndef AppVersion
  #error Pass /DAppVersion=<workspace version> from scripts/build-installer.sh.
#endif

[Setup]
AppId={{2A550C96-9395-42AC-94B7-93EC64C15126}
AppName=Glance
AppVersion={#AppVersion}
DefaultDirName={autopf}\Glance
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
LicenseFile=..\LICENSE
#ifexist "..\assets\glance.ico"
SetupIconFile=..\assets\glance.ico
#endif
UninstallDisplayIcon={app}\glance.exe
OutputDir=..\dist
OutputBaseFilename=Glance-Setup-{#AppVersion}
DiskSpanning=no
SolidCompression=yes
CloseApplications=yes
CloseApplicationsFilter=glance.exe
RestartApplications=yes
UsePreviousTasks=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Start Glance when I sign in"
Name: "printscreen"; Description: "Use Print Screen for Glance capture"

[Files]
Source: "..\target\release\glance.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"
Source: "..\third_party\batteryhub\LICENSE"; DestDir: "{app}\licenses"; DestName: "BatteryHub-LICENSE.txt"
#if DirExists(SourcePath + "redist\pawnio")
Source: "redist\pawnio\*"; DestDir: "{tmp}\pawnio"; Flags: recursesubdirs createallsubdirs deleteafterinstall skipifsourcedoesntexist
#endif

[Registry]
Root: HKCU; Subkey: "Control Panel\Keyboard"; ValueType: dword; ValueName: "PrintScreenKeyForSnippingEnabled"; ValueData: 0; Tasks: printscreen

[Run]
#ifexist "..\crates\glance-sensors\PAWNIO.md"
  #if defined(PawnIOSetup) && defined(PawnIOSilentParameters)
    #if FileExists(SourcePath + "redist\pawnio\" + PawnIOSetup)
Filename: "{tmp}\pawnio\{#PawnIOSetup}"; Parameters: "{#PawnIOSilentParameters}"; Flags: runhidden waituntilterminated
    #endif
  #endif
#else
; TODO: Configure the PawnIO setup executable and silent arguments from crates/glance-sensors/PAWNIO.md when it is available.
#endif
; The updater exits before Restart Manager can identify it as a running process.
Filename: "{app}\glance.exe"; WorkingDir: "{app}"; Flags: nowait runascurrentuser; Check: IsGlanceUpdate

[UninstallRun]
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN Glance /F"; Flags: runhidden waituntilterminated; RunOnceId: "DeleteGlanceTask"

[Code]
function IsGlanceUpdate: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/GLANCEUPDATE') = 0 then
    begin
      Result := True;
      Exit;
    end;
end;

function EscapeXml(Value: String): String;
begin
  StringChangeEx(Value, '&', '&amp;', True);
  StringChangeEx(Value, '<', '&lt;', True);
  StringChangeEx(Value, '>', '&gt;', True);
  Result := Value;
end;

procedure ConfigureLogonTask;
var
  Account, AppDir, TaskFile: String;
  ExitCode: Integer;
begin
  if not WizardIsTaskSelected('autostart') then
  begin
    if Exec(ExpandConstant('{sys}\schtasks.exe'), '/Query /TN Glance', '',
            SW_HIDE, ewWaitUntilTerminated, ExitCode) and (ExitCode = 0) then
      if not Exec(ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN Glance /F', '',
                  SW_HIDE, ewWaitUntilTerminated, ExitCode) or (ExitCode <> 0) then
        RaiseException(Format('Could not remove the Glance scheduled task (%d).', [ExitCode]));
    Exit;
  end;

  Account := GetEnv('USERDOMAIN');
  if Account = '' then
    Account := GetComputerNameString;
  Account := EscapeXml(Account + '\' + GetUserNameString);
  AppDir := EscapeXml(ExpandConstant('{app}'));
  TaskFile := ExpandConstant('{tmp}\Glance-Logon.xml');

  if not SaveStringsToUTF8File(TaskFile, [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">',
    '  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>' + Account + '</UserId></LogonTrigger></Triggers>',
    '  <Principals><Principal id="GlanceUser"><UserId>' + Account + '</UserId>',
    '    <LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel>',
    '  </Principal></Principals>',
    '  <Settings>',
    '    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>',
    '    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>',
    '    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>',
    '    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>',
    '  </Settings>',
    '  <Actions Context="GlanceUser"><Exec><Command>' + AppDir + '\glance.exe</Command>',
    '    <WorkingDirectory>' + AppDir + '</WorkingDirectory></Exec></Actions>',
    '</Task>'], False) then
    RaiseException('Could not write the Glance scheduled task XML.');

  try
    if not Exec(ExpandConstant('{sys}\schtasks.exe'), '/Create /TN Glance /XML "' + TaskFile + '" /F', '',
                SW_HIDE, ewWaitUntilTerminated, ExitCode) or (ExitCode <> 0) then
      RaiseException(Format('Could not register the Glance scheduled task (%d).', [ExitCode]));
  finally
    DeleteFile(TaskFile);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    ConfigureLogonTask;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  SettingsDir: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    SettingsDir := ExpandConstant('{userappdata}\Glance');
    if not UninstallSilent and DirExists(SettingsDir) then
      if MsgBox('Remove Glance settings?', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        if not DelTree(SettingsDir, True, True, True) then
          Log('Could not remove all Glance settings.');
  end;
end;
