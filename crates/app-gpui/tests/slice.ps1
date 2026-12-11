param([string]$Package="$env:SILLON_NATIVE_ROOT\p11.5e\pkg",[string]$Name='network-1',[switch]$Fixture,[switch]$A11y,[switch]$SearchScenario,[switch]$NowLike,[switch]$QueueScenario,[switch]$SettingsScenario,[switch]$HistoryScenario,[switch]$OrganisationScenario,[switch]$SmartDjScenario,[switch]$SmartPlaylistAiScenario,[switch]$SmartDjFunctionalOnly,[switch]$SmartDjGalleryOnly,[switch]$OrganisationFunctionalOnly,[switch]$OrganisationCaptures,[switch]$ResourceSanity,[switch]$ExtensionScenario,[switch]$ExtensionPersisted,[switch]$P115dScenario,[switch]$P115dSeed,[switch]$P115eScenario,[switch]$P115eFunctionalOnly,[switch]$FirstFrame,[switch]$SettingsGallery,[switch]$Navigation,[switch]$Cancellation,[ValidateSet('gpui','slint')][string]$Frontend='gpui',[switch]$Oversize,[switch]$AccountRegression,[switch]$Platform,[switch]$TrayQuit,[switch]$HotkeyCollision,[string]$MockScript="$env:SILLON_NATIVE_ROOT\p11.5e\mock-ai.mjs",[ValidateSet('','mini-main','tray-mini')][string]$TeardownOrder='')
$ErrorActionPreference='Stop'
if($Frontend -eq 'slint' -and -not (Test-Path -LiteralPath (Join-Path $Package 'ytm-revamped.exe'))){throw 'Historical Slint run requires -Package <explicit archived Slint payload>; current ZIPs are GPUI-only'}
$root="$env:SILLON_NATIVE_ROOT\p11.5e\profiles\"
if($SmartPlaylistAiScenario){
 if(-not $Fixture -or $Frontend -ne 'gpui'){throw 'Smart Playlist AI requires the GPUI fixture'}
 $SmartDjScenario=$true
 $root="$env:SILLON_NATIVE_ROOT\p11.5g\profiles\"
 $MockScript=Join-Path $PSScriptRoot 'smart-playlist-mock.mjs'
}
$env:TEMP=Join-Path $root 'unit-temp'
$env:TMP=$env:TEMP
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$profile=[IO.Path]::GetFullPath((Join-Path $root $Name))
if(-not $profile.StartsWith($root,[StringComparison]::OrdinalIgnoreCase)){throw 'Profile must stay under the synthetic root'}
if(Test-Path $profile){throw 'Use a fresh synthetic profile'}
New-Item -ItemType Directory "$profile\config" -Force|Out-Null
"volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false" | Set-Content "$profile\config\config.toml"
if($A11y){
 "`n[appearance]`naccent_source = 'artwork'`nmotion = 'reduced'" | Add-Content "$profile\config\config.toml"
}
if($Platform -or $TeardownOrder){
 if(-not $Fixture){throw 'Platform run requires silent fixture'}
 "volume = 3.0`n[integrations]`ntray = true`nclose_to_tray = false`nmedia_controls = true" | Set-Content "$profile\config\config.toml"
}
if($Platform) {
 @'

[shortcuts]
global_enabled = true
global_actions = ['mini']
[shortcuts.bindings]
mini = 'Ctrl+Alt+Shift+F11'
'@ | Add-Content "$profile\config\config.toml" -Encoding ASCII
}
if($FirstFrame) { "`n[appearance]`ntheme = 'midnight'`naccent = 'iris'`ndensity = 'compact'`ntext_scale = 120`nmotion = 'reduced'" | Add-Content "$profile\config\config.toml" }
if($Fixture) {
 New-Item -ItemType Directory "$profile\data\cache\img" -Force|Out-Null
 $env:P112_PROFILE=$profile
 @"
import os,struct,zlib,pathlib
def chunk(t,b):return struct.pack('>I',len(b))+t+b+struct.pack('>I',zlib.crc32(t+b)&0xffffffff)
palettes=[(24,110,130),(163,95,54),(68,100,142),(118,84,130),(74,127,99),(174,137,75),(110,84,75)]
for index,(r,g,b) in enumerate(palettes):
    name='p112fixture' if index==0 else f'p113album{index-1}'
    url=f'https://i.ytimg.com/vi/{name}/default.jpg'.encode()
    h=0xcbf29ce484222325
    for byte in url:h=((h^byte)*0x100000001b3)&0xffffffffffffffff
    w=1024;raw=bytearray()
    for y in range(w):
        raw.append(0)
        for x in range(w):
            band=((x+y//2+index*21)//35)%2
            disk=((x-128)**2+(y-128)**2)**0.5
            factor=(0.35 if 48<disk<92 else 0.8)+band*0.16
            raw.extend([int(r*factor),int(g*factor),int(b*factor),255])
    png=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',w,w,8,6,0,0,0))+chunk(b'IDAT',zlib.compress(raw))+chunk(b'IEND',b'')
    (pathlib.Path(os.environ['P112_PROFILE'])/'data/cache/img'/f'{h:016x}.img').write_bytes(png)

"@ | python -
}
if($Fixture) { 'interrupted synthetic write' | Set-Content "$profile\data\cache\img\stale.tmp" }
# Only the account/slice fixture starts with an invented, locally encrypted session.
if($Fixture -and -not ($A11y -or $Oversize -or $Platform -or $TeardownOrder)) {
 Add-Type -AssemblyName System.Security
 $cookie=@{name='SAPISID';value='synthetic-p113-r2';domain='youtube.com';include_subdomains=$true;path='/';expires=$null;secure=$true;http_only=$true}
 $json=@{version=1;session_id=113;cookies=@($cookie)}|ConvertTo-Json -Depth 4 -Compress
 $cipher=[Security.Cryptography.ProtectedData]::Protect([Text.Encoding]::UTF8.GetBytes($json),[Text.Encoding]::UTF8.GetBytes('ytm-revamped/session/v1'),[Security.Cryptography.DataProtectionScope]::CurrentUser)
 [IO.File]::WriteAllBytes("$profile\config\session.bin",$cipher)
}
if($ExtensionScenario) { if(-not $Fixture){throw "Extensions require offline fixture"}; . "$PSScriptRoot/extension-seed.ps1" }
if($P115dScenario -or $P115dSeed) { if(-not $Fixture){throw "P11.5d requires offline fixture"}; . "$PSScriptRoot/p115d-seed.ps1" }
. "$PSScriptRoot/windows.ps1"
function Assert-SafeVolumeCommands {
 $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 $volumes=[regex]::Matches($logs,'GPUI volume command percent=([0-9.]+)')
 if($volumes.Count -eq 0){throw 'No verified app volume command before playback'}
 foreach($v in $volumes){if([double]$v.Groups[1].Value -gt 5){throw 'Volume command exceeds 5%; aborting'}}
}
function Assert-SafeVolume($VolumeNode) {
 Assert-SafeVolumeCommands
 if($VolumeNode){
  $v=$VolumeNode.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
 }elseif($Frontend -eq 'gpui'){
  $v=Read-ShellVolume $p $hwnd
 }else{
  $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Volume')))
  if($null -eq $node){throw 'Cannot verify volume'}
  $v=$node.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
 }
 if(-not ($v -ge 0 -and $v -le 5)){throw "Unsafe volume $v"}
}
function Invoke-Name([string]$name) {
 if($name -match '^(Play|Next|Previous|Fixture track)'){Assert-SafeVolume}
 $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)
 $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
 if($null -eq $node){
  for($attempt=0;$attempt -lt 20 -and $null -eq $node;$attempt++) {
   Start-Sleep -Milliseconds 100
   $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
   $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
  }
 }
 if($null -eq $node){throw "Missing UIA control after provider readiness wait: $name"}
 $pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)){$pattern.Expand()}
 else{throw "Missing Invoke, Toggle or Expand: $name"}
}
# Signed in: the title bar shows the Account avatar (its menu holds Sign out); signed out: the Sign in pill.
function Assert-AccountAction([bool]$signedIn) {
 $deadline=[DateTime]::UtcNow.AddSeconds(5)
 do {
  $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  $names=@($nodes|ForEach-Object{$_.Current.Name})
  if(($names -contains 'Account') -eq $signedIn -and ($names -contains 'Sign in') -ne $signedIn){return}
  Start-Sleep -Milliseconds 100
 } while([DateTime]::UtcNow -lt $deadline)
 $names|ConvertTo-Json|Set-Content "$profile\account-action-failure.json"
 throw 'Account actions do not match the synthetic session after bounded readiness wait'
}
function Invoke-SignOut {
 Invoke-Name 'Account';Start-Sleep -Milliseconds 400
 Invoke-Name 'Sign out'
}
# Redesign r2 rows have no inline Play next: open the focused row's menu with the Menu key
# (window messages to this app only), then pick Play next.
function Invoke-PlayNext {
 [void][SliceWindow]::PostMessage($hwnd,0x100,[IntPtr]0x5D,[IntPtr]::Zero);[void][SliceWindow]::PostMessage($hwnd,0x101,[IntPtr]0x5D,[IntPtr]::Zero)
 Start-Sleep -Milliseconds 600
 Invoke-Name 'Play next';Start-Sleep -Milliseconds 300
}
# Redesign r2 rows have no inline "Track actions" button: right-click the topmost visible track row
# with window messages to this app only (as suggestion-steps.ps1), without focusing or playing it.
function Open-RowMenu([string]$name='Fixture track *  *') {
 $button=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button)
 $until=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $row=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,$button)|Where-Object{$_.Current.Name -like $name -and -not $_.Current.IsOffscreen}|Sort-Object{$_.Current.BoundingRectangle.Top},{$_.Current.BoundingRectangle.Left})|Select-Object -First 1
  if(-not $row){Start-Sleep -Milliseconds 100}
 } while(-not $row -and [DateTime]::UtcNow -lt $until)
 if(-not $row){throw "Missing track row for its menu: $name"}
 $b=$row.Current.BoundingRectangle
 $pt=[SliceWindow+Point]::new();$pt.x=[int]($b.Left+[Math]::Min(100,$b.Width/2));$pt.y=[int]($b.Top+$b.Height/2)
 [void][SliceWindow]::ScreenToClient($hwnd,[ref]$pt)
 $point=[IntPtr](($pt.y -shl 16) -bor ($pt.x -band 65535))
 [void][SliceWindow]::SendMessage($hwnd,0x204,[IntPtr]2,$point)
 [void][SliceWindow]::SendMessage($hwnd,0x205,[IntPtr]0,$point)
 Start-Sleep -Milliseconds 300
}
# GPUI logs this at startup on machines without the AMD AGS library; it is not an app lifecycle error.
function Get-LifecycleErrors([string]$logs) {
 @($logs -split "`n" | Where-Object {$_ -match ' ERROR ' -and $_ -notmatch 'Failed to get gpu driver info: Loading dll: amd_ags_x64\.dll: The specified module could not be found\. \(0x8007007E\)'})
}
function Invoke-Suggestion($option) {
 $button=$option.FindFirst([System.Windows.Automation.TreeScope]::Children,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button)))
 if(-not $button){throw 'Suggestion has no activation button'}
 $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}
