; Per-user Inno Setup 6 installer. Build it with: pwsh tools/package.ps1 -Installer
; The script passes the staged package folder and the cargo version:
;   ISCC /DAppVersion=0.1.0 /DAppNumericVersion=0.1.0 /DPayloadDir=<folder> packaging\installer.iss
; User data (%APPDATA%\ytm-revamped, %LOCALAPPDATA%\ytm-revamped) is never installed or removed here.

#ifndef AppVersion
  #error Pass /DAppVersion=<cargo version>.
#endif
#ifndef AppNumericVersion
  #error Pass /DAppNumericVersion=<major.minor.patch>.
#endif
#ifndef PayloadDir
  #error Pass /DPayloadDir=<staged package folder>.
#endif

; tools/test-installer.ps1 -Upgrade builds its older install under the pre-rename name.
#ifndef AppName
  #define AppName "Sillon"
#endif
#define AppExe "ytm-revamped-gpui.exe"
; Never change this GUID: upgrades and the in-app updater (crates/app-runtime/src/updates.rs) find
; the install through it.
#define AppGuid "F46CB38E-1E8B-4620-8BE5-406373F4FF44"

; "name|name|..." of the payload files (the payload is flat), for the upgrade collision check.
#define ShippedFiles ""
#define FindHandle
#define FindResult
#sub AddShipped
  #expr ShippedFiles = ShippedFiles + FindGetFileName(FindHandle) + "|"
#endsub
#for {FindHandle = FindResult = FindFirst(AddBackslash(PayloadDir) + "*", 0); FindResult; FindResult = FindNext(FindHandle)} AddShipped
#if FindHandle
  #expr FindClose(FindHandle)
#endif
#if ShippedFiles == ""
  #error The payload folder has no files.
