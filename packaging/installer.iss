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
begin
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

// The folder this AppId is registered in, or '' before the first install.
function RegisteredDir(): String;
begin
  if not RegQueryStringValue(HKA, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{' + '{#AppGuid}' + '}_is1',
                             'Inno Setup: App Path', Result) then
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
  App, Roaming, Local, Foreign: String;
begin
  Result := '';
  App := Normalized(ExpandConstant('{app}'));
  Roaming := Normalized(ExpandConstant('{userappdata}\ytm-revamped'));
  Local := Normalized(ExpandConstant('{localappdata}\ytm-revamped'));
  if SameOrInside(App, Roaming) or SameOrInside(App, Local) or
     SameOrInside(Roaming, App) or SameOrInside(Local, App) then
    Result := 'Choose an install folder outside the app data folders ' +
      ExpandConstant('{userappdata}\ytm-revamped and {localappdata}\ytm-revamped') + '.'
  // Only an upgrade of the registered folder may write into a folder that already has files:
  // anywhere else a shipped name could replace a file Setup never owned, and Uninstall delete it.
  else if ((RegisteredDir() = '') or (Normalized(RegisteredDir()) <> App)) and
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
