# Runs inside slice.ps1's owned-process try/finally. No desktop input injection.
if(-not $Fixture){throw 'Smart/DJ requires fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function Sm-Node([string]$name,[switch]$Action,[switch]$Slider){
 $until=[DateTime]::UtcNow.AddSeconds(15)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  foreach($n in $nodes){if($n.Current.Name -like $name){
   if(($Action -or $Slider -or $n.Current.IsOffscreen) -and $n.Current.IsKeyboardFocusable -and -not $n.Current.HasKeyboardFocus){$n.SetFocus();Start-Sleep -Milliseconds 100}
   if($n.Current.IsOffscreen){continue}
   if($Slider -and $n.Current.ControlType -ne [System.Windows.Automation.ControlType]::Slider){continue}
   if(-not $Action){return $n}
   if($n.Current.IsEnabled -and @($n.GetSupportedPatterns()|Where-Object{$_.ProgrammaticName -match 'InvokePattern|TogglePattern|SelectionItemPattern'}).Count){return $n}
  }}
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $until)
 @($nodes|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;offscreen=$_.Current.IsOffscreen}})|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/smart-dj-missing.json"
 Capture 'smart-dj-missing';throw "Missing Smart/DJ node: $name"
}
function Sm-Find([string]$name){
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 foreach($n in $ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){if($n.Current.Name -like $name){return $n}}
 return $null
}
function Sm-Invoke([string]$name){
 $n=Sm-Node $name -Action;$pattern=$null
 if($n.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($n.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 else{$n.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()}
 Start-Sleep -Milliseconds 400
}
function Sm-Value([string]$name,[string]$value){
 (Sm-Node $name).GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($value)
 Start-Sleep -Milliseconds 500
}
function Sm-Data {
 $json=& python "$PSScriptRoot/smart-dj-data.py" $profile
 if($LASTEXITCODE -ne 0){throw 'Synthetic Smart/DJ persistence check failed'}
 return ($json|ConvertFrom-Json)
}
function Sm-Capture([string]$surface){
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 $records=@($nodes|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;focusable=$_.Current.IsKeyboardFocusable;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})
 if(@($records|Where-Object{$_.type -eq 'ControlType.Button' -and [string]::IsNullOrWhiteSpace($_.name)}).Count){throw 'Unnamed Smart/DJ button'}
 $records|ConvertTo-Json -Depth 5|Set-Content -Encoding UTF8 "$profile/uia-$surface.json"
 if($SmartDjFunctionalOnly){return}
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]::new(-1),0,0,0,0,0x13)
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14);Start-Sleep -Milliseconds 350
  $dpi=[SliceWindow]::GetDpiForWindow($hwnd);if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   $height=if($dpi -eq 168){1600}else{1000}
   for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$height,0x14);Start-Sleep -Milliseconds 350}
   if($surface -eq 'dj-settings'){
    # Show the DJ settings at the bottom of Integrations, using only owned-window messages.
    $r=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
    $point=[IntPtr]((([int]($r.top+($r.bottom-$r.top)*0.65)) -shl 16) -bor (($r.right-150) -band 65535))
    if($Frontend -eq 'slint'){
     $client=New-Object SliceWindow+Point;$client.x=$r.right-150;$client.y=[int]($r.top+($r.bottom-$r.top)*0.65)
     [void][SliceWindow]::ScreenToClient($hwnd,[ref]$client)
     [void][SliceWindow]::SendMessage($hwnd,0x200,[IntPtr]0,[IntPtr](($client.y -shl 16) -bor ($client.x -band 65535)))
    }
    for($wheel=0;$wheel -lt 12;$wheel++){[void][SliceWindow]::SendMessage($hwnd,0x20A,[IntPtr](-120 -shl 16),$point);Start-Sleep -Milliseconds 30}
    Start-Sleep -Milliseconds 250
   }
   $tag="$Frontend-$surface-$dpi-$width";Capture $tag
   @{file="$profile/$tag.png";surface=$surface;frontend=$Frontend;width=$width;dpi=$dpi}|ConvertTo-Json -Compress|Add-Content -Encoding UTF8 "$profile/smart-dj-captures.jsonl"
  }
 }
 for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 300}
}
function Sm-Library {Sm-Invoke 'Library';Sm-Invoke 'Smart playlists';$null=Sm-Node 'New smart playlist' -Action}
function Sm-Queue {Start-Sleep -Seconds 1;return (Sm-Data).queue}
if($SmartPlaylistAiScenario){. "$PSScriptRoot/smart-playlist-ai-steps.ps1";return}
if($Frontend -eq 'gpui'){Click-Slider 'Volume' 0.01;Assert-SafeVolume}
$initial=Sm-Data
if($initial.definitions.Count -ne 2){throw 'Wrong smart seed'}
$nestedBefore=($initial.definitions|Where-Object name -eq 'Nested fixture').rules|ConvertTo-Json -Depth 12 -Compress
Sm-Library;Sm-Invoke 'Flat fixture*';$null=Sm-Node 'Edit' -Action;Sm-Capture 'smart-page'
Sm-Invoke 'Edit';$null=Sm-Node 'Smart playlist name';Sm-Capture 'smart-flat';Sm-Invoke 'Cancel smart playlist editing'
Sm-Library;Sm-Invoke 'Nested fixture*';Sm-Invoke 'Edit'
# GPUI edits nested rules in the tree (P11.5e); Slint keeps its read-only notice.
if($Frontend -eq 'gpui'){$null=Sm-Node 'Match mode, Group 2,*';if(Sm-Find "This smart playlist uses nested rules*"){throw 'GPUI still shows the read-only nested notice'}}else{$null=Sm-Node "This smart playlist uses nested rules*"}
Sm-Capture 'smart-nested';Sm-Invoke 'Cancel smart playlist editing'
$djDestination=if($Frontend -eq 'gpui'){'Smart DJ'}else{'DJ'}
Sm-Invoke $djDestination;$null=Sm-Node 'Accept all' -Action;Sm-Capture 'dj'
# With prompts disabled, the deterministic planner is already usable.
$noProvider=$true
Sm-Invoke 'Settings';Sm-Invoke 'Integrations';$aiToggle=if($Frontend -eq 'gpui'){'Enable AI for DJ and Smart Playlists'}else{'Enable DJ prompts'};$null=Sm-Node $aiToggle -Action
Sm-Invoke $aiToggle;Sm-Capture 'dj-settings'
if(Test-Path "$profile/mock-receipts.jsonl"){throw 'A provider request started before Interpret'}
Sm-Invoke $djDestination;Sm-Value 'DJ prompt' 'More discoveries';Sm-Invoke 'Interpret';$null=Sm-Node 'Apply' -Action;Sm-Capture 'dj-prompt-review'
if($Frontend -eq 'slint' -or $SmartDjGalleryOnly){
 @{gallery=$true;no_provider_ready=$noProvider;loopback_review=$true;no_playback=$true}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/smart-dj-result.json"
 return
}
Sm-Invoke 'Apply'
Sm-Invoke 'Advanced'
$slider=Sm-Node 'Familiar to Discovery' -Slider
if($slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value -ne 3){throw 'Prompt Apply did not update discovery'}
Invoke-WebRequest "$mockUrl/mode/delay" -UseBasicParsing|Out-Null
Sm-Value 'DJ prompt' 'A later synthetic request';Sm-Invoke 'Interpret'
$slider=Sm-Node 'Familiar to Discovery' -Slider;$slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue(1)
Start-Sleep -Seconds 3
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$apply=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Apply')))
if($apply -and -not $apply.Current.IsOffscreen){throw 'Stale prompt review survived manual knob change'}
if((Sm-Node 'Familiar to Discovery' -Slider).GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value -ne 1){throw 'Stale prompt overwrote manual setting'}
Invoke-WebRequest "$mockUrl/mode/ok" -UseBasicParsing|Out-Null
Sm-Library;Sm-Invoke 'New smart playlist';Sm-Value 'Smart playlist name' 'Created native';Sm-Invoke 'Add condition to group 1';$null=Sm-Node '*songs match*';Sm-Invoke 'Save smart playlist'
Sm-Invoke 'Edit';Sm-Value 'Limit songs' '12';Sm-Invoke 'Save smart playlist'
$created=(Sm-Data).definitions|Where-Object name -eq 'Created native'
if($created.rules.limit -ne 12){throw 'Flat edit did not persist'}
Remember-Descendants;Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'Owned relaunch close failed'}
$oldPid=$p.Id
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList $launchArgs -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch-stdout.log" -RedirectStandardError "$profile/relaunch-stderr.log"
$null=$p.Handle;$started=$p.StartTime
for($i=0;$i -lt 200;$i++){if($p.HasExited){throw 'Relaunch exited early'};$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50}
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Seconds 4
@{previous=$oldPid;pid=$p.Id;startedUtc=$started.ToUniversalTime().ToString('o')}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/owned-relaunch.json"
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
Click-Slider 'Volume' 0.01;Assert-SafeVolume
Sm-Library;Sm-Invoke 'Created native*';Sm-Invoke 'Edit'
if((Sm-Node 'Limit songs').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -ne '12'){throw 'Relaunch lost editor limit'}
Sm-Invoke 'Cancel smart playlist editing';Sm-Invoke 'Delete';Sm-Invoke 'Cancel'
if(@((Sm-Data).definitions|Where-Object name -eq 'Created native').Count -ne 1){throw 'Delete Cancel removed the definition'}
Sm-Invoke 'Delete';Sm-Invoke 'Confirm delete'
if(@((Sm-Data).definitions|Where-Object name -eq 'Created native').Count -ne 0){throw 'Confirmed delete did not persist'}
$nestedAfter=((Sm-Data).definitions|Where-Object name -eq 'Nested fixture').rules|ConvertTo-Json -Depth 12 -Compress
if($nestedBefore -ne $nestedAfter){throw 'Nested rules changed'}
Sm-Invoke $djDestination;$null=Sm-Node 'Accept all' -Action
Sm-Invoke 'Advanced'
(Sm-Node 'Familiar to Discovery' -Slider).GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue(2)
$lock=Sm-Node 'Lock Fixture track*' -Action;$lockedTitle=$lock.Current.Name.Substring(5);Sm-Invoke $lock.Current.Name
$null=Sm-Node "Unlock $lockedTitle" -Action
Sm-Invoke 'Accept all';$accepted=Sm-Queue
if((($accepted.items|Select-Object -First 5 -ExpandProperty entry) -join ',') -ne '10,20,30,40,50'){throw 'Accept changed manual queue priority'}
if(@($accepted.items|Where-Object {$_.dj -and $_.title -eq $lockedTitle}).Count -ne 1){throw 'Accepted lock missing from queue'}
Sm-Invoke 'Start';$null=Sm-Node 'Play DJ now' -Action;Assert-SafeVolume;Sm-Invoke 'Play DJ now'
# Queue persistence is asynchronous; wait for the asserted result, not a fixed delay.
$deadline=[DateTime]::UtcNow.AddSeconds(15)
do {
 $playing=Sm-Queue
 if(-not @($playing.items|Select-Object -Skip ($playing.current+1)|Where-Object{-not $_.dj}).Count){break}
}while([DateTime]::UtcNow -lt $deadline)
if($playing.items[$playing.current].entry -ne $accepted.items[$accepted.current].entry){throw 'Play DJ now changed the current track'}
if(@($playing.items|Select-Object -Skip ($playing.current+1)|Where-Object{-not $_.dj}).Count){throw 'Play DJ now retained upcoming manual tracks'}
$advance=$playing.items.Count-$playing.current-4
for($i=0;$i -lt $advance;$i++){Assert-SafeVolume;Sm-Invoke 'Next'}
$deadline=[DateTime]::UtcNow.AddSeconds(15)
do {$topped=Sm-Queue;if($topped.items.Count -gt $playing.items.Count){break}}while([DateTime]::UtcNow -lt $deadline)
$topupPassed=$topped.items.Count -gt $playing.items.Count
Sm-Invoke 'Pause';Sm-Invoke 'Stop'
 $logs=(Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 if($logs -match 'synthetic-p115c-only|A later synthetic request|familiar_discovery'){throw 'Sensitive prompt material appeared in app logs'}
 if([regex]::Matches($logs,'GPUI seek command').Count -ne 0){throw 'Smart/DJ scenario generated a feedback seek'}
@{pass=$topupPassed;automatic_topup=$topupPassed;no_provider_ready=$noProvider;nested_preserved=$true;create_edit_relaunch=$true;delete_cancel_confirm=$true;prompt_apply=$true;manual_change_fence=$true;locked_title=$lockedTitle;accepted=$accepted;playing=$playing;topped=$topped}|ConvertTo-Json -Depth 8|Set-Content -Encoding UTF8 "$profile/smart-dj-result.json"
if($ResourceSanity){
 $results=@()
 try { foreach($state in @('visible','minimized','hidden')){
  if($state -eq 'minimized'){[void][SliceWindow]::ShowWindow($hwnd,6)}
  if($state -eq 'hidden'){[void][SliceWindow]::ShowWindow($hwnd,9);[void][SliceWindow]::ShowWindow($hwnd,0)}
  Start-Sleep -Seconds 5
  $presentBefore=@(Select-String -Path "$profile/data/logs/*.log" -SimpleMatch 'present outcome outcome=Presented').Count
  $p.Refresh();$cpu=$p.TotalProcessorTime.TotalMilliseconds;$clock=[Diagnostics.Stopwatch]::StartNew();Start-Sleep -Seconds 10;$p.Refresh();$clock.Stop()
  $presentAfter=@(Select-String -Path "$profile/data/logs/*.log" -SimpleMatch 'present outcome outcome=Presented').Count
  $results+=@{state=$state;wall_ms=$clock.Elapsed.TotalMilliseconds;cpu_ms=$p.TotalProcessorTime.TotalMilliseconds-$cpu;working_set=$p.WorkingSet64;private_bytes=$p.PrivateMemorySize64;presented=$presentAfter-$presentBefore}
 }} finally { [void][SliceWindow]::ShowWindow($hwnd,4) }
 $results|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/resource-sanity.json"
}
if(-not $topupPassed){throw 'DJ did not top up after advancing queue (P115C-TOPUP-001; result and resource evidence retained)'}
