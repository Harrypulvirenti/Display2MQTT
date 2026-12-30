; build-installer.py supplies ReleaseVersion and a private, verified payload.
[Setup]
AppId=Display2MQTT
AppName=Display2MQTT
AppVersion={#ReleaseVersion}
LicenseFile=payload\MICROSOFT-TERMS.txt
SetupArchitecture=x64
ArchitecturesAllowed=x64os
MinVersion=10.0.22000
PrivilegesRequired=lowest
DefaultDirName={userpf}\Display2MQTT
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableStartupPrompt=yes
CloseApplications=no
RestartApplications=no
SetupMutex=Display2MQTT.Setup
UninstallDisplayIcon={app}\display2mqtt-ui.exe
OutputDir=output
OutputBaseFilename=Display2MQTT-{#ReleaseVersion}-windows-x86_64-setup

[Messages]
WizardLicense=Microsoft runtime terms
LicenseLabel3=These terms apply only to the Microsoft runtime. Display2MQTT's own code remains under the MIT licence. Accept the terms to continue.

[Files]
; Rust owns replacement and removal under the live hold, including Inno-LICENSE.txt.
Source: "payload\*"; Flags: dontcopy noencryption

[Icons]
Name: "{userprograms}\Display2MQTT"; Filename: "{app}\display2mqtt-ui.exe"

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
var
  Prepared, Fresh, Extracted: Boolean;
  ExitStatus: Integer;
  RemovalNotice: String;

function OwnerPid: Cardinal;
  external 'GetCurrentProcessId@kernel32.dll stdcall';

function Maintenance(Action: String; var MessageText: String): Boolean;
var
  Output: TExecOutput;
  Code: Integer;
  Params: String;
begin
  Result := False;
  MessageText := 'Cannot run maintenance. Run Setup again to repair Display2MQTT.';
  Params := 'maintenance ' + Action + ' --owner-pid ' + IntToStr(OwnerPid) +
    ' --app "' + ExpandConstant('{app}') + '"';
  try
    if not ExecAndCaptureOutput(ExpandConstant('{tmp}\display2mqtt.exe'), Params,
      ExpandConstant('{tmp}'), SW_SHOWNORMAL, ewWaitUntilTerminated, Code, Output) then Exit;
    Result := Code = 0;
    if Action = 'preview' then
      Result := Result and (not Output.Error) and (GetArrayLength(Output.StdOut) = 1);
    if Output.Error then Exit;
    if Result and (GetArrayLength(Output.StdOut) > 0) then
      MessageText := Output.StdOut[0]
    else if (not Result) and (GetArrayLength(Output.StdErr) > 0) then
      MessageText := Output.StdErr[0];
  except
    Result := False;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Detail: String;
begin
  Result := '';
  if Prepared then Exit;
  if ExpandConstant('{app}') <> ExpandConstant('{userpf}\Display2MQTT') then begin
    Result := 'Install Display2MQTT in your own Programs folder.';
    Exit;
  end;
  WizardForm.PreparingLabel.Caption := 'Waiting for Display2MQTT to finish its work...';
  Fresh := not FileExists(ExpandConstant('{app}\Display2MQTT.version'));
  if not Extracted then begin
    ExtractTemporaryFiles('{tmp}\*');
    Extracted := True;
  end;
  Prepared := Maintenance('prepare', Detail);
  if not Prepared then Result := Detail;
end;

procedure WarnSetup(Detail: String);
begin
  ExitStatus := 10;
  if not WizardSilent then MsgBox(Detail, mbError, MB_OK);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Detail: String;
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and Prepared then begin
    Prepared := False;
    if not Maintenance('finish', Detail) then WarnSetup(Detail)
    else if Fresh and not WizardSilent then
      if not Exec(ExpandConstant('{app}\display2mqtt-ui.exe'), '', ExpandConstant('{app}'),
        SW_SHOWNORMAL, ewNoWait, Code) then WarnSetup('Open Display2MQTT from Start.');
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := ExitStatus;
end;

procedure DeinitializeSetup;
var
  Detail: String;
begin
  if Prepared then
    if not Maintenance('undo', Detail) then WarnSetup(Detail);
end;

function Ask(Question: String): Boolean;
begin
  Result := MsgBox(Question, mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
end;

procedure ShowStatus(Text: String);
begin
  if not UninstallSilent then begin
    UninstallProgressForm.StatusLabel.Caption := Text;
    UninstallProgressForm.StatusLabel.Repaint;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Action, Detail, DataQuestion: String;
begin
  { Inno closes the progress form before this event and owns final success. }
  if (CurUninstallStep = usPostUninstall) and (RemovalNotice <> '') then
    MsgBox(RemovalNotice, mbInformation, MB_OK);
  if CurUninstallStep <> usUninstall then Exit;
  ShowStatus('Checking Display2MQTT settings...');
  if not CopyFile(ExpandConstant('{app}\display2mqtt.exe'),
      ExpandConstant('{tmp}\display2mqtt.exe'), True) or
    not CopyFile(ExpandConstant('{app}\display2mqtt-ui.exe'),
      ExpandConstant('{tmp}\display2mqtt-ui.exe'), True) then begin
    if not UninstallSilent then MsgBox('Run Setup to repair Display2MQTT before removal.', mbError, MB_OK);
    Abort;
  end;
  Action := 'remove';
  if not UninstallSilent then begin
    DataQuestion := 'Delete default settings, backups, logs and recovery state? Custom files stay.';
    if not Maintenance('preview', Detail) then
      MsgBox(Detail, mbError, MB_OK)
    else if Detail = 'Previous discovery' then
      DataQuestion := DataQuestion + #13#10 +
        'An earlier discovery record exists, so a device may remain in Home Assistant.'
    else if Detail = 'Discovery unknown' then
      DataQuestion := DataQuestion + #13#10 +
        'Discovery history could not be checked, so a device may remain in Home Assistant.'
    else if Detail <> 'No MQTT' then begin
      if Ask(Detail + #13#10 + 'Request removal from Home Assistant?') then
        Action := Action + ' --discovery';
      if Ask(Detail + #13#10 + 'Delete this device''s saved MQTT password?') then
        Action := Action + ' --password';
    end;
    if Ask(DataQuestion) then Action := Action + ' --data';
  end;
  ShowStatus('Stopping Display2MQTT and removing selected items...');
  if not Maintenance(Action, Detail) then begin
    if not UninstallSilent then MsgBox(Detail, mbError, MB_OK);
    Abort;
  end;
  if not UninstallSilent and (Detail <> 'Done') then RemovalNotice := Detail;
  ShowStatus('Finishing removal...');
end;
