# P11.5e native scenario (nested Smart Playlist tree editor), dot-sourced by slice.ps1.
# UIA plus window messages to our own HWND only. No playback, no desktop input. ASCII only.
if(-not $Fixture){throw 'P11.5e requires offline fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function E-All { [System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) }
function E-Dump([string]$tag) {
 @(E-All|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;offscreen=$_.Current.IsOffscreen;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})|ConvertTo-Json -Depth 4|Set-Content -Encoding UTF8 "$profile\$tag-uia.json"
}
function E-Find([string]$name,[switch]$Action) {
 foreach($node in E-All){
  if($node.Current.Name -notlike $name){continue}
  if(-not $Action){return $node}
  foreach($pattern in $node.GetSupportedPatterns()){if($pattern.ProgrammaticName -match 'InvokePattern|TogglePattern|SelectionItemPattern'){return $node}}
 }
 return $null
}
function E-Node([string]$name,[switch]$Action,[int]$Seconds=10) {
 $until=[DateTime]::UtcNow.AddSeconds($Seconds)
 do { $node=E-Find $name -Action:$Action; if($node){return $node}; Start-Sleep -Milliseconds 100 } while([DateTime]::UtcNow -lt $until)
 E-Dump 'p115e-missing'; Capture 'p115e-missing'; throw "Missing P11.5e node: $name"
}
# P115D-OBS-001: Invoke on a control clipped at the window edge does nothing, so the control is
# first scrolled well inside the content (wheel messages to our own window).
function E-Reveal([string]$name,[switch]$Action) {
 $last=$null
 for($i=0;$i -lt 120;$i++){
  $node=E-Node $name -Action:$Action
  $r=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
  $box=$node.Current.BoundingRectangle
  $painted=-not $node.Current.IsOffscreen
  if($painted -and $box.Top -ge $r.top+160 -and $box.Bottom -le $r.bottom-180){return $node}
  if($painted -and $box.Top -eq $last){return $node}
  $last=$box.Top
  $delta=if($painted -and $box.Top -lt $r.top+160){120}else{-120}
  $point=[IntPtr]((($r.top+350) -shl 16) -bor (($r.right-150) -band 65535))
  [void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr]($delta -shl 16),$point);Start-Sleep -Milliseconds 80
 }
 return E-Node $name -Action:$Action
}
function E-Invoke([string]$name) {
 $node=E-Reveal $name -Action
 if($node.Current.IsOffscreen){throw "P11.5e control stays offscreen: $name"}
 if(-not $node.Current.IsEnabled){throw "Disabled P11.5e control: $name"}
 $pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 else{$node.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()}
 Start-Sleep -Milliseconds 350
}
function E-Value([string]$name,[string]$value) {
 $node=E-Reveal $name
 $node.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($value)
 Start-Sleep -Milliseconds 400
}
function E-Shown([string]$name) {
 return (E-Node $name).GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value
}
function E-Disabled([string]$name) {
 $node=E-Reveal $name
 if($node.Current.IsEnabled){throw "P11.5e control should be disabled: $name"}
}
function E-Data {
 $json=& python "$PSScriptRoot/p115e-data.py" $profile
 if($LASTEXITCODE -ne 0){throw 'Synthetic P11.5e persistence check failed'}
 return ($json|ConvertFrom-Json)
}
function E-Raw([string]$name) { return (E-Data).$name.raw }
function E-WaitRaw([string]$name,[string]$expected,[string]$what) {
 $deadline=[DateTime]::UtcNow.AddSeconds(10)
 do { $raw=E-Raw $name; if($raw -ceq $expected){return}; Start-Sleep -Milliseconds 200 } while([DateTime]::UtcNow -lt $deadline)
 @{expected=$expected;actual=$raw}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile\p115e-mismatch-$what.json"
 throw "Stored rules differ: $what"
}
function E-Library { E-Invoke 'Library';E-Invoke 'Smart playlists';$null=E-Node 'New smart playlist' -Action }
function E-Open([string]$definition) { E-Library;E-Invoke "$definition*";E-Invoke 'Edit';$null=E-Node 'Smart playlist name' }
function E-Capture([string]$surface,[string]$assert) {
 # The page is asserted after every move and resize, before each capture.
 $check={ $n=E-Reveal $assert; if($n.Current.IsOffscreen){throw "Capture page not shown: $surface"} }
 & $check
 if($FunctionalOnly){return}
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14);Start-Sleep -Milliseconds 350
  $dpi=[SliceWindow]::GetDpiForWindow($hwnd);if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   $height=if($dpi -eq 168){1600}else{1000}
   for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$height,0x14);Start-Sleep -Milliseconds 350}
   & $check
   $tag="$Frontend-p115e-$surface-$dpi-$width";Capture $tag
   @{file="$profile/$tag.png";surface=$surface;frontend=$Frontend;width=$width;dpi=$dpi;asserted=$assert}|ConvertTo-Json -Compress|Add-Content -Encoding UTF8 "$profile/p115e-captures.jsonl"
  }
 }
 for($pass=0;$pass -lt 2;$pass++){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 300}
}
$FunctionalOnly=$P115eFunctionalOnly
if($Frontend -eq 'gpui'){Click-Slider 'Volume' 0.01;Assert-SafeVolume}
$seed=E-Data
foreach($name in @('Nested fixture','Flat fixture','Conditions fixture','Items fixture','Empty Any fixture')){if(-not $seed.$name){throw "Wrong P11.5e seed: $name"}}
$expected=(Get-Content "$profile\p115e-expected-nested.json" -Raw).Trim()
if($Frontend -eq 'slint'){
 # Reference only: Slint keeps its flat editor and the read-only notice for nested rules.
 E-Open 'Flat fixture';E-Capture 'flat' 'Smart playlist name';E-Invoke 'Cancel smart playlist editing'
 E-Open 'Nested fixture';E-Capture 'nested' 'This smart playlist uses nested rules*';E-Invoke 'Cancel smart playlist editing'
 @{slint_reference=$true}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/p115e-result.json"
 return
}
# 1. The seeded depth-3 definition opens as an editable tree.
E-Open 'Nested fixture'
$null=E-Node 'Match mode, Group 1 (top level), All of, 3 items*'
$null=E-Node 'Match mode, Group 3, All of, 2 items, item 2 of 2 in group 2*'
if(E-Find 'This smart playlist uses nested rules*'){throw 'Read-only nested notice still shown'}
E-Disabled 'Add group to group 3 *unavailable: Groups can nest at most 3 levels deep'
E-Capture 'nested' 'Match mode, Group 3,*'
# 2. Add a group and a condition, change a mode, move a node, remove a node, edit a value.
E-Invoke 'Add group to group 1'
$null=E-Node 'Match mode, Group 4, Any of, 1 item, item 4 of 4 in group 1*'
E-Invoke 'Add condition to group 2'
$null=E-Node 'Remove Condition 3 of 3 in group 2: Liked is yes'
E-Invoke 'Match mode, Group 2,*';E-Invoke 'All of'
$null=E-Node 'Match mode, Group 2, All of*'
E-Invoke 'Move Condition 3 of 4 in group 1: In playlist is in Fixture playlist';E-Invoke 'Move into group 4 (below)'
$null=E-Node 'Remove Condition 1 of 2 in group 4: In playlist is in Fixture playlist'
E-Invoke 'Remove Condition 1 of 2 in group 3: Duration shorter than 2:00'
$null=E-Node 'Remove Condition 1 of 1 in group 3: Plays at most 5'
E-Value 'Value, Condition 1 of 3 in group 2*' 'artist 2'
$null=E-Node 'Remove Condition 1 of 3 in group 2: Artist contains artist 2'
# 3. An invalid value is explained at its node and blocks Save.
E-Value 'Value, Condition 1 of 1 in group 3*' 'x'
$null=E-Node '*Enter a whole nonnegative number*'
E-Disabled 'Save smart playlist *unavailable:*Enter a whole nonnegative number*'
E-Capture 'error' '*Enter a whole nonnegative number*'
E-Value 'Value, Condition 1 of 1 in group 3*' '5'
# 4. Local preview, then Save; the stored tree is exactly the expected tree.
$null=E-Node '*songs match*'
E-Invoke 'Save smart playlist'
E-WaitRaw 'Nested fixture' $expected 'after-edit'
# 5. Relaunch; the tree is reopened as saved, and an untouched save keeps it byte for byte.
Remember-Descendants;Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'Owned relaunch close failed'}
$oldPid=$p.Id
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList $launchArgs -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch-stdout.log" -RedirectStandardError "$profile/relaunch-stderr.log"
$null=$p.Handle;$started=$p.StartTime
for($i=0;$i -lt 200;$i++){if($p.HasExited){throw 'Relaunch exited early'};$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50}
if($hwnd -eq [IntPtr]::Zero){throw 'No relaunched window'}
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Seconds 4
@{previous=$oldPid;pid=$p.Id;startedUtc=$started.ToUniversalTime().ToString('o')}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/owned-relaunch.json"
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
Click-Slider 'Volume' 0.01;Assert-SafeVolume
E-WaitRaw 'Nested fixture' $expected 'after-relaunch'
E-Open 'Nested fixture'
$null=E-Node 'Match mode, Group 4, Any of, 2 items, item 3 of 3 in group 1*'
$null=E-Node 'Remove Condition 1 of 3 in group 2: Artist contains artist 2'
$null=E-Node '*songs match*'
E-Invoke 'Save smart playlist'
$null=E-Node 'Edit' -Action
E-WaitRaw 'Nested fixture' $expected 'untouched-nested'
# 6. A flat definition saved untouched keeps its rules byte for byte.
$flatBefore=$seed.'Flat fixture'.raw
E-Open 'Flat fixture'
$null=E-Node 'Match mode, Group 1 (top level), All of, 2 items*'
E-Capture 'flat' 'Match mode, Group 1 (top level)*'
$null=E-Node '*songs match*'
E-Invoke 'Save smart playlist'
$null=E-Node 'Edit' -Action
E-WaitRaw 'Flat fixture' $flatBefore 'untouched-flat'
# Rename changes the name in rules_json too. Compare the entire stored string except for that token.
$empty=$seed.'Empty Any fixture'
$newName='Renamed empty Any'
E-Open 'Empty Any fixture'
$null=E-Node '*Empty Any of group: matches no songs.*'
E-Value 'Smart playlist name' $newName
E-Invoke 'Save smart playlist'
$null=E-Node 'Edit' -Action
$renamed=(E-Data).$newName
$expectedRename=$empty.raw.Replace('"name":"Empty Any fixture"','"name":"Renamed empty Any"')
if($expectedRename -ceq $empty.raw -or $empty.id -cne $renamed.id -or
   -not [string]::Equals($expectedRename,$renamed.raw,[StringComparison]::Ordinal)){
 throw 'Rename changed the empty-Any definition beyond its name, or created another record'
}
# Refresh (title-bar reload) replaces this editor in the same visit. Observe admitted edits before requesting the reload.
E-Open 'Flat fixture'
E-Value 'Smart playlist name' ''
E-Disabled 'Save smart playlist *unavailable:*'
E-Value 'Smart playlist name' 'Draft refresh name'
E-Value 'Limit songs' '0'
E-Disabled 'Save smart playlist *unavailable:*'
E-Value 'Limit songs' '17'
$null=E-Node '*songs match*'
$draftName=E-Shown 'Smart playlist name'
$draftLimit=E-Shown 'Limit songs'
if($draftName -cne 'Draft refresh name' -or $draftLimit -cne '17'){throw 'Draft metadata was not displayed'}
Invoke-Name 'Refresh'
$deadline=[DateTime]::UtcNow.AddSeconds(10)
do {
 $shownName=E-Shown 'Smart playlist name';$shownLimit=E-Shown 'Limit songs'
 if($shownName -ceq 'Flat fixture' -and $shownLimit -ceq '30'){break}
 Start-Sleep -Milliseconds 100
} while([DateTime]::UtcNow -lt $deadline)
if($shownName -cne 'Flat fixture' -or $shownLimit -cne '30'){throw "Retry displayed '$shownName' / '$shownLimit'"}
$null=E-Node '*songs match*'
E-Invoke 'Save smart playlist'
$null=E-Node 'Edit' -Action
$saved=(E-Data).'Flat fixture'
if($saved.id -cne $seed.'Flat fixture'.id -or $shownName -cne $saved.rules.name -or
   $shownLimit -cne [string]$saved.rules.limit -or $saved.raw -cne $flatBefore){throw 'Save after Retry differs from the displayed definition'}
