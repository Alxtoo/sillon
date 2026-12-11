# Uses slice.ps1's exact child, UIA, log checks and descendant cleanup. No playback.
function Close-Zed([IntPtr]$target) {
 $owner=0;[void][SliceWindow]::GetWindowThreadProcessId($target,[ref]$owner)
 $class=New-Object Text.StringBuilder 256
 [void][SliceWindow]::GetClassName($target,$class,256)
 if($owner -ne $p.Id -or $class.ToString() -ne 'Zed::Window' -or -not [SliceWindow]::IsWindowVisible($target)){throw 'Close target must be an owned visible Zed::Window'}
 Close-OwnedWindow $p $target
}
Invoke-ShellPlaybackOption $p $hwnd 'Open mini player'
$mini=[IntPtr]::Zero
for($i=0;$i -lt 100;$i++){
 $mini=[SliceWindow]::Mini($p.Id)
 if($mini -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 50
}
if($mini -eq [IntPtr]::Zero){throw 'Mini absent'}
Start-Sleep -Milliseconds 300
Capture 'main-with-mini'
Remember-Descendants
# Closing the mini is the app close (Slint parity, mini.rs on_window_should_close). The seed has
# tray = true and close_to_tray = false, so both orders end in an orderly process exit.
if($TeardownOrder -eq 'mini-main'){
 Close-Zed $mini
}else{
 $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 $receipt=[regex]::Match($logs,'GPUI tray ready.*hwnd=(\d+)')
 if(-not $receipt.Success){throw 'No owned tray receipt'}
 $native=[IntPtr]::new([long]$receipt.Groups[1].Value)
 $owner=0;[void][SliceWindow]::GetWindowThreadProcessId($native,[ref]$owner)
 if($owner -ne $p.Id){throw 'Tray ownership mismatch'}
 # Tray menu id 6 is Quit (native.rs menu_action), as in tray-quit.ps1.
 if(-not [SliceWindow]::PostMessage($native,0x111,[IntPtr]6,[IntPtr]0)){throw 'Tray quit failed'}
}
if(-not $p.WaitForExit(15000)){throw 'Multi-window teardown timed out'}
$logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
if($logs -notmatch 'GPU startup marker settled on orderly exit'){throw 'No orderly-exit receipt'}
if(Test-Path -LiteralPath "$profile\data\gpu_starting"){throw 'Startup marker survived orderly exit'}
# slice.ps1 finally must also pass exit, complete descendant and lifecycle-log assertions.
@{order=$TeardownOrder;pid=$p.Id;main=$hwnd.ToInt64();mini=$mini.ToInt64();exit=$p.ExitCode;playback=$false}|ConvertTo-Json|Set-Content "$profile\teardown-result.json"
