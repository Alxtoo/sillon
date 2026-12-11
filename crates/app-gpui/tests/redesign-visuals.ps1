param([Parameter(Mandatory)][string]$Package,[Parameter(Mandatory)][string]$Evidence,[int]$Width=1440,[int]$Height=900,[string]$HistorySeed='',[switch]$SignedOut)
# Redesign r2 window captures on a fixture profile (offline, dead proxy). UIA Invoke only and
# PrintWindow captures; no synthetic desktop input. One capture set per monitor DPI found.
# The row menu is opened the keyboard way: UIA Invoke on a row (plays it, selects it and focuses the
# list), then the Menu key posted to this
# fixture window only (PostMessage, never SendInput). -SignedOut captures the signed-out title bar.
# $Package holds ytm-revamped-gpui.exe, node.exe, libmpv-2.dll and bridge.mjs (tests/fixture-bridge.mjs).
# The profile starts signed in with an invented, locally encrypted session (as slice.ps1 does).
# $HistorySeed optionally names history_seed.exe (crates/app-gpui/examples): 40 synthetic plays for
# Stats. That seed only writes under $env:SILLON_NATIVE_ROOT\p11.5e\profiles, so $Evidence must be there.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms,System.Drawing,UIAutomationClient,UIAutomationTypes
$Evidence=[IO.Path]::GetFullPath($Evidence)
if(Test-Path $Evidence){throw 'Use a fresh evidence directory'}
$profile=Join-Path $Evidence 'profile'
New-Item -ItemType Directory "$profile\config","$profile\data","$profile\tmp" -Force|Out-Null
"volume = 30.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false"|Set-Content "$profile\config\config.toml"
Add-Type -AssemblyName System.Security
$cookie=@{name='SAPISID';value='synthetic-p113-r2';domain='youtube.com';include_subdomains=$true;path='/';expires=$null;secure=$true;http_only=$true}
$json=@{version=1;session_id=113;cookies=@($cookie)}|ConvertTo-Json -Depth 4 -Compress
$cipher=[Security.Cryptography.ProtectedData]::Protect([Text.Encoding]::UTF8.GetBytes($json),[Text.Encoding]::UTF8.GetBytes('ytm-revamped/session/v1'),[Security.Cryptography.DataProtectionScope]::CurrentUser)
if(-not $SignedOut){[IO.File]::WriteAllBytes("$profile\config\session.bin",$cipher)}
if($HistorySeed){
 "volume = 30.0`nlistening_history = true`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false"|Set-Content "$profile\config\config.toml"
 $env:YTM_FIXTURE_HISTORY='1'
 & $HistorySeed $profile ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds()-60)
 if($LASTEXITCODE -ne 0){throw 'History seed failed'}
}
. "$PSScriptRoot/windows.ps1"
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$env:TEMP="$profile\tmp";$env:TMP=$env:TEMP
$env:HTTP_PROXY='http://127.0.0.1:1';$env:HTTPS_PROXY=$env:HTTP_PROXY;$env:ALL_PROXY=$env:HTTP_PROXY
$env:NO_PROXY='127.0.0.1,localhost,::1';$env:NODE_USE_ENV_PROXY='1';$env:P112_PROFILE=$profile
$env:YTM_LOG='info'
$exe=Join-Path $Package 'ytm-revamped-gpui.exe'
$p=Start-Process $exe -ArgumentList @('--profile',('"'+$profile+'"')) -WorkingDirectory $Evidence -PassThru -RedirectStandardOutput "$Evidence\stdout.log" -RedirectStandardError "$Evidence\stderr.log";$null=$p.Handle
function Nodes($h){[Windows.Automation.AutomationElement]::FromHandle($h).FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)}
function Invoke-Named($h,[string]$name){
 $deadline=[DateTime]::UtcNow.AddSeconds(10)
 do{
  foreach($node in (Nodes $h)){if($node.Current.Name -like $name -and $node.Current.IsEnabled){$pattern=$null
   if($node.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke();Start-Sleep -Milliseconds 700;return}
   if($node.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select();Start-Sleep -Milliseconds 700;return}
   if($node.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle();Start-Sleep -Milliseconds 700;return}
   if($node.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)){
    if($pattern.Current.ExpandCollapseState -eq [Windows.Automation.ExpandCollapseState]::Expanded){$pattern.Collapse()}else{$pattern.Expand()}
    Start-Sleep -Milliseconds 700;return}}}
  Start-Sleep -Milliseconds 150
 }while([DateTime]::UtcNow -lt $deadline)
 @(Nodes $h|ForEach-Object{$_.Current.Name})|ConvertTo-Json|Set-Content "$Evidence\missing-uia.json"
 throw "Missing $name"
}
function Send-Key($h,[int]$vk){[void][SliceWindow]::PostMessage($h,0x0100,[IntPtr]$vk,[IntPtr]::Zero);[void][SliceWindow]::PostMessage($h,0x0101,[IntPtr]$vk,[IntPtr]::Zero);Start-Sleep -Milliseconds 700}
function Open-RowMenu($h,[string]$name){
 $node=@(Nodes $h|Where-Object{$_.Current.Name -like $name})|Select-Object -First 1
 if(-not $node){throw "Missing row $name"}
 $node.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 800;Send-Key $h 0x5D
}
function Capture($h,[string]$name){
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r)
 $b=[Drawing.Bitmap]::new(($r.right-$r.left),($r.bottom-$r.top));$g=[Drawing.Graphics]::FromImage($b);$dc=$g.GetHdc()
 try{[void][SliceWindow]::PrintWindow($h,$dc,2)}finally{$g.ReleaseHdc($dc);$g.Dispose()}
 $b.Save("$Evidence\$name.png");$b.Dispose()
}
$shots=@()
try{
 $h=[IntPtr]::Zero;$watch=[Diagnostics.Stopwatch]::StartNew()
 while($h -eq [IntPtr]::Zero){if($p.HasExited -or $watch.Elapsed.TotalSeconds -gt 30){throw 'Window startup failed'};$h=[SliceWindow]::Find($p.Id);Start-Sleep -Milliseconds 50}
 Start-Sleep -Seconds 3
 $done=@{}
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,($screen.WorkingArea.X+40),($screen.WorkingArea.Y+40),800,600,0x14)
  Start-Sleep -Milliseconds 600
  $dpi=[SliceWindow]::GetDpiForWindow($h)
  if($done[$dpi]){continue};$done[$dpi]=$true
  $scale=[int]($dpi*100/96)
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,($screen.WorkingArea.X+40),($screen.WorkingArea.Y+40),[int]($Width*$dpi/96),[int]($Height*$dpi/96),0x14)
  Start-Sleep -Seconds 2
  Invoke-Named $h 'Home';Start-Sleep -Seconds 2;Capture $h "home-$scale";$shots+="home-$scale.png"
  if($SignedOut){continue}
  Invoke-Named $h 'Account';Capture $h "account-menu-$scale";$shots+="account-menu-$scale.png"
  Invoke-Named $h 'Account settings';Start-Sleep -Seconds 1;Capture $h "settings-account-$scale";$shots+="settings-account-$scale.png"
  Invoke-Named $h 'Playback & Audio';Capture $h "settings-playback-$scale";$shots+="settings-playback-$scale.png"
  Invoke-Named $h 'Library';Start-Sleep -Seconds 1
  Invoke-Named $h 'Fixture playlist*';Start-Sleep -Seconds 3;Capture $h "playlist-$scale";$shots+="playlist-$scale.png"
  Open-RowMenu $h 'Fixture track 3 *';Capture $h "row-menu-$scale";$shots+="row-menu-$scale.png";Send-Key $h 0x1B
  Invoke-Named $h 'Playback options';Capture $h "now-playing-options-$scale";$shots+="now-playing-options-$scale.png"
  Invoke-Named $h 'Playback options'
  Invoke-Named $h 'Stats';Start-Sleep -Seconds 2;Capture $h "stats-$scale";$shots+="stats-$scale.png"
  Invoke-Named $h 'Stats period: All time';Start-Sleep -Seconds 2;Capture $h "stats-all-time-$scale";$shots+="stats-all-time-$scale.png"
  # Resize borders: WM_NCHITTEST with screen points just inside each frame edge (no input sent).
  $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r);$mid=[int](($r.left+$r.right)/2);$midY=[int](($r.top+$r.bottom)/2)
  $hits=[ordered]@{}
  foreach($edge in @(@('top',$mid,($r.top+2)),@('left',($r.left+2),$midY),@('right',($r.right-3),$midY),@('bottom',$mid,($r.bottom-3)))){
   $l=[IntPtr](([int64]($edge[2] -band 0xFFFF) -shl 16) -bor ([int64]$edge[1] -band 0xFFFF))
   $hits[$edge[0]]=[int64][SliceWindow]::SendMessage($h,0x0084,[IntPtr]::Zero,$l)
  }
  # Caption buttons: a window-local WM_MOUSEMOVE to one button, then WM_NCHITTEST at every button.
  # Each answer must name the probed point (8/9/20 = HTMINBUTTON/HTMAXBUTTON/HTCLOSE), not the moved-to one.
  $centers=[ordered]@{}
  foreach($n in (Nodes $h)){if(@('Minimize','Maximize','Close') -contains $n.Current.Name -and $n.Current.ControlType -eq [Windows.Automation.ControlType]::Button){$b=$n.Current.BoundingRectangle;$centers[$n.Current.Name]=@([int]($b.X+$b.Width/2),[int]($b.Y+$b.Height/2))}}
  foreach($moved in @($centers.Keys)){
   $c=[SliceWindow+Point]::new();$c.x=$centers[$moved][0];$c.y=$centers[$moved][1];[void][SliceWindow]::ScreenToClient($h,[ref]$c)
   [void][SliceWindow]::SendMessage($h,0x0200,[IntPtr]::Zero,[IntPtr](([int64]($c.y -band 0xFFFF) -shl 16) -bor ([int64]$c.x -band 0xFFFF)))
   foreach($probe in @($centers.Keys)){
    $l=[IntPtr](([int64]($centers[$probe][1] -band 0xFFFF) -shl 16) -bor ([int64]$centers[$probe][0] -band 0xFFFF))
    $hits["after-move-$moved-at-$probe"]=[int64][SliceWindow]::SendMessage($h,0x0084,[IntPtr]::Zero,$l)
   }
  }
  $hits|ConvertTo-Json|Set-Content (Join-Path $Evidence "nchittest-$scale.json")
  [void][SliceWindow]::ShowWindow($h,3);Start-Sleep -Seconds 2;Capture $h "maximized-$scale";$shots+="maximized-$scale.png"
  [void][SliceWindow]::ShowWindow($h,9);Start-Sleep -Seconds 1
 }
}finally{
 if(-not $p.HasExited){$h=[SliceWindow]::Find($p.Id);if($h -ne [IntPtr]::Zero){[void][SliceWindow]::PostMessage($h,0x0010,[IntPtr]::Zero,[IntPtr]::Zero)};if(-not $p.WaitForExit(15000)){Stop-Process -Id $p.Id -Force}}
}
$shots|ConvertTo-Json|Set-Content "$Evidence\shots.json"
$shots
