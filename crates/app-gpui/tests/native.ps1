param([Parameter(Mandatory)][string]$Package,[Parameter(Mandatory)][string]$Evidence,[switch]$Before,[string]$FixtureCache='',[string]$SyntheticRoot="$env:SILLON_NATIVE_ROOT\p11.5e\profiles\",[string]$ArchivedSlintPackage='')
$ErrorActionPreference='Stop'
$allowed=[IO.Path]::GetFullPath($SyntheticRoot).TrimEnd('\')+'\'
$env:TEMP=Join-Path $allowed 'unit-temp'
$env:TMP=$env:TEMP
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
if(-not $FixtureCache){$FixtureCache=Join-Path $allowed 'slice-1\data\cache\img'}
$FixtureCache=[IO.Path]::GetFullPath($FixtureCache)
if(-not $FixtureCache.StartsWith($allowed,[StringComparison]::OrdinalIgnoreCase)){throw 'Fixture cache must stay under the synthetic root'}
$Evidence=[IO.Path]::GetFullPath($Evidence)
if (-not $Evidence.StartsWith($allowed,[StringComparison]::OrdinalIgnoreCase)) { throw 'Profiles must be under the authorized evidence root' }
if($ArchivedSlintPackage -and -not (Test-Path -LiteralPath (Join-Path $ArchivedSlintPackage 'ytm-revamped.exe'))){throw 'ArchivedSlintPackage must contain the historical ytm-revamped.exe'}
if (Test-Path $Evidence) { throw 'Use a fresh evidence directory' }
New-Item -ItemType Directory $Evidence -Force | Out-Null
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class NativeGate {
 public delegate bool EnumProc(IntPtr hwnd, IntPtr data);
 [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc proc, IntPtr data);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr hwnd,System.Text.StringBuilder text,int size);
 [DllImport("user32.dll")] public static extern int GetClassName(IntPtr hwnd,System.Text.StringBuilder text,int size);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd,int mode);
 public static IntPtr Find(int pid, bool gpui) {
  IntPtr result=IntPtr.Zero;
  EnumWindows((h,d)=>{uint owner; GetWindowThreadProcessId(h,out owner); var text=new System.Text.StringBuilder(256); GetWindowText(h,text,256); var cls=new System.Text.StringBuilder(256); GetClassName(h,cls,256); if(owner==pid && (!gpui || cls.ToString()=="Zed::Window") && (text.ToString().Contains("YouTube Music") || text.ToString()=="Sillon")) { result=h;return false; } return true;},IntPtr.Zero);
  return result;
 }
}
'@
function Start-Owned([string]$Exe,[string]$Profile,[bool]$Hidden=$false) {
 New-Item -ItemType Directory "$Profile\config","$Profile\data\cache\img" -Force | Out-Null
 # Lifecycle checks do not require artwork; reuse synthetic images when available.
 Get-ChildItem -LiteralPath $FixtureCache -Filter '*.img' -ErrorAction SilentlyContinue | Copy-Item -Destination "$Profile\data\cache\img\"
 if(-not (Test-Path "$Profile\config\config.toml")) { "volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false" | Set-Content "$Profile\config\config.toml" }
 $arguments=@('--profile',('"'+$Profile+'"')); if ($Before) {$arguments+='--bare'}
 $style='Normal'; if($Hidden){$style='Hidden'}
 $tag=[Guid]::NewGuid().ToString('N')
 $p=Start-Process $Exe -ArgumentList $arguments -WorkingDirectory (Split-Path $Exe) -WindowStyle $style -PassThru -RedirectStandardOutput "$Profile.$tag.stdout" -RedirectStandardError "$Profile.$tag.stderr"
 $null=$p.Handle
 return $p
}
function Wait-Owned($p) {
 $until=[DateTime]::UtcNow.AddSeconds(20)
 while([DateTime]::UtcNow -lt $until) {
  if($p.HasExited){throw "Exited before window: $($p.ExitCode)"}
  $h=[NativeGate]::Find($p.Id,$p.ProcessName -like '*gpui*'); if($h -ne [IntPtr]::Zero){return $h}; Start-Sleep -Milliseconds 25
 }
 throw 'Window timeout'
}
function Close-Owned($p) {
 if(-not $p.HasExited) {
  $h=[NativeGate]::Find($p.Id,$p.ProcessName -like '*gpui*'); if($h -ne [IntPtr]::Zero){
   Close-OwnedWindow $p $h
  }
  if(-not $p.WaitForExit(15000)){throw 'Owned app WM_CLOSE timeout'}
 }
 if($p.ExitCode -ne 0){throw "Exit code $($p.ExitCode)"}
}
function Logs([string]$profile) {
 $text=''
 Get-ChildItem "$profile.*.stderr" -ErrorAction SilentlyContinue | ForEach-Object {$text += Get-Content $_.FullName -Raw}
 Get-ChildItem "$profile\data\logs\*.log" -ErrorAction SilentlyContinue | ForEach-Object {$text += Get-Content $_.FullName -Raw}
 return [string]$text
}
$env:YTM_LOG='info,ytm_revamped_gpui=debug'
$exe=Join-Path $Package 'ytm-revamped-gpui.exe';if($Before){$exe=Join-Path $Package 'ytm-gpui-probe.exe'}
. "$PSScriptRoot/windows.ps1"
$records=@()
for($i=0;$i -lt 10;$i++) {
 $profile=Join-Path $Evidence "close-$i"; $p=Start-Owned $exe $profile
 try {
  $h=Wait-Owned $p
  if($i -gt 0 -or $Before){Start-Sleep -Seconds 3}
 } finally {Close-Owned $p}
 $logs=Logs $profile
 $errors=@($logs -split "`n" | Where-Object {$_ -match '(ERROR|Error)' }).Count
 $records += [pscustomobject]@{run=$i;exit=$p.ExitCode;lifecycle_errors=$errors;presented=($logs -match 'outcome=Presented');cleared=($logs -match 'marker cleared after Presented')}
 $records | ConvertTo-Json | Set-Content "$Evidence\results.json"
 if(-not $Before -and $errors -ne 0){throw "Lifecycle errors in run $i"}
 if(-not $Before -and $i -gt 0 -and -not $records[-1].cleared){throw 'Visible window did not clear marker on Presented'}
}
if($Before){return}
$profile=Join-Path $Evidence 'hidden';$p=Start-Owned $exe $profile $true
try {
 $h=Wait-Owned $p; Start-Sleep -Seconds 3
 if(-not (Test-Path "$profile\data\gpu_starting")){throw 'Hidden startup cleared marker'}
 if((Logs $profile) -match 'outcome=Presented'){throw 'Hidden startup emitted Presented'}
} finally {Close-Owned $p}
if((Logs $profile) -match '(ERROR|Error)'){throw 'Error during hidden close'}
'Hidden startup: marker retained; no Presented' | Set-Content "$Evidence\hidden-result.txt"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$profile=Join-Path $Evidence 'gpui-owner';$p=Start-Owned $exe $profile
try {
 $h=Wait-Owned $p; Start-Sleep -Seconds 3
 $otherProfile=Join-Path $Evidence 'distinct-owner'; $other=Start-Owned $exe $otherProfile
 try {
  $otherHwnd=Wait-Owned $other; Start-Sleep -Seconds 3
  if($p.HasExited -or $other.HasExited -or $h -eq $otherHwnd){throw 'Distinct profiles did not retain separate owners'}
  if(Test-Path "$otherProfile\data\gpu_starting"){throw 'Distinct profile did not present'}
 } finally {Close-Owned $other}
 if((Logs $otherProfile) -match '(ERROR|Error)'){throw 'Error during distinct profile close'}
 'Two simultaneous GPUI profiles retained separate owners' | Set-Content "$Evidence\distinct-profiles-result.txt"
 $root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 foreach($name in @('Library','Home')) {
  $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)
  $button=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
  for($attempt=0;$attempt -lt 20 -and $null -eq $button;$attempt++) {
   Start-Sleep -Milliseconds 100
   $root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
   $button=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
  }
  if($null -eq $button){throw "Missing UIA button after provider readiness wait: $name"}
  $invoke=$button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern);$invoke.Invoke();Start-Sleep -Milliseconds 600
 }
 $second=Start-Owned $exe $profile
 try {if(-not $second.WaitForExit(5000)){throw 'Second GPUI launch did not exit'};if($second.ExitCode -ne 0){throw 'Second GPUI launch failed'}} finally {if(-not $second.HasExited){Close-Owned $second}}
} finally {Close-Owned $p}
$logs=Logs $profile
if($logs -match '(ERROR|Error)'){throw 'Error during activation/UIA close'}
if($logs -notmatch 'title=Playlists' -or $logs -notmatch 'same_visit=true'){throw 'Real model navigation/visit logs missing'}
'UIA Library/Home and second GPUI activation passed' | Set-Content "$Evidence\navigation-result.txt"
if(-not $ArchivedSlintPackage){
 'Not run: cross-frontend ownership requires -ArchivedSlintPackage <archived Slint payload>' | Set-Content "$Evidence\cross-frontend-result.txt"
 'Native GPUI gates passed; archived Slint ownership gate not requested.'
 return
}
$profile=Join-Path $Evidence 'slint-owner';$p=Start-Owned (Join-Path $ArchivedSlintPackage 'ytm-revamped.exe') $profile
try {
 $h=Wait-Owned $p;Start-Sleep -Seconds 3
 $second=Start-Owned $exe $profile
 try {if(-not $second.WaitForExit(5000)){throw 'GPUI did not respect Slint owner'};if($second.ExitCode -ne 0){throw 'GPUI second launch failed'}} finally {if(-not $second.HasExited){Close-Owned $second}}
 if(Test-Path "$profile\data\gpu_starting"){throw 'Second frontend initialized GPUI despite owner'}
} finally {Close-Owned $p}
'Slint ownership respected; GPUI exited before startup marker' | Set-Content "$Evidence\cross-frontend-result.txt"
'Native lifecycle, presentation, navigation and ownership gates passed.'
