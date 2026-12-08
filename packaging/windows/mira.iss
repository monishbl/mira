; Mira for Windows: Inno Setup 6 script for Mira-Setup-<version>-x64.exe.
;
; Built by scripts\package-windows.ps1, which stages the files and runs:
;   ISCC.exe /DAppVersion=1.20.2 /DSourceDir=<staged folder> /DOutputDir=<dist> packaging\windows\mira.iss
;
; Does what scripts\windows\install.ps1 does, as one wizard with one UAC
; prompt:
;   - per-machine install to %ProgramFiles%\Mira (the camera's media source
;     must live where the Frame Server service can read it, not in a profile),
;   - registers the virtual camera source (regsvr32, HKLM; unregistered on
;     uninstall),
;   - firewall: TCP 7701 allowed for mirad on Private networks, mirad blocked
;     on Public ones (same rule names as install.ps1; removed on uninstall),
;   - optional "Start Mira when I sign in": `mirad autostart on`, run as the
;     user who started Setup (not the elevated admin), so the HKCU Run key
;     lands in that user's registry,
;   - "Launch Mira" on the last page (headless conhost: tray icon, no window),
;   - Start menu: Mira, Mira admin panel (http://127.0.0.1:7700), Uninstall.
; Upgrades in place (same AppId): a running mirad is stopped first, and a
; camera DLL still loaded by the Frame Server is renamed out of the way.
; Uninstall keeps %APPDATA%\mira unless the user ticks the box (or passes
; /PURGESETTINGS to a silent uninstall).

#ifndef AppVersion
  #error Pass /DAppVersion=<version> (from Cargo.toml's [workspace.package])
#endif
#ifndef SourceDir
  #error Pass /DSourceDir=<folder with mirad.exe, mira_vcam.dll, LICENSE...>
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif
; Numeric part only (1.21.0-beta.1 -> 1.21.0) for the file version resource.
#define NumVersion Copy(AppVersion, 1, Pos("-", AppVersion + "-") - 1)

[Setup]
; Never change AppId: it is how upgrades find the installed copy.
AppId={{A6BCD4CA-7CE5-4B9E-97F7-A7F86961952B}
AppName=Mira
AppVersion={#AppVersion}
AppVerName=Mira {#AppVersion}
AppPublisher=Mira
AppComments=Phone control deck for your PC
VersionInfoVersion={#NumVersion}
VersionInfoProductName=Mira
VersionInfoDescription=Mira Setup
DefaultDirName={autopf}\Mira
DisableDirPage=yes
DefaultGroupName=Mira
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#SourceDir}\LICENSE
SetupIconFile=mira.ico
UninstallDisplayIcon={app}\mira.ico
UninstallDisplayName=Mira
WizardStyle=modern
OutputDir={#OutputDir}
OutputBaseFilename=Mira-Setup-{#AppVersion}-x64
Compression=lzma2/max
SolidCompression=yes
; We stop mirad ourselves (PrepareToInstall); no Restart Manager prompt.
CloseApplications=no
RestartApplications=no
SetupLogging=yes

[Tasks]
Name: autostart; Description: "Start Mira when I sign in"; GroupDescription: "Startup:"
Name: vbcable; Description: "Install VB-CABLE so the phone can be a microphone (virtual audio cable by VB-Audio, www.vb-cable.com; donationware, all participations are welcome)"; GroupDescription: "Phone as microphone:"; Check: not CableInstalled

[Files]
Source: "{#SourceDir}\mirad.exe"; DestDir: "{app}"; Flags: ignoreversion
; regserver: DllRegisterServer on install, DllUnregisterServer on uninstall
; (64-bit regsvr32). uninsrestartdelete: if the Frame Server still holds it.
Source: "{#SourceDir}\mira_vcam.dll"; DestDir: "{app}"; Flags: ignoreversion regserver uninsrestartdelete
Source: "{#SourceDir}\adb.exe"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist uninsrestartdelete
Source: "{#SourceDir}\AdbWinApi.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist uninsrestartdelete
Source: "{#SourceDir}\AdbWinUsbApi.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist uninsrestartdelete
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
; Kept in Mira's folder: Mira can install it later (Admin), e.g. after a silent update.
Source: "{#SourceDir}\vbcable\*"; DestDir: "{app}\vbcable"; Flags: ignoreversion skipifsourcedoesntexist
Source: "mira.ico"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Left by an earlier zip install (install.ps1); the uninstaller replaces them.
Type: files; Name: "{app}\install.ps1"
Type: files; Name: "{app}\uninstall.ps1"
Type: files; Name: "{app}\README.txt"
Type: files; Name: "{app}\SHA256SUMS"

[UninstallDelete]
Type: files; Name: "{app}\*.old-*"

[Icons]
Name: "{autoprograms}\Mira\Mira"; Filename: "{sys}\conhost.exe"; Parameters: "--headless ""{app}\mirad.exe"""; WorkingDir: "{app}"; IconFilename: "{app}\mira.ico"; Comment: "Start Mira (tray icon)"
Name: "{autoprograms}\Mira\Mira admin panel"; Filename: "{sys}\conhost.exe"; Parameters: "--headless ""{app}\mirad.exe"" admin"; WorkingDir: "{app}"; IconFilename: "{app}\mira.ico"; Comment: "Open Mira's admin panel in the browser"
Name: "{autoprograms}\Mira\Uninstall Mira"; Filename: "{uninstallexe}"; IconFilename: "{app}\mira.ico"

[Run]
; Not on silent (automatic) updates: a driver is installed only when the user ticks it.
Filename: "{app}\vbcable\VBCABLE_Setup_x64.exe"; Parameters: "-i -h"; Tasks: vbcable; Check: not WizardSilent; Flags: runhidden waituntilterminated skipifdoesntexist; StatusMsg: "Installing VB-CABLE (phone as microphone)..."
; As the user who started Setup: their HKCU Run key, not the admin's.
; A silent upgrade leaves it as the user last set it (the tray toggles it too).
Filename: "{app}\mirad.exe"; Parameters: "autostart on"; Tasks: autostart; Check: not SilentUpgrade; Flags: runasoriginaluser runhidden waituntilterminated; StatusMsg: "Turning on start at sign-in..."
Filename: "{app}\mirad.exe"; Parameters: "autostart off"; Tasks: not autostart; Check: not SilentUpgrade; Flags: runasoriginaluser runhidden waituntilterminated
Filename: "{sys}\conhost.exe"; Parameters: "--headless ""{app}\mirad.exe"""; WorkingDir: "{app}"; Description: "Launch Mira"; Flags: postinstall nowait runasoriginaluser skipifsilent
; A silent upgrade puts back the Mira it stopped.
Filename: "{sys}\conhost.exe"; Parameters: "--headless ""{app}\mirad.exe"""; WorkingDir: "{app}"; Flags: nowait runasoriginaluser; Check: RelaunchAfterSilentUpgrade

[Code]
const
  RuleAllow = 'Mira (phones over Wi-Fi)';
  RuleBlock = 'Mira (not on public networks)';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

var
  WasRunning: Boolean;
  Upgrading: Boolean;
  DeleteSettings: Boolean;

function InitializeSetup(): Boolean;
var
  By: String;
begin
  // The MSI build installs to the same folder: one at a time.
  Upgrading := RegKeyExists(HKLM64, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{A6BCD4CA-7CE5-4B9E-97F7-A7F86961952B}_is1');
  Result := not (RegQueryStringValue(HKLM64, 'SOFTWARE\Mira', 'InstalledBy', By) and (By = 'msi'));
  if not Result then
    SuppressibleMsgBox('Mira is already installed from the Mira .msi package. ' +
      'Uninstall it first (Settings > Apps), then run this Setup again.', mbError, MB_OK, IDOK);
end;

function CableInstalled(): Boolean;
begin
  Result := FileExists(ExpandConstant('{sys}\drivers\vbaudio_cable64_win10.sys'));
end;

function MiradRunning(): Boolean;
var
  Code: Integer;
begin
  // tasklist always exits 0; find.exe tells whether mirad.exe was listed.
  Result := Exec(ExpandConstant('{cmd}'),
    '/c tasklist /fi "imagename eq mirad.exe" /nh | find /i "mirad.exe" >nul',
    '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

procedure StopMira();
var
  Code: Integer;
begin
  // mirad has no "quit" command; the tray's Quit does the same as this
  // (the virtual camera goes away with the process).
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im mirad.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // mirad's adb server outlives it and keeps the bundled adb.exe locked.
  if FileExists(ExpandConstant('{app}\adb.exe')) then
    Exec(ExpandConstant('{app}\adb.exe'), 'kill-server', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(500);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Dll, Old: String;
begin
  Result := '';
  WasRunning := MiradRunning();
  if WasRunning then
  begin
    Log('mirad is running: stopping it before replacing files');
    StopMira();
  end;
  // The Frame Server keeps the camera DLL loaded while an app uses the
  // camera: a loaded DLL can be renamed, not overwritten.
  Dll := ExpandConstant('{app}\mira_vcam.dll');
  if FileExists(Dll) and not DeleteFile(Dll) then
  begin
    Old := Dll + '.old-' + GetDateTimeString('yyyymmddhhnnss', #0, #0);
    if RenameFile(Dll, Old) then
      Log('camera DLL in use: renamed to ' + Old)
    else
      Log('camera DLL in use and could not be renamed');
  end;
end;

function SilentUpgrade(): Boolean;
begin
  Result := Upgrading and WizardSilent();
end;

function RelaunchAfterSilentUpgrade(): Boolean;
begin
  Result := WasRunning and WizardSilent();
end;

procedure Netsh(const Params: String);
var
  Code: Integer;
begin
  if Exec(ExpandConstant('{sys}\netsh.exe'), 'advfirewall firewall ' + Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Log(Format('netsh %s -> %d', [Params, Code]))
  else
    Log('netsh failed to start: ' + Params);
end;

procedure RemoveFirewallRules();
begin
  Netsh('delete rule name="' + RuleAllow + '"');
  Netsh('delete rule name="' + RuleBlock + '"');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Exe: String;
  FindRec: TFindRec;
begin
  if CurStep = ssPostInstall then
  begin
    Exe := ExpandConstant('{app}\mirad.exe');
    RemoveFirewallRules();
    Netsh('add rule name="' + RuleAllow + '" dir=in action=allow protocol=TCP localport=7701 profile=private program="' + Exe + '" enable=yes');
    // On a Public network no allow rule applies, so Windows would ask
    // "allow public and private networks?" when Mira starts listening, and
    // "Allow" would open it on public Wi-Fi too. Say no up front.
    Netsh('add rule name="' + RuleBlock + '" dir=in action=block profile=public program="' + Exe + '" enable=yes');
    // Old camera DLLs renamed by an earlier upgrade, once nothing holds them.
    if FindFirst(ExpandConstant('{app}\mira_vcam.dll.old-*'), FindRec) then
    try
      repeat
        DeleteFile(ExpandConstant('{app}\') + FindRec.Name);
      until not FindNext(FindRec);
    finally
      FindClose(FindRec);
    end;
  end;
end;

// ---- uninstall ---------------------------------------------------------------

function InitializeUninstall(): Boolean;
var
  Form: TSetupForm;
  Info: TNewStaticText;
  Box: TNewCheckBox;
  OkButton, CancelButton: TNewButton;
begin
  DeleteSettings := Pos('/PURGESETTINGS', Uppercase(GetCmdTail())) > 0;
  Result := True;
  if UninstallSilent() then
    Exit;
  Form := CreateCustomForm(ScaleX(420), ScaleY(150), False, True);
  try
    Form.Caption := 'Uninstall Mira';
    Info := TNewStaticText.Create(Form);
    Info.Parent := Form;
    Info.Left := ScaleX(16);
    Info.Top := ScaleY(16);
    Info.Width := Form.ClientWidth - ScaleX(32);
    Info.AutoSize := False;
    Info.WordWrap := True;
    Info.Height := ScaleY(32);
    Info.Caption := 'Mira, its phone camera and its firewall rules will be removed. ' +
      'Your settings (paired phones, layouts, soundboard) are kept unless you tick the box.';
    Box := TNewCheckBox.Create(Form);
    Box.Parent := Form;
    Box.Left := ScaleX(16);
    Box.Top := ScaleY(60);
    Box.Width := Form.ClientWidth - ScaleX(32);
    Box.Height := ScaleY(20);
    Box.Caption := 'Also delete my Mira settings (' + ExpandConstant('{userappdata}') + '\mira)';
    Box.Checked := DeleteSettings;
    OkButton := TNewButton.Create(Form);
    OkButton.Parent := Form;
    OkButton.Caption := 'Uninstall';
    OkButton.Width := ScaleX(85);
    OkButton.Height := ScaleY(25);
    OkButton.Left := Form.ClientWidth - ScaleX(16 + 85 + 8 + 85);
    OkButton.Top := Form.ClientHeight - ScaleY(25 + 14);
    OkButton.ModalResult := mrOk;
    OkButton.Default := True;
    CancelButton := TNewButton.Create(Form);
    CancelButton.Parent := Form;
    CancelButton.Caption := 'Cancel';
    CancelButton.Width := ScaleX(85);
    CancelButton.Height := ScaleY(25);
    CancelButton.Left := Form.ClientWidth - ScaleX(16 + 85);
    CancelButton.Top := Form.ClientHeight - ScaleY(25 + 14);
    CancelButton.ModalResult := mrCancel;
    CancelButton.Cancel := True;
    Form.ActiveControl := OkButton;
    Result := Form.ShowModal() = mrOk;
    DeleteSettings := Box.Checked;
  finally
    Form.Free();
  end;
end;

procedure RemoveRunValue(RootKey: Integer);
var
  Value: String;
begin
  // Only ours: the value `mirad autostart on` (or the tray) wrote.
  if RegQueryStringValue(RootKey, RunKey, 'Mira', Value) and (Pos('mirad.exe', Lowercase(Value)) > 0) then
    RegDeleteValue(RootKey, RunKey, 'Mira');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Settings: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    StopMira();
    // The uninstaller runs elevated: HKCU is the account that approved UAC,
    // which is the signed-in user unless an admin typed other credentials.
    RemoveRunValue(HKEY_CURRENT_USER);
    RemoveRunValue(HKEY_LOCAL_MACHINE);
    RemoveFirewallRules();
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    Settings := ExpandConstant('{userappdata}\mira');
    if DeleteSettings and DirExists(Settings) then
    begin
      Log('deleting settings ' + Settings);
      DelTree(Settings, True, True, True);
    end;
  end;
end;
