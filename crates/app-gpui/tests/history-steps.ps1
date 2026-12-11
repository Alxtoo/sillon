# Runs only inside slice.ps1's owned-process try/finally.
if(-not $Fixture){throw 'History requires offline fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function History-Node([string]$name,[switch]$Action,[int]$TimeoutSeconds=10) {
 $until=[DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  foreach($node in $nodes){
   if($node.Current.Name -like $name -and -not $node.Current.IsOffscreen){
    if(-not $Action){return $node}
    if($node.Current.IsEnabled){foreach($pattern in $node.GetSupportedPatterns()){if($pattern.ProgrammaticName -match 'InvokePattern|TogglePattern|SelectionItemPattern'){return $node}}}
   }
  }
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $until)
 @($nodes|ForEach-Object{@{type=$_.Current.ControlType.ProgrammaticName;offscreen=$_.Current.IsOffscreen;enabled=$_.Current.IsEnabled}})|ConvertTo-Json|Set-Content "$profile/history-missing.json"
 Capture 'history-missing';throw "Missing history node $name"
}
function History-Invoke([string]$name){
 $node=History-Node $name -Action;$pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select()}
 else{throw "No action $name"}
 Start-Sleep -Milliseconds 400
}
function History-Counts {
 $result=& python "$PSScriptRoot/history-counts.py" $profile
 if($LASTEXITCODE -ne 0){throw 'History verification failed'}
 return ($result|ConvertFrom-Json)
}
function History-Capture([string]$surface){
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 350;$dpi=[SliceWindow]::GetDpiForWindow($hwnd)
  if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   $height=if($dpi -eq 168){1600}else{1000}
   for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$height,0x14);Start-Sleep -Milliseconds 300}
   $tag="$Frontend-$surface-$dpi-$width";Capture $tag
   @{file="$profile/$tag.png";surface=$surface;frontend=$Frontend;width=$width;dpi=$dpi}|ConvertTo-Json -Compress|Add-Content "$profile/history-captures.jsonl"
  }
 }
 for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 300}
}
$initial=History-Counts
if($initial.plays -ne 40 -or $initial.snapshots -ne 2){throw 'Wrong initial seed counts'}
History-Invoke 'Stats';$null=History-Node 'Time listened*'
if($Frontend -eq 'gpui'){
 $chart=History-Node 'Time listened chart.*'
 $buckets=$chart.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition)
 if($buckets.Count -ne 30 -or @($buckets|Where-Object{[string]::IsNullOrWhiteSpace($_.Current.Name)}).Count){throw 'Chart is missing accessible bucket text'}
 @{accessible_buckets=$buckets.Count}|ConvertTo-Json|Set-Content "$profile/history-a11y.json"
}
History-Capture 'stats'
if($Frontend -eq 'gpui'){
 foreach($period in @('Last 7 days','Last 12 months','All time','Last 30 days')){History-Invoke 'Stats period:*';History-Invoke $period;$null=History-Node "Stats period: $period"}
 History-Invoke 'Export CSV'
}
History-Invoke 'Listening history settings';$null=History-Node 'Keep a listening history on this device';History-Capture 'history-settings'
if($Frontend -eq 'gpui'){
 History-Invoke 'Export history';History-Invoke 'Delete history*';History-Invoke 'Cancel'
 if((History-Counts).plays -ne 40){throw 'Cancel deleted listening history'}
}
History-Invoke 'Library';History-Invoke 'Fixture playlist*';History-Invoke 'History';History-Capture 'playlist-history'
# Snapshot cards carry the runtime date title; select the latest synthetic version.
$cardName=if($Frontend -eq 'slint'){
 ([DateTimeOffset]::FromUnixTimeSeconds([long](Get-Content "$env:SILLON_NATIVE_ROOT\p11.5e\history-seed-time.txt" -Raw).Trim()-86400)).ToLocalTime().ToString('yyyy-MM-dd HH:mm:ss')
}else{'*Manual*'}
$card=History-Node $cardName -Action
$pattern=$null
if($card.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}else{$card.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()}
Start-Sleep -Milliseconds 600
$null=History-Node 'Compare with*';History-Capture 'snapshot-compare'
if($Frontend -eq 'slint'){@{gallery=$true;exports_invoked=$false}|ConvertTo-Json|Set-Content "$profile/history-result.json";return}
History-Invoke 'Compare with:*';History-Invoke 'Current playlist';$null=History-Node 'Compared with the current playlist.' -TimeoutSeconds 45
History-Invoke 'Export JSON'
$until=[DateTime]::UtcNow.AddSeconds(8)
do {$files=@(Get-ChildItem "$profile/data/exports" -File);if($files.Count -eq 3){break};Start-Sleep -Milliseconds 100}while([DateTime]::UtcNow -lt $until)
if($files.Count -ne 3 -or @($files|Where-Object Extension -eq '.csv').Count -ne 1){throw 'Expected JSON history, CSV plays and JSON snapshot exports in isolated directory'}
History-Invoke 'Delete snapshot';History-Invoke 'Cancel'
if((History-Counts).snapshots -ne 2){throw 'Cancel deleted a snapshot'}
History-Invoke 'Delete snapshot';History-Invoke 'Confirm delete';Start-Sleep -Milliseconds 700
if((History-Counts).snapshots -ne 1){throw 'Confirmed snapshot delete did not remove exactly one'}
History-Invoke 'Stats';History-Invoke 'Listening history settings';History-Invoke 'Keep a listening history on this device'
Start-Sleep -Milliseconds 900
if(-not (Get-Content "$profile/config/config.toml" -Raw).Contains('listening_history = true')){throw 'Collection opt-in did not persist'}
Remember-Descendants;Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'First history run did not exit cleanly'}
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList $launchArgs -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch.stdout" -RedirectStandardError "$profile/relaunch.stderr";$null=$p.Handle;$started=$p.StartTime
$hwnd=[IntPtr]::Zero
for($i=0;$i -lt 200;$i++){$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};if($p.HasExited){throw 'Relaunch exited'};Start-Sleep -Milliseconds 30}
if($hwnd -eq [IntPtr]::Zero){throw 'Relaunch window missing'}
History-Invoke 'Stats';History-Invoke 'Listening history settings'
$toggle=History-Node 'Keep a listening history on this device' -Action
if($toggle.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On){throw 'Relaunch lost collection opt-in'}
if((History-Counts).seeded_snapshots -ne 1){throw 'Relaunch lost confirmed snapshot deletion'}
@{periods=4;exports=3;history_cancel=$true;snapshot_cancel=$true;snapshot_delete=$true;persistence=$true;no_playback=$true}|ConvertTo-Json|Set-Content "$profile/history-result.json"