function Search([string]$query) {
 $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Edit)
 $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
 if($null -eq $node){throw 'Missing search input'}
 $node.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($query)
 if($Frontend -eq 'gpui') {
  # Enter/IME are exercised in TestAppContext; native setup uses UIA without foreground input.
  $suggestionCondition=New-Object System.Windows.Automation.AndCondition(
   (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$query)),
   (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem)))
  $deadline=[DateTime]::UtcNow.AddSeconds(12)
  do {
   $suggestion=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$suggestionCondition)
   if($suggestion -and -not $suggestion.Current.IsOffscreen){
    Invoke-Suggestion $suggestion
    return
   }
   Start-Sleep -Milliseconds 50
  } while([DateTime]::UtcNow -lt $deadline)
  throw "Missing native query suggestion: $query"
 }
 $node.SetFocus()
 [void][SliceWindow]::SendMessage($hwnd,0x100,[IntPtr]13,[IntPtr]1)
 [void][SliceWindow]::SendMessage($hwnd,0x101,[IntPtr]13,[IntPtr]::new(0xC0000001))
}
function Click-Slider([string]$name,[double]$fraction) {
 if($Frontend -eq 'gpui' -and $name -eq 'Volume'){
  if($fraction -lt 0 -or $fraction -gt 0.05){throw 'Unsafe fixture volume target'}
  Use-ShellVolume $p $hwnd {
   param($slider)
   Click-SliderNode $slider $fraction
   Assert-SafeVolume $slider
  }
  return
 }
 $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)
 $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
 if($null -eq $node){throw "Missing slider $name"}
 Click-SliderNode $node $fraction
 if($name -eq 'Volume'){Assert-SafeVolume}
}
function Click-SliderNode($node,[double]$fraction) {
 $r=$node.Current.BoundingRectangle
 $rect=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$rect)
 # GPUI client area includes the custom titlebar; use ScreenToClient for exact coordinates.
 $pt=New-Object SliceWindow+Point;$pt.x=[int]($r.Left+$r.Width*$fraction);$pt.y=[int]($r.Top+$r.Height/2)
 [void][SliceWindow]::ScreenToClient($hwnd,[ref]$pt)
 $l=[IntPtr](($pt.y -shl 16) -bor ($pt.x -band 65535))
 [void][SliceWindow]::SendMessage($hwnd,0x201,[IntPtr]1,$l)
 [void][SliceWindow]::SendMessage($hwnd,0x202,[IntPtr]0,$l)
 Start-Sleep -Milliseconds 150
}
function Capture([string]$tag) {
 $rect=New-Object SliceWindow+Rect
 [void][SliceWindow]::GetWindowRect($hwnd,[ref]$rect)
 $bitmap=New-Object Drawing.Bitmap(($rect.right-$rect.left),($rect.bottom-$rect.top))
 $graphics=[Drawing.Graphics]::FromImage($bitmap);$dc=$graphics.GetHdc()
 try{[void][SliceWindow]::PrintWindow($hwnd,$dc,2)}finally{$graphics.ReleaseHdc($dc);$graphics.Dispose()}
 $bitmap.Save("$profile\$tag.png");$bitmap.Dispose()
 @{file="$tag.png";width=$rect.right-$rect.left;height=$rect.bottom-$rect.top;dpi=[SliceWindow]::GetDpiForWindow($hwnd)}|ConvertTo-Json -Compress|Add-Content "$profile\captures.jsonl"
}
$script:ownedDescendants=@{}
function Remember-Descendants {
 $all=@(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CreationDate)
 $ids=@($p.Id);$added=$true
 while($added){$added=$false;foreach($c in $all){if($c.ParentProcessId -in $ids -and $c.ProcessId -notin $ids -and $c.CreationDate -ge $started){
  $ids+=$c.ProcessId;$added=$true
  $script:ownedDescendants[[string]$c.ProcessId]=Get-CimInstance Win32_Process -Filter "ProcessId=$($c.ProcessId)"|Select-Object ProcessId,ParentProcessId,CreationDate,ExecutablePath
 }}}
 @($script:ownedDescendants.Values)|ConvertTo-Json|Set-Content "$profile\owned-descendants.json"
}
if($HotkeyCollision -and -not [SliceWindow]::RegisterHotKey([IntPtr]0,176,0x4007,0x87)){throw 'Cannot establish own collision registration'}
if($Cancellation){if(-not $Fixture){throw 'Cancellation requires fixture'};$env:YTM_FIXTURE_CANCEL='1'}
if($NowLike){if(-not $Fixture){throw 'NowLike requires fixture'};$env:YTM_FIXTURE_NOW_LIKE='1'}
if($QueueScenario){
 if(-not $Fixture){throw 'Queue scenario requires offline fixture'}
 & python "$PSScriptRoot/queue-profile.py" seed $profile
 if($LASTEXITCODE -ne 0){throw 'Synthetic queue seed failed'}
}
if($OrganisationScenario){
 if(-not $Fixture){throw 'Organisation requires offline fixture'}
 $env:YTM_FIXTURE_HISTORY='1'
 & "$env:CARGO_TARGET_DIR\release\examples\organisation_seed.exe" $profile
 if($LASTEXITCODE -ne 0){throw 'Organisation seed failed'}
}
$mock=$null;$mockUrl=$null;$p=$null
function Stop-OwnedMock {
 # The held handle names this exact process, so Kill cannot reach a reused PID.
 if(-not $mock -or $mock.HasExited){return}
 $problem=$null
 if($mockUrl){try{Invoke-WebRequest "$mockUrl/shutdown" -UseBasicParsing -TimeoutSec 5|Out-Null;if(-not $mock.WaitForExit(10000)){$problem='Owned mock failed to exit'}}catch{$problem=$_}}
 if(-not $mock.HasExited){$mock.Kill();if(-not $mock.WaitForExit(10000)){throw "Owned mock $($mock.Id) survived Kill"}}
 if($problem){throw $problem}
}
# Until the run's own try/finally below owns cleanup, this one does; the original error propagates.
$startupDone=$false
try {
if($SmartDjScenario){
 if(-not $Fixture){throw 'Smart/DJ requires offline fixture'}
 $env:YTM_FIXTURE_HISTORY='1'
 $seed=if($SmartPlaylistAiScenario){Join-Path $Package 'smart_dj_seed.exe'}else{"$env:CARGO_TARGET_DIR\release\examples\smart_dj_seed.exe"}
 & $seed $profile
 if($LASTEXITCODE -ne 0){throw 'Smart/DJ seed failed'}
 if(-not $SmartPlaylistAiScenario){
  & python "$PSScriptRoot/queue-profile.py" seed $profile
  if($LASTEXITCODE -ne 0){throw 'Smart/DJ manual queue seed failed'}
 }
 $mock=Start-Process (Join-Path $Package 'node.exe') -ArgumentList @($MockScript,$profile) -WindowStyle Hidden -PassThru -RedirectStandardOutput "$profile/mock-stdout.log" -RedirectStandardError "$profile/mock-stderr.log"
 $null=$mock.Handle
 [pscustomobject]@{pid=$mock.Id;startedUtc=$mock.StartTime.ToUniversalTime().ToString("o")}|ConvertTo-Json|Set-Content "$profile\owned-mock.json"
 for($i=0;$i -lt 100 -and -not (Test-Path "$profile/mock-ready.json");$i++){Start-Sleep -Milliseconds 50}
 if(-not (Test-Path "$profile/mock-ready.json")){throw 'Loopback mock startup failed'}
 $mockUrl=(Get-Content "$profile/mock-ready.json" -Raw|ConvertFrom-Json).url
 "`n[dj_prompts]`nenabled = false`nbase_url = '$mockUrl/v1'`nmodel = 'synthetic-only'`napi_key = 'synthetic-p115c-only'" | Add-Content "$profile/config/config.toml"
}
if($P115eScenario){
 if(-not $Fixture){throw 'P11.5e requires offline fixture'}
 $env:YTM_FIXTURE_HISTORY='1'
 & "$env:CARGO_TARGET_DIR\release\examples\p115e_seed.exe" $profile
 if($LASTEXITCODE -ne 0){throw 'P11.5e seed failed'}
}
$launchArgs=@('--profile',$profile)
if($HistoryScenario){
 if(-not $Fixture){throw 'History scenario requires offline fixture'}
 $env:YTM_FIXTURE_HISTORY='1'
 $seedTime="$env:SILLON_NATIVE_ROOT\p11.5e\history-seed-time.txt"
 if(-not (Test-Path $seedTime)){[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()|Set-Content $seedTime}
 & "$env:CARGO_TARGET_DIR\release\examples\history_seed.exe" $profile (Get-Content $seedTime -Raw).Trim()
 if($LASTEXITCODE -ne 0){throw 'History seed failed'}
 New-Item -ItemType Directory -Force "$profile/data/exports" | Out-Null
 if($Frontend -eq 'gpui'){$launchArgs+=@('--export-dir',"$profile/data/exports")}
}
$env:YTM_LOG='info,ytm_revamped_gpui=debug'
if($SmartPlaylistAiScenario){$env:YTM_LOG+=',smart_playlist_ui=debug'}
$p=Start-Process (Join-Path $Package $(if($Frontend -eq 'gpui'){'ytm-revamped-gpui.exe'}else{'ytm-revamped.exe'})) -ArgumentList $launchArgs -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\stdout.log" -RedirectStandardError "$profile\stderr.log"
$null=$p.Handle
# Windows can reuse a dead parent PID while its older children still run.
$started=$p.StartTime
[pscustomobject]@{pid=$p.Id;path=$p.Path;startedUtc=$started.ToUniversalTime().ToString("o")}|ConvertTo-Json|Set-Content "$profile\owned-app.json"
$startupDone=$true
} finally {
 if(-not $startupDone){
  # A cleanup failure is recorded, never thrown over the startup error.
  try{Stop-OwnedMock}catch{$_|Out-String|Set-Content "$profile\mock-cleanup-error.txt"}
  # shortcut: kills only the app process when startup fails after launch, before any child inventory; add Remember-Descendants if that window matters.
  if($p -and -not $p.HasExited){$p.Kill();[void]$p.WaitForExit(10000)}
 }
}
try {
 for($i=0;$i -lt 200;$i++){if($p.HasExited){throw 'App exited before window'};$hwnd=if($Frontend -eq 'gpui'){[SliceWindow]::Find($p.Id)}else{[SliceWindow]::Titled($p.Id,'YouTube Music')};if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50}
 if($hwnd -eq [IntPtr]::Zero){throw 'No visible owned Zed::Window'}
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 if($FirstFrame){ Capture 'earliest-uia' }
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 $windowScale=[SliceWindow]::GetDpiForWindow($hwnd)/96
 Start-Sleep -Seconds 4
 if($Fixture -and (Test-Path "$profile\data\cache\img\stale.tmp")){throw 'Startup image maintenance did not clean stale partial'}
 $children=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)"|Where-Object {$_.CreationDate -ge $started}|Select-Object ProcessId,ParentProcessId,CreationDate,Name,ExecutablePath)
 ConvertTo-Json -InputObject $children|Set-Content "$profile\children-before.json"
 if($SmartDjScenario) { . "$PSScriptRoot/smart-dj-steps.ps1"; return }
 if($OrganisationScenario) { . "$PSScriptRoot/organisation-steps.ps1"; return }
 if($HistoryScenario) { . "$PSScriptRoot/history-steps.ps1"; return }
 if($ExtensionScenario) { . "$PSScriptRoot/extension-steps.ps1"; return }
 if($P115dScenario) { . "$PSScriptRoot/p115d-steps.ps1"; return }
 if($P115eScenario) { . "$PSScriptRoot/p115e-steps.ps1"; return }
 if($SettingsScenario -or $FirstFrame -or $SettingsGallery) { . "$PSScriptRoot/settings-steps.ps1"; return }
 if($Oversize) {
  if(-not $Fixture){throw "Oversize check requires synthetic fixture"}
  . "$PSScriptRoot/oversize-steps.ps1"; return
 }
 if($Cancellation) { . "$PSScriptRoot/cancellation-steps.ps1"; return }
 if($Navigation) { . "$PSScriptRoot/navigation-steps.ps1"; return }
 if($QueueScenario) { . "$PSScriptRoot/queue-steps.ps1"; return }
 if($NowLike) { . "$PSScriptRoot/now-like-steps.ps1"; return }
 if($SearchScenario) {
  . "$PSScriptRoot/input-trace.ps1"
  # The first UIA operation can advance Windows' input tick while acquiring foreground.
  # Finish and record safe-volume setup before guarding any search/query operation.
  $setupTick=[SearchInputTrace]::LastInputTick()
  if($Frontend -eq 'gpui'){Click-Slider 'Volume' 0.01;Assert-SafeVolume}
  @{before=$setupTick;after=[SearchInputTrace]::LastInputTick();utc=[DateTime]::UtcNow.ToString('o')}|ConvertTo-Json|Set-Content "$profile/search-setup-input.json"
  $trace=[SearchInputTrace]::new($hwnd,$p.Id,"$profile/search-input.tsv")
  $searchError=$null
  try { . "$PSScriptRoot/search-steps.ps1" } catch { $searchError=$_ }
  finally { $trace.Stop() }
  @{external_samples=$trace.ExternalSamples;scenario_error=[string]$searchError}|ConvertTo-Json|Set-Content "$profile/search-input-result.json"
  # The input-tick trace is diagnostic, not a gate: UIA foreground acquisition by this harness
  # advances GetLastInputInfo while the machine is idle (fix round 3 trace probe), so a tick
  # alone cannot prove foreign input. The scenario's own value assertions remain the gate.
  if($searchError){
   if($trace.ExternalSamples -gt 0){throw "Search scenario failed with $($trace.ExternalSamples) input-tick sample(s) while foreground; external input is possible, see search-input.tsv. Error: $searchError"}
   throw $searchError
  }
  if($trace.ExternalSamples -gt 0){Write-Warning "Search scenario passed; $($trace.ExternalSamples) input-tick sample(s) recorded while foreground (diagnostic only, see search-input.tsv)."}
  return
 }
 if($A11y) { . "$PSScriptRoot/a11y-steps.ps1"; return }
 if($TeardownOrder) {
  . "$PSScriptRoot/teardown-steps.ps1"
  return
 }
 if($Platform) {
  . "$PSScriptRoot/platform-steps.ps1"
  return
 }
 if($AccountRegression) {
  Assert-AccountAction $true
  if(-not $Fixture){throw 'Account regression requires synthetic fixture companion'}
  Click-Slider 'Volume' 0.01;Click-Slider 'Volume' 0.04
  Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album';Start-Sleep -Milliseconds 600
  Invoke-SignOut;Start-Sleep -Milliseconds 800;Assert-AccountAction $false
  Capture 'account-cleared'
  Invoke-PlayNext;Invoke-PlayNext;Invoke-ShellQueue $hwnd;Start-Sleep -Milliseconds 300
  Click-Slider 'Volume' 0.01
  Invoke-Name 'Play';Start-Sleep -Milliseconds 700
  $all=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  $names=@($all|ForEach-Object{$_.Current.Name})
  $queueGroup=Wait-ShellUiaNode $hwnd 'Up next' ([System.Windows.Automation.ControlType]::Group)
  $queueNames=@($queueGroup.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{$_.Current.Name}|Where-Object{$_ -match '^Fixture track [0-9]+  '}|ForEach-Object{($_ -split '  ')[0]})
  $volume=Read-ShellVolume $p $hwnd
  Capture 'post-signout-controls'
  @{queue=$queueNames;pause_visible=($names -contains 'Pause');volume=$volume;stale_partial_cleaned=$true}|ConvertTo-Json -Depth 4|Set-Content "$profile\account-result.json"
  if($queueNames.Count -ne 4 -or @($queueNames|Where-Object{$_ -eq 'Fixture track 0'}).Count -ne 2){throw 'Post-signout queue/duplicates mismatch'}
  if($names -notcontains 'Pause' -or $names -contains 'Play' -or $volume -ne 1){throw 'Post-signout transport mismatch'}
  Invoke-Name 'Pause';Start-Sleep -Milliseconds 300
  $play=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Play')))
  if($null -eq $play){throw 'TogglePause did not update UIA'}
  Invoke-Name 'Play';Search 'slow'
  return
 }
 Search $(if($Fixture){'fixture'}else{'Daft Punk Get Lucky'})
 Start-Sleep -Seconds 10
 Capture 'search'
 $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 $records=@();foreach($node in $nodes){$records+=[pscustomobject]@{name=$node.Current.Name;type=$node.Current.ControlType.ProgrammaticName;patterns=@($node.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}}
 $records|ConvertTo-Json -Depth 4|Set-Content "$profile\uia.json"
 if($Fixture) {
  $rect=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$rect)
  # Redesign r2: the Now Playing column is on the left; wheel over the results list (right of it).
  $wheelPoint=[IntPtr]((($rect.top+300) -shl 16) -bor (([int]($rect.left+($rect.right-$rect.left)*0.65)) -band 65535))
  $scrollStart=[DateTime]::UtcNow.ToString("o")
  for($i=0;$i -lt 180;$i++){[void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr](-1200 -shl 16),$wheelPoint);Start-Sleep -Milliseconds 16}
  @{start=$scrollStart;end=[DateTime]::UtcNow.ToString("o");messages=180}|ConvertTo-Json|Set-Content "$profile\scroll.json"
  Capture 'scrolled'
  Search 'slow';Start-Sleep -Milliseconds 100;Search 'newer';Start-Sleep -Seconds 5;Capture 'stale-complete'
  Search 'fail';Start-Sleep -Seconds 1;Capture 'failed'
  Search 'slow';Start-Sleep -Milliseconds 100;Invoke-Name 'Home';Start-Sleep -Seconds 1;Capture 'cancelled'
  Assert-AccountAction $true;Invoke-SignOut;Start-Sleep -Seconds 1;Assert-AccountAction $false;Capture 'account-cleared'
  Click-Slider 'Volume' 0.01
  Click-Slider 'Volume' 0.04
  Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album'
  Start-Sleep -Seconds 1
  Invoke-PlayNext;Invoke-PlayNext
  if($Frontend -eq 'gpui'){Invoke-ShellQueue $hwnd}else{Invoke-Name 'Queue'}
  Invoke-Name 'Pause';Start-Sleep -Milliseconds 200;Invoke-Name 'Play'
  Invoke-Name 'Next';Start-Sleep -Milliseconds 400;Invoke-Name 'Previous'
  Click-Slider 'Seek position' 0.20
  # Redesign r2: shuffle and repeat sit in the transport row again (the "…" popup is gone).
  Invoke-Name 'Shuffle off';Invoke-Name 'Repeat off'
  Start-Sleep -Seconds 1;Capture 'playing'
  Search 'slow'
 }
} catch {
 $_ | Out-String | Set-Content "$profile\run-error.txt"
 throw
} finally {
 $mockError=$null
 try{Stop-OwnedMock}catch{$mockError=$_}
 if(-not $p.HasExited){try{Remember-Descendants}catch{$_ | Out-String | Set-Content "$profile\descendant-capture-error.txt"}}
 if($HotkeyCollision){[void][SliceWindow]::UnregisterHotKey([IntPtr]0,176)}
 if(-not $p.HasExited){$hwnd=if($Frontend -eq 'gpui'){[SliceWindow]::Find($p.Id)}else{[SliceWindow]::Titled($p.Id,'YouTube Music')};if($hwnd -ne [IntPtr]::Zero){Close-OwnedWindow $p $hwnd};if(-not $p.WaitForExit(15000)){throw "Owned app WM_CLOSE timeout: $($p.Id)"}}
 $after=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)"|Where-Object {$_.CreationDate -ge $started}|Select-Object ProcessId,ParentProcessId,CreationDate,Name,ExecutablePath)
 ConvertTo-Json -InputObject $after|Set-Content "$profile\children-after.json"
 foreach($owned in $script:ownedDescendants.Values){
  $still=Get-CimInstance Win32_Process -Filter "ProcessId=$($owned.ProcessId)"
  if($still -and $still.CreationDate -eq $owned.CreationDate){throw "Owned descendant survived: $($owned.ProcessId) $($owned.ExecutablePath)"}
 }
 if(Test-Path "$profile\descendant-capture-error.txt"){throw "Descendant inventory failed; see receipt"}
 if($after.Count -ne 0){throw 'Orphan child after exit'}
 "Exit $($p.ExitCode)"|Set-Content "$profile\exit.txt"
 if($p.ExitCode -ne 0){throw "Native app exit $($p.ExitCode)"}
 if($mockError){throw $mockError}
 if($Fixture) {
  $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
  # @() keeps a single matching line an array; otherwise $errors[0] is its first character.
  $errors=@(Get-LifecycleErrors $logs)
  if($Oversize){
   if($errors.Count -ne 1 -or $errors[0] -notmatch 'GPUI mailbox oversized update: explicit transport failure'){throw 'Unexpected failure-path errors'}
  } elseif($errors.Count){throw 'Account lifecycle error logged'}
  foreach($v in [regex]::Matches($logs,'GPUI volume command percent=([0-9.]+)')){if([double]$v.Groups[1].Value -gt 5){throw 'Volume exceeds native audio rule'}}
 }

}

