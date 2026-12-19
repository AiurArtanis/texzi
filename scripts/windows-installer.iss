; The installer is per-user and never touches Texzi's settings/recovery folders.
; Keep Inno's own uninstaller outside App, the exact root NSH may replace.
[Setup]
AppId=Texzi.Windows.x64
AppName=Texzi
AppVersion={#AppVersion}
VersionInfoVersion={#FileVersion}.0
AppPublisher=AiurArtanis
AppPublisherURL=https://github.com/AiurArtanis/texzi
AppUpdatesURL=https://github.com/AiurArtanis/texzi/releases/latest
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
DefaultDirName={localappdata}\Programs\Texzi
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=no
CloseApplications=no
RestartApplications=no
ChangesAssociations=yes
UninstallDisplayIcon={app}\App\texzi-app.exe
OutputBaseFilename=texzi-v{#AppVersion}-win-x64-setup
Compression=lzma2
SolidCompression=yes
SetupIconFile=..\crates\texzi-app\assets\app.ico

[Files]
Source: "{#Payload}\*"; DestDir: "{app}\App"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\Texzi"; Filename: "{app}\App\texzi-app.exe"; WorkingDir: "{app}\App"

[Registry]
Root: HKCU; Subkey: "Software\Texzi\Installer"; ValueType: string; ValueName: "AppRoot"; ValueData: "{app}\App"
; User preferences, including a cleared shortcut, always take priority.
Root: HKCU; Subkey: "Software\Texzi\Installer"; ValueType: string; ValueName: "DefaultBlitzShortcut"; ValueData: "Ctrl+Win+B"; Flags: createvalueifdoesntexist

[Code]
const
  OwnerKey = 'Software\Texzi\Installer';
  FolderVerb = 'Software\Classes\Directory\shell\Texzi';
  BackgroundVerb = 'Software\Classes\Directory\Background\shell\Texzi';

function OwnsApp: Boolean;
var
  Location: String;
begin
  Result := RegQueryStringValue(HKCU, OwnerKey, 'AppRoot', Location) and
    (Location = ExpandConstant('{app}\App'));
end;

function CanUpgrade: Boolean;
var
  Lines: TArrayOfString;
  Installed, Requested: Int64;
  I: Integer;
begin
  Result := False;
  if not OwnsApp or not FileExists(ExpandConstant('{app}\App\texzi-install.json')) or
     not LoadStringsFromFile(ExpandConstant('{app}\App\build-identity.txt'), Lines) then exit;
  if not StrToVersion('{#FileVersion}.0', Requested) then exit;
  for I := 0 to GetArrayLength(Lines) - 1 do
    if Pos('version=', Lines[I]) = 1 then begin
      if Pos('-dev.', Lines[I]) > 0 then
        Lines[I] := Copy(Lines[I], 1, Pos('-dev.', Lines[I]) - 1);
      if StrToVersion(Copy(Lines[I], 9, Length(Lines[I])) + '.0', Installed) then
        Result := ComparePackedVersion(Installed, Requested) <= 0;
      exit;
    end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if ExpandConstant('{app}') <> ExpandConstant('{localappdata}\Programs\Texzi') then
    Result := 'Texzi can only be installed in its per-user folder.'
  else if DirExists(ExpandConstant('{app}\App')) and not CanUpgrade then
    Result := 'The existing folder is not this installation or contains a newer version. Nothing was replaced.'
  else if RegValueExists(HKCU, OwnerKey, 'AppRoot') and not OwnsApp then
    Result := 'Another installation owns this registration.';
end;

function OwnCommand: String;
begin
  Result := '"' + ExpandConstant('{app}\App\texzi-app.exe') + '" "--workspace" "%V\."';
end;

function CompatibleVerb(const Key: String): Boolean;
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, Key + '\command', '', Command) then
    Result := Command = OwnCommand
  else
    Result := not RegValueExists(HKCU, Key + '\command', '');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  OK: Boolean;
begin
  if CurStep <> ssPostInstall then exit;
  OK := False;
  if CompatibleVerb(FolderVerb) and CompatibleVerb(BackgroundVerb) then begin
    if Exec(ExpandConstant('{app}\App\texzi.exe'), 'context-menu install',
        ExpandConstant('{app}\App'), SW_HIDE, ewWaitUntilTerminated, Code) then
      OK := Code = 0;
  end;
  if not OK then
    SuppressibleMsgBox('Could not register the Explorer menu. Check the existing entries in Texzi settings.',
      mbInformation, MB_OK, IDOK);
end;

procedure RemoveOwnedVerb(const Key: String);
var
  Value: String;
begin
  if not RegQueryStringValue(HKCU, Key + '\command', '', Value) or (Value <> OwnCommand) then exit;
  if not RegDeleteValue(HKCU, Key + '\command', '') then exit;
  if RegQueryStringValue(HKCU, Key, 'Icon', Value) and
     (Value = '"' + ExpandConstant('{app}\App\texzi-app.exe') + '",0') then
    RegDeleteValue(HKCU, Key, 'Icon');
  if RegQueryStringValue(HKCU, Key, '', Value) and (Value = '在 Texzi 中打开') then
    RegDeleteValue(HKCU, Key, '');
  RegDeleteKeyIfEmpty(HKCU, Key + '\command');
  RegDeleteKeyIfEmpty(HKCU, Key);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Value: String;
begin
  if CurUninstallStep <> usUninstall then exit;
  if not OwnsApp then exit;
  RemoveOwnedVerb(FolderVerb);
  RemoveOwnedVerb(BackgroundVerb);
  if RegQueryStringValue(HKCU, OwnerKey, 'DefaultBlitzShortcut', Value) and (Value = 'Ctrl+Win+B') then
    RegDeleteValue(HKCU, OwnerKey, 'DefaultBlitzShortcut');
  RegDeleteValue(HKCU, OwnerKey, 'AppRoot');
  RegDeleteKeyIfEmpty(HKCU, OwnerKey);
end;
