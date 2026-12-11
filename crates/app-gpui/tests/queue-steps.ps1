# Dot-sourced inside slice.ps1's exact owned-process lifetime. No desktop input.
if(-not $Fixture){throw 'Queue scenario requires the silent fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function Queue-Node([string]$name,$Within) {
 $until=[DateTime]::UtcNow.AddSeconds(10)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $root=if($Within){$Within}else{$ui}
  $node=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
  if($node -and -not $node.Current.IsOffscreen){return $node}
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $until)
 @($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;id=$_.Current.AutomationId;offscreen=$_.Current.IsOffscreen}})|ConvertTo-Json|Set-Content "$profile\queue-missing-uia.json"
 Capture 'queue-missing'
 throw "Missing queue UIA node: $name"
}
function Queue-Invoke([string]$name) {
 $node=Queue-Node $name
 $pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 else{throw "No Invoke/Toggle for $name"}
 Start-Sleep -Milliseconds 350
}
function Assert-QueueToggle($node,[string]$name,[bool]$expected) {
 $toggle=$node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
 if(($toggle.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::On) -ne $expected){throw "Wrong UIA toggle: $name"}
}
# Redesign r2: the column's transport toggles keep the old menu names and actions
# ("Shuffle off" toggles shuffle, "Repeat off" cycles repeat); the Playback options panel is captured.
function Queue-Transport([string]$name) {
 $node=Find-ShellUiaNode ([System.Windows.Automation.AutomationElement]::FromHandle($hwnd)) $name -Action
 if(-not $node){throw "Missing transport toggle: $name"}
 $node
}
function Queue-ToggleState([string]$name,[bool]$expected) {
 Assert-QueueToggle (Queue-Transport $name) $name $expected
}
function Queue-PlaybackOption([string]$name) {
 if($Frontend -eq 'gpui'){
  Invoke-ShellUiaNode (Queue-Transport $name)
  Start-Sleep -Milliseconds 350
 }else{
  Queue-Invoke $name
 }
}
function Queue-Group {
 Wait-ShellUiaNode $hwnd 'Up next' ([System.Windows.Automation.ControlType]::Group)
}
function Queue-Rows {
 $group=Queue-Group
 @($group.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object{$_.Current.Name -like 'Fixture track *  *' -and -not $_.Current.IsOffscreen}|Sort-Object{$_.Current.BoundingRectangle.Top})
}
function Queue-Menu([int]$index,[string]$action) {
 $group=Queue-Group
 $menus=@($group.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object{$_.Current.Name -eq 'Queue actions' -and -not $_.Current.IsOffscreen}|Sort-Object{$_.Current.BoundingRectangle.Top})
 if($index -ge $menus.Count){throw 'Missing queue menu target'}
 $origin=$menus[$index].Current.BoundingRectangle
 $menus[$index].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
 Start-Sleep -Milliseconds 150
 $items=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::MenuItem)))|Where-Object{-not $_.Current.IsOffscreen}|Sort-Object{$_.Current.BoundingRectangle.Top})
 if(-not $items.Count){throw 'Queue menu has no accessible items'}
 $item=$items[0].Current.BoundingRectangle
 $scale=[SliceWindow]::GetDpiForWindow($hwnd)/96.0
 @{button=@($origin.X,$origin.Y,$origin.Width,$origin.Height);item=@($item.X,$item.Y,$item.Width,$item.Height);action=$action}|ConvertTo-Json -Compress|Add-Content "$profile\queue-menu-bounds.jsonl"
 if($item.Top -lt $origin.Bottom -or $item.Top -gt $origin.Bottom+120*$scale){throw 'Queue menu lost its invoking row anchor'}
 Queue-Invoke $action
}
function Queue-Capture([string]$stage,[switch]$PlaybackOptions) {
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 350
  $dpi=[SliceWindow]::GetDpiForWindow($hwnd)
  if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$(if($dpi -eq 168){1600}else{1000}),0x14)
   Start-Sleep -Milliseconds 350
   $tag="$Frontend-$stage-$dpi-$width"
   if($PlaybackOptions -and $Frontend -eq 'gpui'){
    $main=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if(96*$width/$dpi -lt 800 -and -not (Find-ShellUiaNode $main 'Playback options' ([System.Windows.Automation.ControlType]::Button))){
     Queue-Invoke 'Open Now Playing'
     try { Capture $tag } finally { Queue-Invoke 'Close Now Playing' }
    }else{
     Use-ShellPlaybackOptions $p $hwnd { Capture $tag }
    }
   }else{
    Capture $tag
   }
  }
 }
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 350
 # WM_DPICHANGED can adjust the first cross-monitor sizing request.
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 350
}
function Assert-Restored([string]$repeat) {
 $volume=if($Frontend -eq 'gpui'){Read-ShellVolume $p $hwnd}else{(Queue-Node 'Volume').GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value}
 if($volume -ne 3){throw "Restored volume $volume"}
 Queue-Node 'Play' | Out-Null
 if($Frontend -eq 'gpui') {
  Queue-ToggleState "Repeat $repeat" ($repeat -ne 'off')
  $position=(Queue-Node 'Seek position').GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
  if($position -lt 18 -or $position -gt 22){throw "Wrong restored position percent: $position"}
  $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
  $frames=[regex]::Matches($logs,'GPUI frame state.*volume=([0-9.]+)')
  if($frames.Count -eq 0){throw 'No first-frame volume telemetry'}
  foreach($frame in $frames){if([double]$frame.Groups[1].Value -ne 3){throw 'Wrong first/restored-frame volume'}}
  if($logs -match 'GPUI seek command'){throw 'Restoration emitted a feedback seek'}
 }else{
  Queue-Node "Repeat $repeat" | Out-Null
 }
}
function Open-Queue {
 if($Frontend -eq 'gpui'){Invoke-ShellQueue $hwnd;Start-Sleep -Milliseconds 350}else{Queue-Invoke 'Show queue'}
}
Assert-Restored 'off'
Open-Queue
Queue-Capture 'queue-duplicate'
if($Frontend -eq 'gpui') {
 $rows=Queue-Rows
 if($rows.Count -ne 4 -or $rows[0].Current.Name -ne $rows[1].Current.Name){throw 'Restored duplicate queue missing'}
 Queue-ToggleState 'Shuffle off' $false
 Queue-ToggleState 'Repeat off' $false
 Queue-Menu 0 'Move down'
 Queue-Menu 2 'Remove from queue'
 if(@(Queue-Rows).Count -ne 3){throw 'Queue removal failed'}
}
Queue-PlaybackOption 'Shuffle off'
if($Frontend -eq 'gpui'){Queue-ToggleState 'Shuffle on' $true}
Queue-PlaybackOption 'Repeat off'
if($Frontend -eq 'gpui'){Queue-ToggleState 'Repeat all' $true}
Queue-Capture 'shuffle-repeat-all' -PlaybackOptions
Queue-PlaybackOption 'Shuffle on'
Queue-PlaybackOption 'Repeat all'
Queue-Capture 'repeat-one' -PlaybackOptions
# Save and close through the same owned-window helper used by every native gate.
Remember-Descendants
$firstPid=$p.Id
Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'First queue launch did not exit cleanly'}
foreach($owned in $script:ownedDescendants.Values){
 $still=Get-CimInstance Win32_Process -Filter "ProcessId=$($owned.ProcessId)"
 if($still -and $still.CreationDate -eq $owned.CreationDate){throw 'First launch left helper alive'}
}
if($Frontend -eq 'gpui') {
 & python "$PSScriptRoot/queue-profile.py" verify $profile
 if($LASTEXITCODE -ne 0){throw 'Queue persistence mismatch'}
}
$p=Start-Process (Join-Path $Package $(if($Frontend -eq 'gpui'){'ytm-revamped-gpui.exe'}else{'ytm-revamped.exe'})) -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\relaunch.stdout.log" -RedirectStandardError "$profile\relaunch.stderr.log"
$null=$p.Handle;$started=$p.StartTime;$hwnd=[IntPtr]::Zero
@{pid=$p.Id;path=$p.Path;startedUtc=$started.ToUniversalTime().ToString('o');previous_pid=$firstPid;previous_exit=0}|ConvertTo-Json|Set-Content "$profile\owned-relaunch.json"
for($i=0;$i -lt 200;$i++){
 if($p.HasExited){throw 'Relaunch exited before window'}
 $hwnd=if($Frontend -eq 'gpui'){[SliceWindow]::Find($p.Id)}else{[SliceWindow]::Titled($p.Id,'YouTube Music')}
 if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50
}
Start-Sleep -Seconds 3
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
Assert-Restored 'one'
Open-Queue
if($Frontend -eq 'gpui'){
 if(@(Queue-Rows).Count -ne 3){throw 'Reordered/removed queue not restored'}
 Queue-ToggleState 'Repeat one' $true
 Queue-ToggleState 'Shuffle off' $false
}
Queue-Capture 'restored-startup' -PlaybackOptions
if($Frontend -eq 'gpui') {
 # Both remaining song occurrences are identical; only the entry ID distinguishes them.
 $rows=Queue-Rows
 if($rows.Count -ne 3 -or $rows[0].Current.Name -ne $rows[1].Current.Name){throw 'Restored duplicate identity fixture missing'}
 Queue-Menu 0 'Remove from queue'
 if(@(Queue-Rows).Count -ne 2){throw 'Restored duplicate removal failed'}
 Remember-Descendants
 $firstPid=$p.Id
 Close-OwnedWindow $p $hwnd
 if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'Restored queue launch did not exit cleanly'}
 foreach($owned in $script:ownedDescendants.Values){
  $still=Get-CimInstance Win32_Process -Filter "ProcessId=$($owned.ProcessId)"
  if($still -and $still.CreationDate -eq $owned.CreationDate){throw 'Restored launch left helper alive'}
 }
  & python "$PSScriptRoot/queue-profile.py" verify-restored $profile
  if($LASTEXITCODE -ne 0){throw 'Restored queue action removed the wrong entry ID'}
 $p=Start-Process (Join-Path $Package $(if($Frontend -eq 'gpui'){'ytm-revamped-gpui.exe'}else{'ytm-revamped.exe'})) -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\identity-relaunch.stdout.log" -RedirectStandardError "$profile\identity-relaunch.stderr.log"
 $null=$p.Handle;$started=$p.StartTime;$hwnd=[IntPtr]::Zero
 @{pid=$p.Id;path=$p.Path;startedUtc=$started.ToUniversalTime().ToString('o');previous_pid=$firstPid;previous_exit=0}|ConvertTo-Json|Set-Content "$profile\owned-identity-relaunch.json"
 for($i=0;$i -lt 200;$i++){
  if($p.HasExited){throw 'Relaunch exited before window'}
  $hwnd=if($Frontend -eq 'gpui'){[SliceWindow]::Find($p.Id)}else{[SliceWindow]::Titled($p.Id,'YouTube Music')}
  if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50
 }
 Start-Sleep -Seconds 3
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Assert-Restored 'one'
 Open-Queue
 if(@(Queue-Rows).Count -ne 2){throw 'Identity-checked queue not restored'}
 Queue-Invoke 'Open Now Playing'
 Assert-QueueToggle (Queue-Node 'Repeat one') 'Repeat one' $true
 Assert-QueueToggle (Queue-Node 'Shuffle off') 'Shuffle off' $false
 Queue-Invoke 'Queue'
 Queue-Invoke 'Clear'
 Queue-Node 'Queue is empty' (Queue-Group) | Out-Null
}
@{frontend=$Frontend;seed_volume=3;restored_paused=$true;relaunch=$true;reorder_remove=($Frontend -eq 'gpui');duplicate=$true;restored_identity=($Frontend -eq 'gpui');removed_entry=30;toggles=$true;feedback_seeks=0;input='UIA Invoke/Toggle; in-process tests cover drag and keyboard';first_exit=0}|ConvertTo-Json|Set-Content "$profile\queue-result.json"