if($Fixture) {
 $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 $seekCount=[regex]::Matches($logs,'GPUI seek command').Count
 $positionCount=[regex]::Matches($logs,'GPUI position applied; no seek').Count
 $volumes=[regex]::Matches($logs,'GPUI volume command percent=([0-9.]+)')
 if($seekCount -ne 1 -or $positionCount -lt 3){throw 'Seek/position evidence failed'}
 if($volumes.Count -eq 0){throw 'No volume command before playback'}
 foreach($volume in $volumes){if([double]$volume.Groups[1].Value -gt 5){throw 'Volume exceeds native audio rule'}}
 if($volumes[0].Index -gt $logs.IndexOf('GPUI position applied; no seek')){throw 'Volume command followed playback'}
 $ranges=[regex]::Matches($logs,'GPUI viewport start=(\d+) end=(\d+) total=(\d+)')
 # Bounds derived from the 1280x1000 window: the browse ListState has 0 px overdraw, so one frame renders the rows
 # filling the list (window height minus the 48 px title bar, in logical px) plus one partly scrolled row. Comfortable
 # rows are at least 44 px (40 compact). Home pick bands are one list entry holding up to $bandColumns tracks.
 $rowLimit=[Math]::Ceiling((1000/$windowScale-48)/$(if($FirstFrame){40}else{44}))+1
 $bandColumns=[Math]::Max(1,[Math]::Floor((1280/$windowScale+24)/(260+24)))
 $maxStart=0;$maxRows=0;$maxBandRows=0
 foreach($range in $ranges){$start=[int]$range.Groups[1].Value;$end=[int]$range.Groups[2].Value;$maxStart=[Math]::Max($maxStart,$start)
  # The fixture's 1,501-row search results are the single-column list the wheel scroll drives; 1,503 rows = Home.
  if($range.Groups[3].Value -eq '1501'){$maxRows=[Math]::Max($maxRows,$end-$start)}else{$maxBandRows=[Math]::Max($maxBandRows,$end-$start)}}
 if($maxStart -lt 1000 -or $maxRows -gt $rowLimit -or $maxBandRows -gt $rowLimit*$bandColumns){throw "Virtualized scrolling evidence failed (first row $maxStart, rows $maxRows/$rowLimit, Home rows $maxBandRows/$($rowLimit*$bandColumns))"}
 $artwork=[regex]::Matches($logs,'GPUI artwork completed loaded=true').Count
 if($artwork -eq 0){throw 'Artwork did not complete'}
 if((Get-LifecycleErrors $logs).Count){throw 'Lifecycle error logged'}
 if($logs -notmatch 'GPUI account view cleared'){throw 'Account invalidation missing'}
 $newer=$logs.IndexOf('title=Results for "newer"');$failed=$logs.IndexOf('title=Results for "fail"')
 if($newer -lt 0 -or $failed -le $newer -or $logs.Substring($newer,$failed-$newer).Contains('title=Results for "slow"')){throw 'Stale query overwrote newer results'}
 @{seek_commands=$seekCount;position_ticks=$positionCount;volume_commands=@($volumes|ForEach-Object{[double]$_.Groups[1].Value});max_first_row=$maxStart;max_rendered_rows=$maxRows;row_limit=$rowLimit;max_home_rows=$maxBandRows;home_row_limit=$rowLimit*$bandColumns;artwork_completions=$artwork;exit=$p.ExitCode;orphans=$after.Count;lifecycle_errors=0}|ConvertTo-Json|Set-Content "$profile\slice-result.json"
}
