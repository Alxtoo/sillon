param([Parameter(Mandatory)][Alias('Package')][string]$ArchivedSlintPackage,[string]$Name='slint-visuals-1')
$ErrorActionPreference='Stop'
$Package=$ArchivedSlintPackage
if(-not (Test-Path -LiteralPath (Join-Path $Package 'ytm-revamped.exe'))){throw 'ArchivedSlintPackage must contain the historical ytm-revamped.exe'}
. "$PSScriptRoot/windows.ps1"
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$root="$env:SILLON_NATIVE_ROOT\p11.5e\profiles\"
$profile=[IO.Path]::GetFullPath((Join-Path $root $Name));if(-not $profile.StartsWith($root) -or (Test-Path $profile)){throw 'Fresh synthetic profile required'}
New-Item -ItemType Directory "$profile\config","$profile\data\cache\img" -Force|Out-Null
"volume = 1.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false" | Set-Content "$profile\config\config.toml"
"`n[appearance]`naccent_source = 'artwork'`nmotion = 'reduced'" | Add-Content "$profile\config\config.toml"
Copy-Item (Join-Path $root 'slice-1\data\cache\img\*.img') "$profile\data\cache\img\"
$env:TEMP=Join-Path $root 'unit-temp';$env:TMP=$env:TEMP
$p=Start-Process (Join-Path $Package 'ytm-revamped.exe') -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\stdout.log" -RedirectStandardError "$profile\stderr.log";$null=$p.Handle;$h=[IntPtr]::Zero
try {
 for($i=0;$i -lt 200;$i++){$h=[SliceWindow]::Titled($p.Id,'YouTube Music');if($h -ne [IntPtr]::Zero){break};if($p.HasExited){throw 'Slint exited early'};Start-Sleep -Milliseconds 50}
 if($h -eq [IntPtr]::Zero){throw 'No own Slint window'}
 [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,1280,900,0x14)
 Start-Sleep -Seconds 4
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 $all=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 @($all|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})|ConvertTo-Json -Depth 5|Set-Content "$profile\uia.json"
 function Find-Name($name){$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))}
 function Invoke-Name($name){
  $node=Find-Name $name;$pattern=$null
  if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
  elseif($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select()}
  else{throw "No supported Invoke/SelectionItem for $name"}
 }
 function Capture($name){
  $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r)
  $b=[Drawing.Bitmap]::new(($r.right-$r.left),($r.bottom-$r.top));$g=[Drawing.Graphics]::FromImage($b);$dc=$g.GetHdc()
  try{[void][SliceWindow]::PrintWindow($h,$dc,2)}finally{$g.ReleaseHdc($dc);$g.Dispose()};$b.Save("$profile\$name.png");$b.Dispose()
  @{file="$name.png";width=$r.right-$r.left;height=$r.bottom-$r.top;dpi=[SliceWindow]::GetDpiForWindow($h)}|ConvertTo-Json -Compress|Add-Content "$profile\captures.jsonl"
 }
 function Safe-Volume { $value=(Find-Name 'Volume').GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value; if(-not ($value -ge 0 -and $value -le 5)){throw "Unsafe Slint volume $value"}; return $value }
 Capture 'home'
 (Find-Name 'Volume').GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue(1)
 Start-Sleep -Milliseconds 150
 $volume=Safe-Volume;$playWatch=[Diagnostics.Stopwatch]::StartNew()
 Invoke-Name 'Fixture track 0';Start-Sleep -Milliseconds 500
 Invoke-Name 'Pause';$seconds=$playWatch.Elapsed.TotalSeconds
 if($seconds -gt 15){throw 'Slint playback time exceeded'}
 foreach($width in @(900,1280)){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,$width,800,0x14)
  Start-Sleep -Milliseconds 400;Capture "slint-$width"
 }
 Add-Type -AssemblyName System.Windows.Forms
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 400;$dpi=[SliceWindow]::GetDpiForWindow($h)
  if($dpi -gt 96){Capture "slint-dpi-$dpi";break}
 }

 [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,1280,900,0x14);Start-Sleep -Milliseconds 500
 Invoke-Name 'Open Now Playing';Start-Sleep -Milliseconds 400
 foreach($width in @(900,1280)){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,$width,900,0x14)
  Start-Sleep -Milliseconds 400;Capture "slint-now-$width"
 }

function Capture-175($surface) {
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 400
  if([SliceWindow]::GetDpiForWindow($h) -eq 168){
   foreach($width in @(900,1280)){
    [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,1800,0x14)
    Start-Sleep -Milliseconds 400; Capture "$surface-175-$width"
   }
   break
  }
 }
 [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 400
 [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 400
}

 Capture-175 'slint-now'
 Invoke-Name 'Close Now Playing';Start-Sleep -Milliseconds 200
 Invoke-Name 'Settings';Start-Sleep -Milliseconds 400
 Invoke-Name 'Audio Studio';Start-Sleep -Milliseconds 400
 $settings=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 @($settings|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})|ConvertTo-Json -Depth 5|Set-Content "$profile\settings-uia.json"
 foreach($width in @(900,1280)){
  [void][SliceWindow]::SetWindowPos($h,[IntPtr]0,50,50,$width,1000,0x14)
  Start-Sleep -Milliseconds 400;Capture "slint-studio-$width"
 }
 Capture-175 'slint-studio'
 @{volume=$volume;playback_wall_seconds=$seconds}|ConvertTo-Json|Set-Content "$profile\visuals-result.json"
}finally{
 if(-not $p.HasExited){Close-OwnedWindow $p $h;if(-not $p.WaitForExit(15000)){$p.Kill();$p.WaitForExit();throw 'Slint close failed'}}
}