@{empty_any_before=$empty.raw;empty_any_after=$renamed.raw;id_preserved=$true;draft=@($draftName,$draftLimit);shown=@($shownName,$shownLimit);saved=@($saved.rules.name,$saved.rules.limit)}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/p115e-fix-r1.json"
# 7. Each limit disables its Add button with the reason.
E-Open 'Conditions fixture'
E-Disabled 'Add condition to group 1 *unavailable: A smart playlist can have at most 50 conditions'
E-Disabled 'Add group to group 1 *unavailable: A smart playlist can have at most 50 conditions'
E-Disabled 'Add condition to group 2 *unavailable: A smart playlist can have at most 50 conditions'
E-Capture 'limit' 'Add condition to group 2 *unavailable*'
E-Invoke 'Cancel smart playlist editing'
E-Open 'Items fixture'
E-Disabled 'Add condition to group 1 *unavailable: A group can hold at most 50 items'
E-Disabled 'Add group to group 1 *unavailable: A group can hold at most 50 items'
E-Invoke 'Cancel smart playlist editing'
$after=E-Data
foreach($name in @('Conditions fixture','Items fixture')){if($after.$name.raw -cne $seed.$name.raw){throw "Cancel changed $name"}}
$logs=(Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
if([regex]::Matches($logs,'GPUI seek command').Count -ne 0){throw 'P11.5e scenario generated a seek'}
@{pass=$true;nested_tree_shown=$true;edits=@('add group','add condition','mode','move into group','remove','value');validation_blocks_save=$true;preview=$true;saved_tree_exact=$true;relaunch_tree_exact=$true;untouched_nested_exact=$true;untouched_flat_exact=$true;limits=@('depth 3','50 conditions','50 items per group');seeks=0}|ConvertTo-Json|Set-Content -Encoding UTF8 "$profile/p115e-result.json"
if($ResourceSanity){
 E-Open 'Conditions fixture'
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
 # Typing into one value of the 50-condition tree: each edit re-validates the whole tree.
 $value='Value, Condition 1 of 25 in group 2*'
 $clock=[Diagnostics.Stopwatch]::StartNew()
 foreach($i in 1..20){(E-Node $value).GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue("artist $i")}
 $null=E-Node 'Remove Condition 1 of 25 in group 2: Artist contains artist 20'
 $clock.Stop()
 @{states=$results;twenty_value_edits_ms=$clock.Elapsed.TotalMilliseconds}|ConvertTo-Json -Depth 4|Set-Content -Encoding UTF8 "$profile/resource-sanity.json"
 E-Invoke 'Cancel smart playlist editing'
}