#endif

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Alxtoo
AppPublisherURL=https://github.com/Alxtoo/sillon
VersionInfoVersion={#AppNumericVersion}
; The full version: update-sign (crates/app-runtime/examples) signs only an installer stamped with
; the version it is asked to sign.
VersionInfoProductTextVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Upgrades reuse the registered folder and skip the folder page, so an install made before the
; rename keeps %LOCALAPPDATA%\Programs\YTM Revamped; new installs go to ...\Programs\Sillon.
UsePreviousAppDir=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\crates\app\assets\app.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
; The app holds this mutex while it runs (crates/app-gpui/src/main.rs); Setup and Uninstall wait for it.
AppMutex=Local\YtmRevamped.App
CloseApplications=yes
CloseApplicationsFilter=*.exe,*.dll,*.mjs
RestartApplications=no
OutputBaseFilename=ytm-revamped-{#AppVersion}-win-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

; Upgrades overwrite shipped files in place. When a release stops shipping a file, add its exact
; name here, one line each, never a wildcard or a folder:
;   Type: files; Name: "{app}\<file name>"
[InstallDelete]
; Shortcuts made before the product was renamed from "YTM Revamped" to Sillon.
Type: files; Name: "{autoprograms}\YTM Revamped.lnk"
Type: files; Name: "{autodesktop}\YTM Revamped.lnk"

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; The in-app updater runs Setup with /SILENT /SUPPRESSMSGBOXES /NORESTART /RELAUNCH: start the new version.
; It starts Setup only from the default profile, so the relaunch takes no --profile.
Filename: "{app}\{#AppExe}"; Flags: nowait; Check: Relaunch

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{' + '{#AppGuid}' + '}_is1';

function CreateMutexW(Attributes: THandle; InitialOwner: BOOL; Name: String): THandle;
  external 'CreateMutexW@kernel32.dll stdcall setuponly';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall setuponly';
function RegOpenKeyExW(Root: THandle; Name: String; Options, Access: DWORD; var Key: THandle): Longint;
  external 'RegOpenKeyExW@advapi32.dll stdcall setuponly';
function RegQueryValueExW(Key: THandle; Name: String; Reserved: THandle; var Kind: DWORD;
  Data: String; var Bytes: DWORD): Longint;
  external 'RegQueryValueExW@advapi32.dll stdcall setuponly';
function RegCloseKey(Key: THandle): Longint;
  external 'RegCloseKey@advapi32.dll stdcall setuponly';

// True if Setup was started with the bare /RELAUNCH switch.
function Relaunch(): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/RELAUNCH') = 0 then
      Result := True;
end;

// The updater starts Setup and then quits; wait up to 60 s for it to release the app mutex,
// because a silent Setup would otherwise abort at the AppMutex check that follows.
function InitializeSetup(): Boolean;
var
  Waited: Integer;
  SetupMutex: THandle;
begin
  // SetupMutex checks and creates separately, after InitializeSetup. Claim the name atomically
  // across sessions before waiting. Windows closes the non-inherited handle when Setup exits.
  Result := False;
  SetupMutex := CreateMutexW(0, False, 'Global\{#AppGuid}.Setup');
  if (SetupMutex = 0) or (DLLGetLastError = 183) then // ERROR_ALREADY_EXISTS
  begin
    if SetupMutex <> 0 then CloseHandle(SetupMutex);
    Log('Could not acquire the Sillon Setup mutex.');
    SuppressibleMsgBox('Close any other Sillon installer and try again.', mbError, MB_OK, IDOK);
    Exit;
  end;
  if Relaunch() then
  begin
    Waited := 0;
    while CheckForMutexes('Local\YtmRevamped.App') and (Waited < 60000) do
    begin
      Sleep(250);
      Waited := Waited + 250;
    end;
    // The app reports this log on its next start when the update did not complete.
    if Waited >= 60000 then
      Log('Sillon was still running after 60 s, so the update stopped. Close every Sillon window and install again.');
  end;
  Result := True;
end;

// True if Path is Parent or inside it. Both come from Normalized.
function SameOrInside(Path, Parent: String): Boolean;
begin
  Result := Copy(Path, 1, Length(Parent)) = Parent;
end;

function Normalized(Path: String): String;
begin
  // Lowercase only folds A-Z; user folder names can be non-ASCII.
  Result := AnsiLowercase(AddBackslash(ExpandFileName(Path)));
end;

function HasEntries(Dir: String): Boolean;
var
  F: TFindRec;
begin
  Result := False;
  if FindFirst(AddBackslash(Dir) + '*', F) then
  try
    repeat
      Result := (F.Name <> '.') and (F.Name <> '..');
    until Result or not FindNext(F);
  finally
    FindClose(F);
  end;
end;

function Numeric(S: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to Length(S) do
    if (S[I] < '0') or (S[I] > '9') then Exit;
  Result := True;
end;

// Keep the three core numbers followed by any prerelease identifiers. Validate build
// metadata too, but leave it out of precedence, as in the updater's cmp_precedence.
function ParseSemVer(S: String; var Parts: TArrayOfString): Boolean;
var
  I, P, BuildStart: Integer;
  Part, Build: String;
begin
  Result := False;
  Build := '';
  P := Pos('+', S);
  if P > 0 then
  begin
    Build := '.' + Copy(S, P + 1, MaxInt);
    SetLength(S, P - 1);
  end;
  P := Pos('-', S);
  if P = 0 then P := Length(S) + 1;
  if GetArrayLength(StringSplit(Copy(S, 1, P - 1), ['.'], stAll)) <> 3 then Exit;
  if P <= Length(S) then S[P] := '.';
  BuildStart := GetArrayLength(StringSplit(S, ['.'], stAll));
  Parts := StringSplit(S + Build, ['.'], stAll);
  for I := 0 to GetArrayLength(Parts) - 1 do
  begin
    Part := Parts[I];
    if Part = '' then Exit;
    for P := 1 to Length(Part) do
      if Pos(Part[P], '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-') = 0 then Exit;
    if (I < BuildStart) and Numeric(Part) and (Length(Part) > 1) and (Part[1] = '0') then Exit;
    // Rust semver stores the three core numbers as u64.
    if (I < 3) and (not Numeric(Part) or (Length(Part) > 20) or
       ((Length(Part) = 20) and (CompareStr(Part, '18446744073709551615') > 0))) then Exit;
  end;
  SetArrayLength(Parts, BuildStart);
  Result := True;
end;

function CompareSemVer(A, B: TArrayOfString): Integer;
var
  I, CountA, CountB: Integer;
begin
  CountA := GetArrayLength(A);
  CountB := GetArrayLength(B);
  for I := 0 to CountA - 1 do
  begin
    if I = CountB then Break;
    if Numeric(A[I]) <> Numeric(B[I]) then
    begin
      if Numeric(A[I]) then Result := -1 else Result := 1;
      Exit;
    end;
    if Numeric(A[I]) then
    begin
      Result := Length(A[I]) - Length(B[I]);
      if Result <> 0 then Exit;
    end;
    Result := CompareStr(A[I], B[I]);
    if Result <> 0 then Exit;
  end;
  // A stable version beats any prerelease. Otherwise the longer matching prefix wins.
  Result := CountA - CountB;
  if (CountA = 3) or (CountB = 3) then Result := -Result;
end;

function ReadRegistration(Key: THandle; Name: String; var Value: String): Boolean;
var
  Kind, Bytes: DWORD;
begin
  // Match the updater's bounded REG_SZ reads, including rejection of embedded NULs.
  SetLength(Value, 1024);
  Bytes := 2 * Length(Value);
  Result := (RegQueryValueExW(Key, Name, 0, Kind, Value, Bytes) = 0) and
    (Kind = 1) and (Bytes >= 4) and (Bytes mod 2 = 0) and (Pos(#0, Value) = Bytes div 2);
  if Result then SetLength(Value, Bytes div 2 - 1);
end;

function CheckRegistration(var Dir: String): String;
var
  Key: THandle;
  Status, Order: Integer;
  Version: String;
  Installed, Target: TArrayOfString;
begin
  Result := '';
  Dir := '';
  Status := RegOpenKeyExW(HKCU, UninstallKey, 0, $0101, Key); // KEY_WOW64_64KEY | KEY_QUERY_VALUE
  if Status = 2 then Exit; // Only ERROR_FILE_NOT_FOUND means a first install.
  Result := 'Cannot verify the existing Sillon installation. Setup stopped.';
  if Status <> 0 then Exit;
  try
    if not ReadRegistration(Key, 'Inno Setup: App Path', Dir) or
       not ReadRegistration(Key, 'DisplayVersion', Version) then Exit;
  finally
    RegCloseKey(Key);
  end;
  if not ParseSemVer(Version, Installed) or not ParseSemVer('{#AppVersion}', Target) then Exit;
  Order := CompareSemVer(Target, Installed);
  // Only a manual repair may reinstall the identical build.
  if (Order < 0) or ((Order = 0) and (Relaunch() or (Version <> '{#AppVersion}'))) then
    Result := 'Sillon ' + Version + ' is already installed. Setup requires a newer version.'
  else
    Result := '';
end;

// True if the previous install's SHA256SUMS.txt ("<64 hex>  <name>" lines) lists Name.
function Listed(Name: String; Manifest: TArrayOfString): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 0 to GetArrayLength(Manifest) - 1 do
    if AnsiLowercase(Trim(Copy(Manifest[I], 67, MaxInt))) = AnsiLowercase(Name) then
    begin
      Result := True;
      Exit;
    end;
end;

// Files this release ships that already sit in the registered folder although the previous
// release did not install them: an upgrade would overwrite them and Uninstall delete them.
// SHA256SUMS.txt itself is always ours. A missing manifest lists nothing, so Setup refuses.
function Unowned(): String;
var
  Manifest: TArrayOfString;
  Names, Name: String;
  P: Integer;
begin
  Result := '';
  if not LoadStringsFromFile(ExpandConstant('{app}\SHA256SUMS.txt'), Manifest) then
    SetArrayLength(Manifest, 0);
  Names := '{#ShippedFiles}';
  while Names <> '' do
  begin
    P := Pos('|', Names);
    Name := Copy(Names, 1, P - 1);
    Delete(Names, 1, P);
    if (CompareText(Name, 'SHA256SUMS.txt') <> 0) and FileExists(ExpandConstant('{app}\') + Name) and
       not Listed(Name, Manifest) then
      Result := Result + #13#10 + Name;
  end;
end;

// Setup overwrites and Uninstall removes files in {app}; keep it apart from the user data folders.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  App, Roaming, Local, Foreign, RegisteredDir: String;
begin
  // Re-read after the app wait, under the Setup mutex, before any installation writes.
  Result := CheckRegistration(RegisteredDir);
  if Result <> '' then Exit;
  App := Normalized(ExpandConstant('{app}'));
  Roaming := Normalized(ExpandConstant('{userappdata}\ytm-revamped'));
  Local := Normalized(ExpandConstant('{localappdata}\ytm-revamped'));
  if SameOrInside(App, Roaming) or SameOrInside(App, Local) or
     SameOrInside(Roaming, App) or SameOrInside(Local, App) then
    Result := 'Choose an install folder outside the app data folders ' +
      ExpandConstant('{userappdata}\ytm-revamped and {localappdata}\ytm-revamped') + '.'
  // Only an upgrade of the registered folder may write into a folder that already has files:
  // anywhere else a shipped name could replace a file Setup never owned, and Uninstall delete it.
  else if ((RegisteredDir = '') or (Normalized(RegisteredDir) <> App)) and
          HasEntries(ExpandConstant('{app}')) then
    Result := 'Choose a new or empty install folder: ' + ExpandConstant('{app}') + ' already contains files.'
  else
  begin
    Foreign := Unowned();
    if Foreign <> '' then
      Result := 'Move these files out of ' + ExpandConstant('{app}') +
        ' and run Setup again. Sillon did not install them, and this version ships files with the same names:' + Foreign;
  end;
end;
