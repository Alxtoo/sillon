# P11.5d native scenario, dot-sourced by slice.ps1. UIA plus window messages to our own HWND only.
# No playback, no service calls, no desktop input. ASCII only (no BOM needed).
if(-not $Fixture){throw 'P11.5d requires offline fixture'}
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$script:d=@{}
function D-All { [System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) }
function D-Dump([string]$tag) {
 @(D-All|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;offscreen=$_.Current.IsOffscreen;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})|ConvertTo-Json -Depth 4|Set-Content "$profile\$tag-uia.json"
}
function D-Find([string]$name,[switch]$Action) {
 $root=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 $nodes=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
 foreach($node in $nodes){
  if(-not $Action){return $node}
  foreach($pattern in $node.GetSupportedPatterns()){if($pattern.ProgrammaticName -match 'InvokePattern|TogglePattern'){return $node}}
 }
 return $null
}
function D-Node([string]$name,[switch]$Action,[int]$Seconds=8) {
 $until=[DateTime]::UtcNow.AddSeconds($Seconds)
 do { $node=D-Find $name -Action:$Action; if($node){return $node}; Start-Sleep -Milliseconds 80 } while([DateTime]::UtcNow -lt $until)
 D-Dump 'p115d-missing'; Capture 'p115d-missing'; throw "Missing P11.5d node: $name"
}
function D-Gone([string]$name,[int]$Seconds=8) {
 $until=[DateTime]::UtcNow.AddSeconds($Seconds)
 do { if(-not (D-Find $name)){return}; Start-Sleep -Milliseconds 80 } while([DateTime]::UtcNow -lt $until)
 D-Dump 'p115d-stale'; Capture 'p115d-stale'; throw "P11.5d node should be gone: $name"
}
function D-Invoke([string]$name) {
 # GPUI acts on painted elements, and focusing a control near an edge scrolls the settings
 # panel (reveal) under the pending click, so the control is first brought well inside.
 D-Reveal $name -Action
 $node=D-Node $name -Action;$pattern=$null
 if($node.Current.IsOffscreen){throw "P11.5d control stays offscreen: $name"}
 if(-not $node.Current.IsEnabled){throw "Disabled P11.5d control: $name"}
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 Start-Sleep -Milliseconds 250
}
function D-On([string]$name,[bool]$expected,[int]$Seconds=5) {
 $until=[DateTime]::UtcNow.AddSeconds($Seconds)
 do {
  $node=D-Node $name -Action
  $actual=$node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq [System.Windows.Automation.ToggleState]::On
  if($actual -eq $expected){return}; Start-Sleep -Milliseconds 80
 } while([DateTime]::UtcNow -lt $until)
 D-Dump 'p115d-toggle';Capture 'p115d-toggle';throw "Unexpected toggle $name = $actual"
}
function D-Reveal([string]$name,[switch]$Action) {
 $last=$null
 for($i=0;$i -lt 80;$i++){
  $node=D-Node $name -Action:$Action
  $r=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
  $box=$node.Current.BoundingRectangle
  $painted=-not $node.Current.IsOffscreen
  # Settled when painted and clear of the header (top) and player bar (bottom) bands.
  if($painted -and $box.Top -ge $r.top+200 -and $box.Bottom -le $r.bottom-200){return}
  # The rail and category list never scroll; a painted control that stopped moving is at a scroll end.
  if($painted -and ($box.Left -lt $r.left+290 -or $box.Top -eq $last)){return}
  $last=$box.Top
  $delta=if($box.Top -lt $r.top+200){120}else{-120}
  $point=[IntPtr]((($r.top+350) -shl 16) -bor (($r.right-150) -band 65535))
  [void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr]($delta -shl 16),$point);Start-Sleep -Milliseconds 100
 }
}
# A key message to our own window; the capture panel reads it like a pressed key.
# GPUI handles key-down in its message pump, so the pair is queued, not sent.
function D-Key([int]$vk) {
 if([SliceWindow]::Find($p.Id) -ne $hwnd){throw 'Key target is not the owned window'}
 if(-not [SliceWindow]::PostMessage($hwnd,0x100,[IntPtr]$vk,[IntPtr]1)){throw 'Owned key-down could not be queued'}
 if(-not [SliceWindow]::PostMessage($hwnd,0x101,[IntPtr]$vk,[IntPtr]::new(0xC0000001))){throw 'Owned key-up could not be queued'}
 Start-Sleep -Milliseconds 300
}
# True when nobody holds the chord system-wide (we register and release it ourselves).
function D-ChordFree([int]$vk) {
 if([SliceWindow]::RegisterHotKey([IntPtr]0,177,0x4007,[uint32]$vk)){[void][SliceWindow]::UnregisterHotKey([IntPtr]0,177);return $true}
 return $false
}
function D-Log { (Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n" }
function D-Config { Start-Sleep -Milliseconds 1200; Get-Content "$profile\config\config.toml" -Raw }
$F6=0x75;$F8=0x77;$F9=0x78;$ESC=0x1B
$master="Allow global shortcuts (work when the app isn't focused)"

# ---- Shortcuts: names, roles and states -------------------------------------------------
D-Invoke 'Settings';D-Invoke 'Shortcuts'
foreach($name in @('Next: Control+Right','Previous: Control+Left','Open Now Playing: Unbound','Toggle mini player: Control+Alt+Shift+F9','Global shortcuts require two modifiers: Control, Alt or Shift.','Playback','Navigation','Window')){$null=D-Node $name}
foreach($name in @('Change Next','Clear Next','Reset Next','Reset all to defaults')){
 $pattern=$null;if(-not (D-Node $name -Action).TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){throw "No Invoke: $name"}
}
D-On $master $false;D-On 'Global Next' $false;D-On 'Global Toggle mini player' $false
if(D-Find 'Global Go to Home'){throw 'Ineligible action exposes a Global control'}
D-Dump 'shortcuts';Capture 'shortcuts'

# ---- Rebind through the capture panel ---------------------------------------------------
D-Invoke 'Change Next'
$null=D-Node 'Press a shortcut for Next'
D-Key $F6
$null=D-Node 'Next: F6';D-Gone 'Press a shortcut for Next'
if((D-Config) -notmatch '(?m)^next = "F6"'){throw 'Rebind not persisted'}
# Conflict, then Cancel changes nothing.
D-Invoke 'Change Previous';$null=D-Node 'Press a shortcut for Previous'
D-Key $F6
$null=D-Node 'Already used by Next';$null=D-Node 'Replace Previous' -Action
D-Reveal 'Replace Previous';Capture 'shortcut-conflict';D-Dump 'shortcut-conflict'
D-Invoke 'Cancel'
D-Gone 'Press a shortcut for Previous';$null=D-Node 'Previous: Control+Left';$null=D-Node 'Next: F6'
# Conflict, then Replace takes the chord and unbinds the other action.
D-Invoke 'Change Previous';D-Key $F6;D-Invoke 'Replace Previous'
$null=D-Node 'Previous: F6';$null=D-Node 'Next: Unbound';D-Gone 'Press a shortcut for Previous'
# Escape cancels without assigning.
D-Invoke 'Change Next';$null=D-Node 'Press a shortcut for Next';D-Key $ESC
D-Gone 'Press a shortcut for Next';$null=D-Node 'Next: Unbound'
# Clear and Reset.
D-Invoke 'Clear Previous';$null=D-Node 'Previous: Unbound'
D-Invoke 'Reset Next';$null=D-Node 'Next: Control+Right'
$config=D-Config
if($config -notmatch '(?m)^previous = ""' -or $config -notmatch '(?m)^next = "Ctrl\+Right"'){throw 'Clear/Reset not persisted'}
$script:d.rebind=$true

# ---- Global shortcuts: obscure chords only ----------------------------------------------
if(-not (D-ChordFree $F9) -or -not (D-ChordFree $F8)){throw 'Obscure test chord already in use on this desktop; not registering'}
D-Invoke $master;D-On $master $true
D-Invoke 'Global Toggle mini player';D-On 'Global Toggle mini player' $true
Start-Sleep -Milliseconds 400
if((D-Log) -notmatch 'GPUI global shortcut registered action=Mini'){throw 'Global Mini registration not logged'}
if(D-ChordFree $F9){throw 'Ctrl+Alt+Shift+F9 is not held by the app after enabling Global'}
# One modifier is not eligible; the row says so and nothing is registered for it.
D-Invoke 'Global Next';D-On 'Global Next' $true;$null=D-Node 'Global requires at least two modifiers'
D-Invoke 'Global Next';D-On 'Global Next' $false;D-Gone 'Global requires at least two modifiers'
# Registration failure: this harness holds Ctrl+Alt+Shift+F8 itself, then releases it.
if(-not [SliceWindow]::RegisterHotKey([IntPtr]0,178,0x4007,[uint32]$F8)){throw 'Cannot hold own collision chord'}
try {
 D-Invoke 'Global Mute toggle';D-On 'Global Mute toggle' $true
 $null=D-Node 'In use by another app'
 D-Reveal 'In use by another app';Capture 'shortcut-global-failure'
 D-Invoke 'Global Mute toggle';D-On 'Global Mute toggle' $false;D-Gone 'In use by another app'
} finally { [void][SliceWindow]::UnregisterHotKey([IntPtr]0,178) }
$script:d.global=$true

# ---- Audio Studio: no gain increase, equalizer stays disabled ---------------------------
D-Invoke 'Audio Studio'
$null=D-Node 'Reset to Flat' -Action
D-On 'Prevent clipping' $true;D-Invoke 'Prevent clipping';D-On 'Prevent clipping' $false
D-Invoke 'Reset to Flat'
if(@(D-All|Where-Object{$_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Window -and $_.Current.Name -like 'Reset*'}).Count -or (D-Find 'Reset equalizer')){throw 'Reset must not ask for confirmation'}
D-Invoke ('Save as'+[char]0x2026)
$edit=D-Node 'Equalizer preset name'
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('')
D-Invoke 'Save as';$null=D-Node 'Use a name of 1-40 characters, without control characters.'.Replace('1-40',"1$([char]0x2013)40")
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('P115d preset')
D-Invoke 'Save as';$null=D-Node 'P115d preset' -Action;$null=D-Node 'Delete preset' -Action
if(D-Find 'Confirm delete preset'){throw 'Delete confirmation shown before Delete'}
D-Invoke 'Delete preset';$null=D-Node 'Confirm delete preset' -Action
D-Reveal 'Confirm delete preset';Capture 'studio-delete-confirm';D-Dump 'studio'
D-Invoke 'Cancel';D-Gone 'Confirm delete preset';$null=D-Node 'P115d preset' -Action
$config=D-Config
if($config -notmatch 'name = "P115d preset"' -or $config -notmatch 'prevent_clipping = false' -or $config -notmatch '(?m)^enabled = false'){throw 'Studio state not persisted'}
$script:d.studio=$true

# ---- Extensions: synthetic local fakes written under this profile only ------------------
D-Invoke 'Extensions'
$null=D-Node 'No extensions found. Copy an extension folder into the extensions folder, then rescan.'
Seed-P115dExtensions
D-Invoke 'Rescan'
$null=D-Node 'Enable P115d fake 1' -Action;$null=D-Node 'Only enable extensions you trust.';$null=D-Node 'Local synthetic extension'
D-Dump 'extensions'
$broken=@(D-All|Where-Object{$_.Current.Name -like 'Enable*' -and $_.Current.Name -match '(?i)broken'})
# The seeded broken manifest must be listed as exactly one row whose toggle is disabled.
if($broken.Count -ne 1){throw "Invalid manifest row missing or duplicated ($($broken.Count))"}
if($broken[0].Current.IsEnabled){throw 'Invalid manifest can be enabled'}
$script:d.invalid_row_listed=$true;$script:d.invalid_row_disabled=$true
# Cancelled consent starts nothing.
D-Invoke 'Enable P115d fake 1';$null=D-Node 'Confirm enable' -Action
$disclosure=@(D-All|ForEach-Object{$_.Current.Name}|Where-Object{$_ -like 'Extensions are separate programs*'})
if($disclosure.Count -ne 1 -or -not $disclosure[0].Contains("see what's playing") -or -not $disclosure[0].Contains('read the queue')){throw 'Incomplete consent disclosure'}
D-Reveal 'Confirm enable';Capture 'extension-consent'
D-Invoke 'Cancel extension enable';D-Gone 'Confirm enable';D-On 'Enable P115d fake 1' $false
Start-Sleep -Milliseconds 500
if(Test-Path "$profile\config\extensions\p115d-fake\started.txt"){throw 'Cancelled consent started the extension'}
# Confirmed consent starts it.
D-Invoke 'Enable P115d fake 1';D-Invoke 'Confirm enable';D-Gone 'Confirm enable'
$until=[DateTime]::UtcNow.AddSeconds(8)
while(-not (Test-Path "$profile\config\extensions\p115d-fake\started.txt") -and [DateTime]::UtcNow -lt $until){Start-Sleep -Milliseconds 80}
if(-not (Test-Path "$profile\config\extensions\p115d-fake\started.txt")){throw 'Confirmed extension never initialized'}
$null=D-Node 'Running';D-On 'Enable P115d fake 1' $true;Capture 'extension-running'
D-Invoke 'Rescan';$null=D-Node 'Enable P115d fake 1' -Action
D-Invoke 'Enable P115d fake 1';D-On 'Enable P115d fake 1' $false;D-Gone 'Running'
$script:d.extensions=$true

# ---- Relaunch: persistence and clean unregistration -------------------------------------
Start-Sleep -Milliseconds 1200
Remember-Descendants
Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'First P11.5d run did not exit cleanly'}
if((D-Log) -notmatch 'GPUI global shortcuts unregistered'){throw 'Unregistration at exit not logged'}
if(-not (D-ChordFree $F9) -or -not (D-ChordFree $F8)){throw 'A test chord is still registered after exit'}
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch.stdout" -RedirectStandardError "$profile/relaunch.stderr";$null=$p.Handle;$started=$p.StartTime
$hwnd=[IntPtr]::Zero
for($i=0;$i -lt 200;$i++){$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};if($p.HasExited){throw 'Relaunch exited'};Start-Sleep -Milliseconds 50}
if($hwnd -eq [IntPtr]::Zero){throw 'Relaunch window missing'}
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Seconds 3
D-Invoke 'Settings';D-Invoke 'Shortcuts'
foreach($name in @('Next: Control+Right','Previous: Unbound','Toggle mini player: Control+Alt+Shift+F9')){$null=D-Node $name}
D-On $master $true;D-On 'Global Toggle mini player' $true;D-On 'Global Mute toggle' $false
if(D-ChordFree $F9){throw 'Saved global Mini was not registered again after relaunch'}
Capture 'relaunch-shortcuts'
# Reset all: armed, cancelled, then confirmed. It also releases the global registration.
D-Invoke 'Reset all to defaults';$null=D-Node 'Confirm reset all shortcuts' -Action;D-Invoke 'Cancel reset'
D-Gone 'Confirm reset all shortcuts';$null=D-Node 'Previous: Unbound'
D-Invoke 'Reset all to defaults';D-Invoke 'Confirm reset all shortcuts'
$null=D-Node 'Previous: Control+Left';$null=D-Node 'Toggle mini player: Control+Shift+M';D-On $master $false
Start-Sleep -Milliseconds 400
if(-not (D-ChordFree $F9)){throw 'Reset all left the global chord registered'}
D-Invoke 'Audio Studio'
$null=D-Node 'P115d preset' -Action;D-On 'Prevent clipping' $false;D-On 'Equalizer' $false
D-Invoke 'P115d preset';D-Invoke 'Delete preset';D-Invoke 'Confirm delete preset'
D-Gone 'Confirm delete preset';D-Gone 'P115d preset'
D-Invoke 'Extensions';$null=D-Node 'Enable P115d fake 1' -Action;D-On 'Enable P115d fake 1' $false
$config=D-Config
if($config -match 'P115d preset' -or $config -match 'global_enabled = true'){throw 'Post-relaunch edits not persisted'}
Remember-Descendants
$volume=[double]([regex]::Match($config,'(?m)^volume = ([0-9.]+)').Groups[1].Value)
if($volume -gt 5){throw "Unsafe synthetic volume $volume"}
$script:d.relaunch=$true;$script:d.unregistered_at_exit=$true;$script:d.volume=$volume;$script:d.playback=$false
$script:d|ConvertTo-Json|Set-Content "$profile\p115d-result.json"
if($ResourceSanity){
 # Advisory only: idle CPU and presents on the Shortcuts page (the largest new surface).
 D-Invoke 'Shortcuts';$null=D-Node 'Change Next' -Action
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
