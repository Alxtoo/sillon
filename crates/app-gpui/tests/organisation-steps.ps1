# Runs inside slice.ps1's owned-process try/finally; UIA and owned HWND messages only.
if(-not $Fixture){throw 'Organisation requires offline fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function Org-Node([string]$name,[switch]$Action){
 $until=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  foreach($node in $nodes){
   if($node.Current.Name -like $name){
    if($node.Current.IsOffscreen -and $node.Current.IsKeyboardFocusable){$node.SetFocus();Start-Sleep -Milliseconds 150}
    if($node.Current.IsOffscreen){continue}
    if(-not $Action){return $node}
    if($node.Current.IsEnabled -and @($node.GetSupportedPatterns()|Where-Object{$_.ProgrammaticName -match 'InvokePattern|TogglePattern|SelectionItemPattern'}).Count){return $node}
   }
  }
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $until)
 @($nodes|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;offscreen=$_.Current.IsOffscreen}})|ConvertTo-Json|Set-Content "$profile/organisation-missing.json"
 Capture 'organisation-missing';throw "Missing organisation node: $name"
}
function Org-Invoke([string]$name){
 $node=Org-Node $name -Action;$pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 else{$node.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()}
 Start-Sleep -Milliseconds 400
}
function Org-Back {
 if($Frontend -eq 'gpui'){Invoke-ShellHistory $p $hwnd 'Back';Start-Sleep -Milliseconds 400}else{Org-Invoke 'Back'}
}
function Org-Focus($node){
 $node.SetFocus();$until=[DateTime]::UtcNow.AddSeconds(3)
 while(-not $node.Current.HasKeyboardFocus -and [DateTime]::UtcNow -lt $until){Start-Sleep -Milliseconds 50}
 if(-not $node.Current.HasKeyboardFocus){throw "UIA did not focus $($node.Current.Name) before activation"}
}
function Org-Value([string]$value){
 $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Edit)))
 $fields=@($nodes|Where-Object{-not $_.Current.IsOffscreen -and $_.Current.IsEnabled -and $_.Current.Name -notin @('Search YouTube Music','Filter playlists','Filter songs')})
 if($fields.Count -ne 1){throw "Expected one organisation editor, got $($fields.Count)"}
 $fields[0].GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($value)
 Start-Sleep -Milliseconds 350
}
function Org-Menu([string]$title,[string]$action){
 if($Frontend -eq 'gpui'){Org-Invoke "Actions for $title"}else{
  Org-Focus (Org-Node "$title*" -Action)
  [void][SliceWindow]::SendMessage($hwnd,0x100,[IntPtr]93,[IntPtr]1)
  [void][SliceWindow]::SendMessage($hwnd,0x101,[IntPtr]93,[IntPtr]::new(0xC0000001))
 }
 Org-Invoke $action
}
function Org-Data {
 $json=& python "$PSScriptRoot/organisation-counts.py" $profile
 if($LASTEXITCODE -ne 0){throw 'Organisation persistence read failed'}
 return ($json|ConvertFrom-Json)
}
function Org-Capture([string]$surface){
 if($OrganisationFunctionalOnly){return}
 # Show the owned reference window without taking desktop focus.
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]::new(-1),0,0,0,0,0x13)
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14);Start-Sleep -Milliseconds 350
  $dpi=[SliceWindow]::GetDpiForWindow($hwnd);if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   $height=if($dpi -eq 168){1600}else{1000}
   for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$height,0x14);Start-Sleep -Milliseconds 300}
   $tag="$Frontend-$surface-$dpi-$width";Capture $tag
   @{file="$profile/$tag.png";surface=$surface;frontend=$Frontend;width=$width;dpi=$dpi}|ConvertTo-Json -Compress|Add-Content "$profile/organisation-captures.jsonl"
  }
 }
 for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 300}
}
$initial=Org-Data
if($initial.folders.Count -ne 2 -or $initial.members.Count -ne 4 -or $initial.filters.Count -ne 1){throw 'Wrong organisation seed'}
Org-Invoke 'Library'
if($Frontend -eq 'gpui'){
 (Org-Node 'Library filters and tools').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
}
$null=Org-Node 'New folder' -Action
Org-Capture 'pinned-library'
Org-Invoke 'Night collection*';$null=Org-Node 'Unavailable*Archived playlist 1*';Org-Capture 'folder-page'
Org-Back;Org-Menu 'Fixture playlist' 'Move to folder*';Org-Capture 'move-dialog';Org-Invoke 'Cancel'
Org-Menu 'Fixture playlist' 'Edit tags*';$null=Org-Node 'Remove tag Calm';Org-Capture 'tags-dialog';Org-Invoke 'Cancel'
Org-Invoke 'Saved filter: Evening picks';$null=Org-Node 'Clear filter';Org-Capture 'filter-tag'
Org-Invoke 'Clear filter'
if($Frontend -eq 'slint'){
 @{gallery=$true;writes=$false;no_playback=$true}|ConvertTo-Json|Set-Content "$profile/organisation-result.json"
 return
}
Org-Invoke 'New folder';Org-Value 'Working folder';Org-Invoke 'Save'
$until=[DateTime]::UtcNow.AddSeconds(10)
do{$data=Org-Data;if(@($data.folders|Where-Object name -eq 'Working folder').Count){break};Start-Sleep -Milliseconds 100}while([DateTime]::UtcNow -lt $until)
if($data.folders.Count -ne 3){throw 'Folder creation did not persist'}
Org-Menu 'Empty local folder' 'Rename';Org-Value 'Cancel';Org-Invoke 'Save'
$cancelBefore=Org-Data
if(@($cancelBefore.folders|Where-Object name -eq 'Cancel').Count -ne 1){throw 'Cancel-named folder did not persist'}
Org-Menu 'Fixture playlist' 'Move to folder*'
$cancelChoices=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Cancel')))|Where-Object{-not $_.Current.IsOffscreen -and $_.Current.IsKeyboardFocusable})
if($cancelChoices.Count -ne 2){throw 'Expected distinct Cancel action and Cancel-named folder'}
Org-Focus (Org-Node 'Working folder' -Action)
if([SliceWindow]::Find($p.Id) -ne $hwnd){throw 'Keyboard cancellation target is not the owned window'}
# GPUI consumes key-down in its message pump, so queue owned-HWND pairs.
foreach($key in @(0x24,0x0D)){
 if(-not [SliceWindow]::PostMessage($hwnd,0x100,[IntPtr]$key,[IntPtr]1)){throw 'Owned key-down could not be queued'}
 if(-not [SliceWindow]::PostMessage($hwnd,0x101,[IntPtr]$key,[IntPtr]::new(0xC0000001))){throw 'Owned key-up could not be queued'}
 Start-Sleep -Milliseconds 200
}
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$remaining=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Move to folder')))
if($remaining -and -not $remaining.Current.IsOffscreen){throw 'Home/Enter did not cancel the Move dialog'}
if(($cancelBefore|ConvertTo-Json -Depth 6 -Compress) -ne ((Org-Data)|ConvertTo-Json -Depth 6 -Compress)){throw 'Keyboard Cancel changed organisation membership'}
@{pass=$true;distinct_cancel_choices=$cancelChoices.Count;owned_hwnd_home_enter=$true;membership_unchanged=$true}|ConvertTo-Json|Set-Content "$profile/organisation-cancel-keyboard.json"
Org-Menu 'Cancel' 'Rename';Org-Value 'Empty local folder';Org-Invoke 'Save'
Org-Menu 'Fixture playlist' 'Move to folder*';Org-Invoke 'Working folder'
Org-Menu 'Empty playlist' 'Move to folder*';Org-Invoke 'Working folder'
Org-Menu 'Working folder' 'Rename';Org-Value 'Renamed folder';Org-Invoke 'Save'
Org-Menu 'Renamed folder' 'Pin';Org-Invoke 'Renamed folder*';$null=Org-Node 'Unpin';Org-Back
Org-Invoke 'Saved filter: Evening picks';Org-Menu 'Fixture playlist' 'Edit tags*'
Org-Value 'Focus';Org-Invoke 'Add tag';$null=Org-Node 'Remove tag Focus';Org-Invoke 'Save'
Org-Invoke 'Clear filter'
$tag=Org-Node 'Tag: Focus' -Action;Org-Focus $tag;$tag.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 600
$focused=Org-Node 'Tag: Focus' -Action
if(-not $focused.Current.HasKeyboardFocus){throw 'Tag filter stole opener focus'}
Org-Invoke 'Save filter';Org-Value 'Focus filter';Org-Invoke 'Save'
$saved=Org-Node 'Saved filter: Focus filter' -Action;Org-Focus $saved;$saved.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 600
if(-not (Org-Node 'Saved filter: Focus filter' -Action).Current.HasKeyboardFocus){throw 'Saved filter stole opener focus'}
Org-Invoke 'Fixture playlist*';$null=Org-Node 'History' -Action;Org-Back;$null=Org-Node 'New folder' -Action
$clear=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Clear filter')))
if($clear -and -not $clear.Current.IsOffscreen){Org-Invoke 'Clear filter'}
Org-Menu 'Empty local folder' 'Delete';Org-Invoke 'Cancel'
if(@((Org-Data).folders|Where-Object name -eq 'Empty local folder').Count -ne 1){throw 'Cancel deleted folder'}
Org-Menu 'Empty local folder' 'Delete';Org-Invoke 'Confirm delete'
Org-Invoke 'Saved filter actions: Focus filter';Org-Invoke 'Delete';Org-Invoke 'Cancel'
if(@((Org-Data).filters|Where-Object name -eq 'Focus filter').Count -ne 1){throw 'Cancel deleted saved filter'}
Org-Invoke 'Saved filter actions: Focus filter';Org-Invoke 'Rename';Org-Value 'Renamed filter';Org-Invoke 'Save'
$before=Org-Data;$before|ConvertTo-Json -Depth 6|Set-Content "$profile/organisation-before-relaunch.json"
if($before.folders.Count -ne 2 -or $before.members.Count -ne 6 -or $before.filters.Count -ne 2 -or @($before.folders|Where-Object {$_.name -eq 'Renamed folder' -and $_.pinned -eq 1}).Count -ne 1){throw 'Wrong persisted organisation state'}
Remember-Descendants;$firstPid=$p.Id;Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'Organisation first launch exit failed'}
foreach($owned in $script:ownedDescendants.Values){$still=Get-CimInstance Win32_Process -Filter "ProcessId=$($owned.ProcessId)";if($still -and $still.CreationDate -eq $owned.CreationDate){throw 'Organisation first launch helper survived'}}
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch.stdout.log" -RedirectStandardError "$profile/relaunch.stderr.log"
$null=$p.Handle;$started=$p.StartTime;$hwnd=[IntPtr]::Zero
@{pid=$p.Id;path=$p.Path;startedUtc=$started.ToUniversalTime().ToString('o');previous_pid=$firstPid;previous_exit=0}|ConvertTo-Json|Set-Content "$profile/owned-relaunch.json"
for($i=0;$i -lt 200;$i++){if($p.HasExited){throw 'Organisation relaunch exited'};$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50}
Start-Sleep -Seconds 3;$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
Org-Invoke 'Library'
(Org-Node 'Library filters and tools').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
$null=Org-Node 'Saved filter: Renamed filter';$null=Org-Node 'Tag: Focus'
Org-Invoke 'Renamed folder*';$null=Org-Node 'Unpin';$null=Org-Node 'Fixture playlist*';$null=Org-Node 'Empty playlist*'
$after=Org-Data
if(($before|ConvertTo-Json -Depth 6 -Compress) -ne ($after|ConvertTo-Json -Depth 6 -Compress)){throw 'Organisation changed across relaunch'}
# Descriptive sanity only: one paused folder, 10 s settle + 10 s/sample; no threshold or reruns.
$resources=@()
foreach($state in $(if($OrganisationFunctionalOnly){@()}else{@('visible','minimized','hidden')})){
 if($state -eq 'visible'){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]::new(-1),50,50,1280,1000,0x10)}
 elseif($state -eq 'minimized'){[void][SliceWindow]::ShowWindow($hwnd,6)}
 else{[void][SliceWindow]::ShowWindow($hwnd,4);[void][SliceWindow]::ShowWindow($hwnd,0)}
 Start-Sleep -Seconds 10
 $p.Refresh();$cpu=$p.TotalProcessorTime.TotalSeconds
 $logs=(Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 $present=[regex]::Matches($logs,'present outcome outcome=Presented').Count
 $watch=[Diagnostics.Stopwatch]::StartNew();Start-Sleep -Seconds 10;$p.Refresh();$seconds=$watch.Elapsed.TotalSeconds
 $logs=(Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 $resources+=@{state=$state;seconds=$seconds;cpu_percent_one_core=100*($p.TotalProcessorTime.TotalSeconds-$cpu)/$seconds;working_set_bytes=$p.WorkingSet64;private_bytes=$p.PrivateMemorySize64;presented=[regex]::Matches($logs,'present outcome outcome=Presented').Count-$present;visible=[SliceWindow]::IsWindowVisible($hwnd);minimized=[SliceWindow]::IsIconic($hwnd)}
 $resources|ConvertTo-Json|Set-Content "$profile/organisation-resources.json"
}
[void][SliceWindow]::ShowWindow($hwnd,4)
$requests=Get-Content "$profile/fixture-requests.jsonl"|ForEach-Object{$_|ConvertFrom-Json}
if(@($requests|Where-Object{$_.method -in @('playlist.add','playlist.remove','playlist.create','like','unlike','stream.resolve')}).Count){throw 'Organisation scenario performed a remote mutation or playback'}
@{pass=$true;focus_preserved=$true;cancel_preserved=$true;relaunch_persisted=$true;folders=$after.folders.Count;members=$after.members.Count;filters=$after.filters.Count;no_playback=$true;captures=(-not $OrganisationFunctionalOnly);resource_samples=$resources.Count}|ConvertTo-Json|Set-Content "$profile/organisation-result.json"
