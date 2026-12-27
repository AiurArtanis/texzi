; The installer is per-user and never touches Texzi's settings/recovery folders.
; Keep Inno's own uninstaller outside App, the exact root NSH may replace.
[Setup]
AppId=Texzi.Windows.x64
AppName=Texzi
AppVersion={#TexziVersion}
VersionInfoVersion={#TexziNumeric}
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
OutputBaseFilename=texzi-v{#TexziVersion}-win-x64-setup
Compression=lzma2
SolidCompression=yes
SetupIconFile=..\crates\texzi-app\assets\app.ico

[Files]
Source: "{#Payload}\*"; Excludes: "\texzi-install.sha256"; DestDir: "{app}\Incoming"; Flags: onlyifdoesntexist recursesubdirs uninsneveruninstall
Source: "{#Payload}\texzi-install.sha256"; DestDir: "{app}\Incoming"; Flags: uninsneveruninstall; AfterInstall: ActivatePayload

[Icons]
Name: "{userprograms}\Texzi"; Filename: "{app}\App\texzi-app.exe"; WorkingDir: "{app}\App"; AppUserModelID: "dev.texzi.windows"

[Registry]
Root: HKCU; Subkey: "Software\Texzi\Installer"; ValueType: string; ValueName: "AppRoot"; ValueData: "{app}\App"
[Code]
const
  OwnerKey = 'Software\Texzi\Installer';
  FolderVerb = 'Software\Classes\Directory\shell\Texzi';
  BackgroundVerb = 'Software\Classes\Directory\Background\shell\Texzi';

  Inventory = 'texzi-install.sha256';

  JumpAppID = 'dev.texzi.windows';

type
  // Keep the unused COM slots in SDK order. Only invoke documented clears.
  ITexziDestinations = interface(IUnknown)
    '{12337D35-94C6-48A0-BCE7-6A9C69D4D600}'
    function SetAppID(AppID: String): HResult;
    procedure UnusedRemove;
    function RemoveAllDestinations: HResult;
  end;
  ITexziJumpList = interface(IUnknown)
    '{6332DEBF-87B5-4670-90C0-5E57B408A49E}'
    procedure UnusedApp;
    procedure UnusedBegin;
    procedure UnusedCategory;
    procedure UnusedKnown;
    procedure UnusedTasks;
    procedure UnusedCommit;
    procedure UnusedRemoved;
    function DeleteList(AppID: String): HResult;
  end;

var
  Switched, HadOriginal, Committed: Boolean;

function FileAttrs(Path: String): Integer;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo,
  MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := 'If portable Texzi is running, save your documents and exit it before opening the installed version. This releases the Blitz shortcut. Setup will not close it for you.' +
    NewLine + NewLine + MemoDirInfo;
end;

function PlainDirectory(const Path: String): Boolean;
begin
  Result := (FileAttrs(Path) and $410) = $10;
end;

function SafeRoot: Boolean;
begin
  Result := (ExpandConstant('{app}') = ExpandConstant('{localappdata}\Programs\Texzi')) and
    PlainDirectory(ExpandConstant('{localappdata}')) and
    ((FileAttrs(ExpandConstant('{localappdata}\Programs')) = -1) or
      PlainDirectory(ExpandConstant('{localappdata}\Programs'))) and
    ((FileAttrs(ExpandConstant('{app}')) = -1) or PlainDirectory(ExpandConstant('{app}')));
end;

function OwnsApp: Boolean;
var
  Location: String;
begin
  Result := RegQueryStringValue(HKCU, OwnerKey, 'AppRoot', Location) and
    (Location = ExpandConstant('{app}\App'));
end;

// Walk real entries, never construct paths from a mutable manifest.
function KnownName(const Name: String): Boolean;
begin
  Result := (Name = 'texzi-app.exe') or (Name = 'texzi.exe') or
    (Name = 'build-identity.txt') or (Name = 'SHA256SUMS.txt') or
    (Name = 'LICENSE') or (Name = 'RUN.md') or (Name = 'sbom.json') or
    (Pos('licenses/', Name) = 1);
end;

function Walk(const Dir, Prefix: String; const Rows: TArrayOfString;
  var Count: Integer; Removing: Boolean): Boolean;
var
  F: TFindRec;
  Name, Path, Row: String;
  I: Integer;
  Found: Boolean;
begin
  Result := False;
  if not PlainDirectory(Dir) then exit;
  if not FindFirst(Dir + '\*', F) then exit;
  try
    repeat
      if (F.Name <> '.') and (F.Name <> '..') then begin
        Name := Prefix + F.Name;
        Path := Dir + '\' + F.Name;
        if (F.Attributes and $400) <> 0 then exit;
        if (F.Attributes and $10) <> 0 then begin
          if (Name <> 'licenses') and (Pos('licenses/', Name) <> 1) then exit;
          Found := False;
          for I := 3 to GetArrayLength(Rows) - 1 do
            if Pos(Name + '/', Copy(Rows[I], 67, Length(Rows[I]))) = 1 then Found := True;
          if not Found then exit;
          if not Walk(Path, Name + '/', Rows, Count, Removing) then exit;
          if Removing and not RemoveDir(Path) then exit;
        end else if Name <> Inventory then begin
          if not KnownName(Name) then exit;
          Row := Lowercase(GetSHA256OfFile(Path)) + '  ' + Name;
          Found := False;
          for I := 3 to GetArrayLength(Rows) - 1 do
            if Rows[I] = Row then Found := True;
          if not Found then exit;
          Count := Count + 1;
          if Removing and not DeleteFile(Path) then exit;
        end;
      end;
    until not FindNext(F);
  finally
    FindClose(F);
  end;
  Result := True;
end;

function InventoryOK(const Dir: String; Removing, Incoming: Boolean): Boolean;
var
  Rows: TArrayOfString;
  Count: Integer;
  Current: String;
  Installed, Requested: Int64;
begin
  Result := False;
  if not PlainDirectory(Dir) or ((FileAttrs(Dir + '\' + Inventory) and $410) <> 0) then exit;
  if not LoadStringsFromFile(Dir + '\' + Inventory, Rows) then exit;
  if (GetArrayLength(Rows) < 10) or (GetArrayLength(Rows) > 8194) then exit;
  if (Rows[0] <> 'dev.texzi.windows') or (Rows[1] <> 'x86_64-pc-windows-msvc') then exit;
  if Incoming and (Rows[2] <> '{#TexziVersion}') then exit;
  if not Removing then begin
    Current := Rows[2];
    if Current = '0.7.2-build2' then
      Current := '0.7.2.2'
    else begin
      if Pos('-dev.', Current) > 0 then
        Current := Copy(Current, 1, Pos('-dev.', Current) - 1);
      Current := Current + '.0';
    end;
    if not StrToVersion(Current, Installed) or
       not StrToVersion('{#TexziNumeric}', Requested) then exit;
    if ComparePackedVersion(Installed, Requested) > 0 then exit;
    if (ComparePackedVersion(Installed, Requested) = 0) and
       (Pos('-dev.', '{#TexziVersion}') > 0) and (Rows[2] <> '{#TexziVersion}') then exit;
  end;
  Count := 0;
  if not Walk(Dir, '', Rows, Count, False) or (Count <> GetArrayLength(Rows) - 3) then exit;
  if Removing then begin
    Count := 0;
    if not Walk(Dir, '', Rows, Count, True) then exit;
    if not DeleteFile(Dir + '\' + Inventory) or not RemoveDir(Dir) then exit;
  end;
  Result := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not SafeRoot then
    Result := 'Texzi requires its per-user folder without links.'
  else if (FileAttrs(ExpandConstant('{app}\App')) <> -1) and
          not PlainDirectory(ExpandConstant('{app}\App')) then
    Result := 'The program folder is not a regular directory.'
  else if (FileAttrs(ExpandConstant('{app}\Incoming')) <> -1) or
          (FileAttrs(ExpandConstant('{app}\Previous')) <> -1) then
    Result := 'A previous operation left files here. Review them before retrying.'
  else if DirExists(ExpandConstant('{app}\App')) and
    (not OwnsApp or not InventoryOK(ExpandConstant('{app}\App'), False, False)) then
    Result := 'The installation has extra or changed files, links or a newer version. Nothing was replaced.'
  else if RegValueExists(HKCU, OwnerKey, 'AppRoot') and not OwnsApp then
    Result := 'Another installation owns this registration.';
end;

procedure ActivatePayload;
var
  Current: String;
begin
  Current := ExpandConstant('{app}\App');
  if not SafeRoot or not InventoryOK(ExpandConstant('{app}\Incoming'), False, True) then
    RaiseException('Could not verify Texzi files.');
  if DirExists(Current) then begin
    if not OwnsApp or not InventoryOK(Current, False, False) then
      RaiseException('The existing installation changed.');
    HadOriginal := RenameFile(Current, ExpandConstant('{app}\Previous'));
    if not HadOriginal then RaiseException('Close all Texzi windows before updating.');
  end;
  Switched := RenameFile(ExpandConstant('{app}\Incoming'), Current);
  if not Switched then RaiseException('Could not activate this version.');
end;

procedure DeinitializeSetup;
begin
  if Committed or (not Switched and not HadOriginal) then exit;
  if not SafeRoot then exit;
  if Switched then RenameFile(ExpandConstant('{app}\App'), ExpandConstant('{app}\Incoming'));
  if HadOriginal then RenameFile(ExpandConstant('{app}\Previous'), ExpandConstant('{app}\App'));
end;

function OwnCommand: String;
begin
  Result := '"' + ExpandConstant('{app}\App\texzi-app.exe') + '" "--workspace" "%V\."';
end;

function OwnVerbs: Boolean;
var
  Value: String;
begin
  Result := RegQueryStringValue(HKCU, OwnerKey, 'OwnVerbs', Value) and (Value = '1');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  OK: Boolean;
begin
  if CurStep <> ssPostInstall then exit;
  Committed := True;
  if HadOriginal then InventoryOK(ExpandConstant('{app}\Previous'), True, False);
  if HadOriginal then exit;
  if not RegValueExists(HKCU, OwnerKey, 'DefaultBlitzShortcut') then begin
    if RegWriteStringValue(HKCU, OwnerKey, 'DefaultBlitzShortcut', 'Ctrl+Win+B') then
      RegWriteStringValue(HKCU, OwnerKey, 'OwnDefault', '1');
  end;
  { Never repair somebody else's registration or undo a user's choice on upgrade. }
  OK := False;
  if not RegKeyExists(HKCU, FolderVerb) and not RegKeyExists(HKCU, BackgroundVerb) then begin
    if Exec(ExpandConstant('{app}\App\texzi.exe'), 'context-menu install',
        ExpandConstant('{app}\App'), SW_HIDE, ewWaitUntilTerminated, Code) then
      OK := Code = 0;
    if OK then RegWriteStringValue(HKCU, OwnerKey, 'OwnVerbs', '1');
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

procedure RemoveInstalledJumpList;
var
  ObjectRef: IUnknown;
  History: ITexziDestinations;
  JumpList: ITexziJumpList;
begin
  try
    ObjectRef := CreateComObject(StringToGuid('{86C14003-4D6B-4EF3-A7B4-0506663B2E68}'));
    History := ITexziDestinations(ObjectRef);
    OleCheck(History.SetAppID(JumpAppID));
  except
    Log('Unable to bind to the installed Texzi AppID. Skipping Jump List cleanup.');
    exit;
  end;
  try
    OleCheck(History.RemoveAllDestinations);
  except
    Log('Unable to clear the installed Texzi recent destinations.');
  end;
  try
    ObjectRef := CreateComObject(StringToGuid('{77F10CF0-3DB5-4966-B520-B7C54FD35ED6}'));
    JumpList := ITexziJumpList(ObjectRef);
    OleCheck(JumpList.DeleteList(JumpAppID));
  except
    Log('Unable to remove the installed Texzi Jump List.');
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Value: String;
begin
  if CurUninstallStep <> usUninstall then exit;
  if not SafeRoot or not OwnsApp then exit;
  RemoveInstalledJumpList;
  if not InventoryOK(ExpandConstant('{app}\App'), True, False) then
    SuppressibleMsgBox('Changed or additional files were preserved in the program folder.',
      mbInformation, MB_OK, IDOK);
  if OwnVerbs then begin
    RemoveOwnedVerb(FolderVerb);
    RemoveOwnedVerb(BackgroundVerb);
    RegDeleteValue(HKCU, OwnerKey, 'OwnVerbs');
  end;
  if RegQueryStringValue(HKCU, OwnerKey, 'OwnDefault', Value) and (Value = '1') then begin
    if RegQueryStringValue(HKCU, OwnerKey, 'DefaultBlitzShortcut', Value) and (Value = 'Ctrl+Win+B') then
      RegDeleteValue(HKCU, OwnerKey, 'DefaultBlitzShortcut');
    RegDeleteValue(HKCU, OwnerKey, 'OwnDefault');
  end;
  RegDeleteValue(HKCU, OwnerKey, 'AppRoot');
  RegDeleteKeyIfEmpty(HKCU, OwnerKey);
end;
