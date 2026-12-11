# Dot-sourced via slice.ps1's functions; all handles below belong to its exact child.
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$mainHwnd=$hwnd
$logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
$match=[regex]::Match($logs,'hwnd=(\d+) GPUI tray ready')
# tracing places fields after the message.
if(-not $match.Success){$match=[regex]::Match($logs,'GPUI tray ready.*hwnd=(\d+)')}
if(-not $match.Success){throw 'No owned tray window receipt'}
$native=[IntPtr]::new([long]$match.Groups[1].Value)
$owner=0;[void][SliceWindow]::GetWindowThreadProcessId($native,[ref]$owner);if($owner -ne $p.Id){throw 'Native message target ownership mismatch'}
[void][SliceWindow]::ShowWindow($mainHwnd,0)
[void][SliceWindow]::PostMessage($native,0x111,[IntPtr]1,[IntPtr]0)
Start-Sleep -Milliseconds 300
if(-not [SliceWindow]::IsWindowVisible($mainHwnd)){throw 'Tray reveal failed'}
Capture 'tray-revealed'
# Hiding/revealing can replace the native accessibility provider. Reacquire our HWND.
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($mainHwnd)
if($TrayQuit){
 if($HotkeyCollision -and $logs -notmatch 'registered=false'){throw 'Hotkey collision not observed'}
 [void][SliceWindow]::PostMessage($native,0x111,[IntPtr]2,[IntPtr]0)
 if(-not $p.WaitForExit(10000)){throw 'Tray quit failed'}
 @{tray_reveal=$true;tray_quit=$true;registration_failure=$HotkeyCollision.IsPresent;exit=$p.ExitCode}|ConvertTo-Json|Set-Content "$profile\tray-result.json"
 return
}
# Mini is saved as a real global registration (ALL index 20 => native id 120).
[void][SliceWindow]::PostMessage($native,0x312,[IntPtr]120,[IntPtr]0)
Start-Sleep -Milliseconds 500
$shortcutLog=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "\n"
if([regex]::Matches($shortcutLog,'GPUI hotkey command accepted action=Mini').Count -ne 1){throw 'Saved global Mini must dispatch exactly once'}
$mini=[SliceWindow]::Mini($p.Id);if($mini -eq [IntPtr]::Zero){throw 'Mini absent'}
Click-Slider 'Volume' 0.01
Assert-SafeVolume
$playWatch=[Diagnostics.Stopwatch]::StartNew()
Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album';Start-Sleep -Milliseconds 500
Assert-SafeVolume
& powershell.exe -NoProfile -File "$PSScriptRoot/smtc.ps1" -OutputPath "$profile\smtc-playing.json" -ExpectedAppId "YtmRevamped.Gpui.$($p.Id)" -Action Pause
if($LASTEXITCODE -ne 0){throw 'SMTC probe failed'}
Start-Sleep -Milliseconds 200
$session=Get-Content "$profile\smtc-playing.json" -Raw|ConvertFrom-Json
if($session.title -ne 'Fixture track 0' -or $session.artist -ne 'Synthetic silence' -or $session.status -ne 'Playing'){throw 'SMTC metadata mismatch'}
$miniUi=[System.Windows.Automation.AutomationElement]::FromHandle($mini)
function Names($root){@($root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{$_.Current.Name})}
@{main=(Names $ui);mini=(Names $miniUi)}|ConvertTo-Json -Depth 4|Set-Content "$profile\paired-uia.json"
Capture 'main-paused';$hwnd=$mini;Capture 'mini-paused';$hwnd=$mainHwnd
if((Names $ui) -notcontains 'Play'  -or (Names $miniUi) -notcontains 'Play'){throw 'Main/mini pause mismatch'}
Capture 'main-paused';$hwnd=$mini;Capture 'mini-paused';$hwnd=$mainHwnd
Assert-SafeVolume
[void][SliceWindow]::ShowWindow($mainHwnd,6)
Start-Sleep -Milliseconds 300
function Frame-Log { (Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n" }
$beforeMixed=Frame-Log
# The optional legacy F24 registration can be owned by another app. Resume through
# the exact owned mini's UIA control; the saved Mini hotkey was checked above.
$miniPlay=$miniUi.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Play')))
if(-not $miniPlay){throw 'Missing owned mini Play control'}
$miniPlay.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Start-Sleep -Seconds 2
if(-not [SliceWindow]::IsIconic($mainHwnd)){throw 'Main not minimized'}
if((Names $miniUi) -notcontains 'Pause'){throw 'Visible mini did not update while main minimized'}
$duringMixed=Frame-Log
$deltaMixed=$duringMixed.Substring($beforeMixed.Length)
if($deltaMixed -match '(?m) DEBUG ytm_revamped_gpui: present outcome'){throw 'Main drew while minimized'}
$miniPresents=[regex]::Matches($deltaMixed,'mini present outcome outcome=Presented').Count
$positionTicks=[regex]::Matches($deltaMixed,'GPUI position applied').Count
if($miniPresents -eq 0 -or $positionTicks -eq 0){throw 'Mini animation or playback ticks stopped'}
$restoreWatch=[Diagnostics.Stopwatch]::StartNew()
[void][SliceWindow]::ShowWindow($mainHwnd,4)
$firstRestore=$null
for($i=0;$i -lt 100;$i++){
 $restoreLog=(Frame-Log).Substring($duringMixed.Length)
 $firstRestore=[regex]::Match($restoreLog,'(?m)ytm_revamped_gpui: present outcome outcome=(\w+)')
 if($firstRestore.Success){break};Start-Sleep -Milliseconds 20
}
$restoreMs=$restoreWatch.Elapsed.TotalMilliseconds
if(-not $firstRestore.Success -or $firstRestore.Groups[1].Value -ne 'Presented'){throw 'First restored frame not Presented'}
if((Names $ui) -notcontains 'Pause'){throw 'Restored main has stale playback state'}
$seek=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Seek position')))
$seekValue=$seek.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
if($seekValue -le 0){throw 'Restored position is stale'}
$frame=[regex]::Match($restoreLog,'GPUI frame state position=([0-9.]+) playing=(\w+) volume=([0-9.]+)')
$latestPosition=[regex]::Matches($deltaMixed,'GPUI position applied; no seek position=([0-9.]+)')
if(-not $frame.Success -or $frame.Groups[2].Value -ne 'true' -or [double]$frame.Groups[1].Value -lt [double]$latestPosition[$latestPosition.Count-1].Groups[1].Value -or $frame.Index -gt $firstRestore.Index){throw 'First restored frame has stale model state'}
Capture 'restored-playing'
@{main_minimized_no_presents=$true;mini_presents=$miniPresents;position_ticks=$positionTicks;first_restore=$firstRestore.Groups[1].Value;restore_observed_ms=$restoreMs;restored_seek_percent=$seekValue;restored_playing=$true;first_frame_position=[double]$frame.Groups[1].Value;last_minimized_position=[double]$latestPosition[$latestPosition.Count-1].Groups[1].Value}|ConvertTo-Json|Set-Content "$profile\minimized-restore.json"
Invoke-Name 'Pause'
$playSeconds=$playWatch.Elapsed.TotalSeconds
if($playSeconds -gt 15){throw 'Playback run exceeded time bound'}
Close-OwnedWindow $p $mini;Start-Sleep -Milliseconds 250
Invoke-ShellQueue $hwnd;Capture 'main-after-mini-close'
Add-Type -AssemblyName System.Windows.Forms
$dpi=@()
foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
 [void][SliceWindow]::SetWindowPos($mainHwnd,[IntPtr]0,($screen.WorkingArea.X+50),($screen.WorkingArea.Y+50),960,680,0x14)
 Start-Sleep -Milliseconds 400
 $dpi+=@{monitor=$screen.DeviceName;dpi=[SliceWindow]::GetDpiForWindow($mainHwnd);per_monitor_v2=[SliceWindow]::AreDpiAwarenessContextsEqual([SliceWindow]::GetWindowDpiAwarenessContext($mainHwnd),[IntPtr]::new(-4))}
 Capture "dpi-$($dpi.Count)"
}
$dpi|ConvertTo-Json|Set-Content "$profile\dpi.json"
# This offline phase must not open the real sign-in website.
if($Fixture){
 @{tray_reveal=$true;hotkey=$true;smtc=$session;mini_shared=$true;mini_close=$true;dpi=$dpi;signin_cancel='not run: offline-only phase';playback_wall_seconds=$playSeconds}|ConvertTo-Json -Depth 5|Set-Content "$profile\platform-result.json"
 return
}
# Start the existing helper without signing in. Record only our descendant identities.
Invoke-Name 'Sign in'
$child=$null
for($i=0;$i -lt 100;$i++){
 $child=Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)"|Where-Object {$_.Name -eq 'ytm-revamped-sign-in.exe' -and $_.CreationDate -ge $started}|Select-Object -First 1
 if($child){break};Start-Sleep -Milliseconds 100
}
if(-not $child){throw 'Sign-in child absent'}
$signHwnd=[IntPtr]::Zero
for($i=0;$i -lt 100;$i++){$signHwnd=[SliceWindow]::Titled($child.ProcessId,'');if($signHwnd -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100}
if($signHwnd -eq [IntPtr]::Zero){throw 'Sign-in child has no visible window'}
$child|Select-Object ProcessId,ParentProcessId,CreationDate,ExecutablePath|ConvertTo-Json|Set-Content "$profile\signin-child.json"
$hwnd=$signHwnd;Capture 'signin';$hwnd=$mainHwnd
Remember-Descendants
# The Tao helper is not Zed::Window; close through its UIA pattern.
$signUi=[System.Windows.Automation.AutomationElement]::FromHandle($signHwnd)
$signUi.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
Start-Sleep -Seconds 2
if(Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue){throw 'Cancelled helper still alive'}
Capture 'signin-cancelled'
Invoke-Name 'Sign in';Start-Sleep -Seconds 2
Remember-Descendants
Invoke-ShellPlaybackOption $p $hwnd 'Open mini player';Start-Sleep -Milliseconds 200
@{tray_reveal=$true;hotkey=$true;smtc=$session;mini_shared=$true;mini_close=$true;dpi=$dpi;signin_cancel=$true;playback_wall_seconds=$playSeconds}|ConvertTo-Json -Depth 5|Set-Content "$profile\platform-result.json"
# Harness finally closes the main window while mini and the second helper are alive.
