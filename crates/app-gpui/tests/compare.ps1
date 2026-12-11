param([string]$Package="$env:SILLON_NATIVE_ROOT\p11.5e\pkg",[string]$Name='comparison-1',[switch]$NowPlaying,[switch]$Playlist,[switch]$Settings,[switch]$Stats,[ValidateRange(0,11)][int]$SkipSamples=0,[Parameter(Mandatory)][string]$ArchivedSlintPackage)
$ErrorActionPreference='Stop'
if(-not (Test-Path -LiteralPath (Join-Path $ArchivedSlintPackage 'ytm-revamped.exe'))){throw 'ArchivedSlintPackage must contain the historical ytm-revamped.exe'}
$root="$env:SILLON_NATIVE_ROOT\p11.5e\profiles\"
$evidence=[IO.Path]::GetFullPath((Join-Path $root $Name))
if(-not $evidence.StartsWith($root,[StringComparison]::OrdinalIgnoreCase) -or (Test-Path $evidence)){throw 'Use a fresh synthetic evidence directory'}
New-Item -ItemType Directory $evidence|Out-Null
$env:TEMP=Join-Path $root 'unit-temp';$env:TMP=$env:TEMP;$env:YTM_LOG='info,ytm_revamped_gpui=debug'
. "$PSScriptRoot/windows.ps1"
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function State($h){
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r);$uncovered=0
 foreach($xy in @(@(($r.left+30),($r.top+50)),@(($r.right-30),($r.top+50)),@(($r.left+30),($r.bottom-30)),@(($r.right-30),($r.bottom-30)),@((($r.left+$r.right)/2),(($r.top+$r.bottom)/2)))){
  $pt=[SliceWindow+Point]::new();$pt.x=[int]$xy[0];$pt.y=[int]$xy[1]
  $at=[SliceWindow]::WindowFromPoint($pt);if([SliceWindow]::GetAncestor($at,2) -eq $h){$uncovered++}
 }
 @{visible=[SliceWindow]::IsWindowVisible($h);minimized=[SliceWindow]::IsIconic($h);dpi=[SliceWindow]::GetDpiForWindow($h);uncovered=$uncovered;rect=@($r.left,$r.top,$r.right,$r.bottom)}
}
function Capture($h,$path){
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r)
 $b=[Drawing.Bitmap]::new(($r.right-$r.left),($r.bottom-$r.top));$g=[Drawing.Graphics]::FromImage($b);$dc=$g.GetHdc()
 try{[void][SliceWindow]::PrintWindow($h,$dc,2)}finally{$g.ReleaseHdc($dc);$g.Dispose()};$b.Save($path);$b.Dispose()
}
function Stop-ProbeChild($p,$h){
 if(-not $p.HasExited){
  Close-OwnedWindow $p $h
  if(-not $p.WaitForExit(15000)){throw "Exact child close timeout $($p.Id) $($p.Path)"}
 }
 if($p.ExitCode -ne 0){throw "Probe exit $($p.ExitCode)"}
}
function Tree($p){
 $all=@(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CreationDate,Name)
 $ids=@($p.Id);$records=@();$added=$true
 while($added){$added=$false;foreach($child in $all){if($child.ParentProcessId -in $ids -and $child.ProcessId -notin $ids -and $child.CreationDate -ge $p.StartTime){$ids+=$child.ProcessId;$records+=Get-CimInstance Win32_Process -Filter "ProcessId=$($child.ProcessId)" | Select-Object ProcessId,ParentProcessId,CreationDate,Name,ExecutablePath;$added=$true}}}
 return $records
}
if((100*0.1/20) -ne 0.5){throw 'CPU normalization self-check failed'}
$sampleWidth=if($Stats){1280}else{960};$sampleHeight=if($Stats){1000}else{680}
$samples=@();$sampleIndex=0
for($run=1;$run -le 3;$run++){
 foreach($state in @('visible','minimized')){
  foreach($frontend in @('slint','gpui')){
   if($sampleIndex++ -lt $SkipSamples){continue}
   $profile=Join-Path $evidence "$frontend-$state-$run";New-Item -ItemType Directory "$profile\config" -Force|Out-Null
   "volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false" | Set-Content "$profile\config\config.toml"
   New-Item -ItemType Directory "$profile\data\cache\img" -Force|Out-Null
   Copy-Item (Join-Path $root 'slice-1\data\cache\img\*.img') "$profile\data\cache\img\"
   if($Stats){
    $env:YTM_FIXTURE_HISTORY='1'
    Add-Type -AssemblyName System.Security
    $cookie=@{name='SAPISID';value='synthetic-p113-r2';domain='youtube.com';include_subdomains=$true;path='/';expires=$null;secure=$true;http_only=$true}
    $json=@{version=1;session_id=113;cookies=@($cookie)}|ConvertTo-Json -Depth 4 -Compress
    $cipher=[Security.Cryptography.ProtectedData]::Protect([Text.Encoding]::UTF8.GetBytes($json),[Text.Encoding]::UTF8.GetBytes('ytm-revamped/session/v1'),[Security.Cryptography.DataProtectionScope]::CurrentUser)
    [IO.File]::WriteAllBytes("$profile/config/session.bin",$cipher)
    & "$env:CARGO_TARGET_DIR\release\examples\history_seed.exe" $profile (Get-Content "$env:SILLON_NATIVE_ROOT\p11.5e\history-seed-time.txt" -Raw).Trim()
    if($LASTEXITCODE -ne 0){throw 'Synthetic Stats seed failed'}
   }
   $exe=if($frontend -eq 'gpui'){Join-Path $Package 'ytm-revamped-gpui.exe'}else{Join-Path $ArchivedSlintPackage 'ytm-revamped.exe'}
   $watch=[Diagnostics.Stopwatch]::StartNew();$h=[IntPtr]::Zero
   $p=Start-Process $exe -ArgumentList @('--profile',$profile) -WorkingDirectory $evidence -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\stdout.log" -RedirectStandardError "$profile\stderr.log";$null=$p.Handle
   @{pid=$p.Id;path=$p.Path;started=$p.StartTime}|ConvertTo-Json|Set-Content "$profile\owned-app.json"
   try{
    while($h -eq [IntPtr]::Zero){if($p.HasExited -or $watch.Elapsed.TotalSeconds -gt 20){throw 'Window startup failed'};$h=if($frontend -eq 'gpui'){[SliceWindow]::Find($p.Id)}else{[SliceWindow]::Titled($p.Id,'YouTube Music')};Start-Sleep -Milliseconds 25}
    $visibleMs=$watch.Elapsed.TotalMilliseconds
    [void][SliceWindow]::SetWindowPos($h,[IntPtr]::new(-1),50,50,$sampleWidth,$sampleHeight,0x10)
    if($Playlist -or $Settings -or $Stats){
     Start-Sleep -Seconds 3
     foreach($name in $(if($Stats){@('Stats')}elseif($Settings){@('Settings','Appearance')}else{@('Library','Fixture large playlist*')})){
      $deadline=[DateTime]::UtcNow.AddSeconds(10);$invoked=$false
      do {
       $ui=[System.Windows.Automation.AutomationElement]::FromHandle($h)
       $all=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
       foreach($node in $all){if($node.Current.Name -like $name -and $node.Current.IsEnabled -and -not $node.Current.IsOffscreen){$pattern=$null
        if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke();$invoked=$true;break}
        if($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select();$invoked=$true;break}
       }}
       if(-not $invoked){Start-Sleep -Milliseconds 100}
      }while(-not $invoked -and [DateTime]::UtcNow -lt $deadline)
      if(-not $invoked){
       @($all|ForEach-Object{@{name=$_.Current.Name;offscreen=$_.Current.IsOffscreen}})|ConvertTo-Json|Set-Content "$profile\setup-failure-uia.json"
       throw "Missing resource destination $name"
      }
      Start-Sleep -Seconds 1
     }
    }
    if($NowPlaying){
     # Make the fixture row visible during setup; restore shared measurement bounds below.
     [void][SliceWindow]::SetWindowPos($h,[IntPtr]::new(-1),50,50,1280,900,0x10)
     Start-Sleep -Seconds 3
     $ui=[System.Windows.Automation.AutomationElement]::FromHandle($h)
     function Node($name){
      $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)
      for($attempt=0;$attempt -lt 20;$attempt++){
       $ui=[System.Windows.Automation.AutomationElement]::FromHandle($h)
       $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
       if($null -ne $node){return $node};Start-Sleep -Milliseconds 100
      }
      Capture $h "$profile\setup-failure.png"
      @($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{$_.Current.Name})|ConvertTo-Json|Set-Content "$profile\setup-failure-uia.json"
      throw "Missing comparison UIA control: $name"
     }
     $volume=if($frontend -eq 'gpui'){Read-ShellVolume $p $h}else{(Node 'Volume').GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value}
     if(-not ($volume -ge 0 -and $volume -le 5)){throw 'Unsafe volume before fixture playback'}
     $track=if($frontend -eq 'gpui'){'Fixture track 0  Synthetic silence • Fixture album'}else{'Fixture track 0'}
     (Node $track).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 700
     (Node 'Pause').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 200
     (Node 'Open Now Playing').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Milliseconds 200
     [void][SliceWindow]::SetWindowPos($h,[IntPtr]::new(-1),50,50,$sampleWidth,$sampleHeight,0x10)
    }
    if($state -eq 'minimized'){[void][SliceWindow]::ShowWindow($h,6)}
    Write-Output "Settling $frontend $state $run (30s)";Start-Sleep -Seconds 30
    $before=State $h;$children=@(Tree $p);$helpers=@()
    foreach($child in $children){$cp=Get-Process -Id $child.ProcessId -ErrorAction Stop;$helpers+=@{pid=$cp.Id;path=$child.ExecutablePath;cpu0=$cp.TotalProcessorTime.TotalSeconds}}
    $p.Refresh();$threads=@{}
    foreach($thread in $p.Threads){$threads[[string]$thread.Id]=@{id=$thread.Id;name=[SliceWindow]::ThreadDescription($thread.Id);cpu0=$thread.TotalProcessorTime.TotalSeconds}}
    $presentBefore=0
    if($frontend -eq 'gpui'){
     $presentBefore=[regex]::Matches(((Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"),'ytm_revamped_gpui: present outcome outcome=Presented').Count
    }
    $p.Refresh();$cpu0=$p.TotalProcessorTime.TotalSeconds;$sw=[Diagnostics.Stopwatch]::StartNew();Start-Sleep -Seconds 20
    $p.Refresh();$wall=$sw.Elapsed.TotalSeconds;$cpu=$p.TotalProcessorTime.TotalSeconds-$cpu0;$ws=$p.WorkingSet64;$private=$p.PrivateMemorySize64
    foreach($child in $helpers){$cp=Get-Process -Id $child.pid -ErrorAction Stop;$child.cpu_seconds=$cp.TotalProcessorTime.TotalSeconds-$child.cpu0;$child.cpu_percent=100*$child.cpu_seconds/$wall}
    $threadCosts=@();foreach($thread in $p.Threads){$t=$threads[[string]$thread.Id];if($t){$t.cpu_seconds=$thread.TotalProcessorTime.TotalSeconds-$t.cpu0;$t.cpu_percent=100*$t.cpu_seconds/$wall;$threadCosts+=$t}}
    $gpu=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue | Where-Object { $_.Name -like "pid_$($p.Id)_*" } | Select-Object Name,DedicatedUsage,SharedUsage,TotalCommitted)
    $after=State $h;$valid=($before.dpi -eq $after.dpi)
    if($state -eq 'visible'){$valid=$valid -and ($before.rect[2]-$before.rect[0] -eq $sampleWidth) -and $before.visible -and $after.visible -and -not $before.minimized -and -not $after.minimized -and $before.uncovered -eq 5 -and $after.uncovered -eq 5}
    else{$valid=$valid -and $before.minimized -and $after.minimized}
    $imageBuffers=$null
    if($frontend -eq 'gpui'){
     $imageLog=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
     $imageMatches=[regex]::Matches($imageLog,'cpu_image_bytes=(\d+).*?requested_bytes=(\d+)')
     if($imageMatches.Count){$last=$imageMatches[$imageMatches.Count-1];$imageBuffers=@{cpu_image_bytes=[long]$last.Groups[1].Value;requested_bytes=[long]$last.Groups[2].Value}}
    }
    $presentDelta=$null
    if($frontend -eq 'gpui'){
     $presentDelta=[regex]::Matches(((Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"),'ytm_revamped_gpui: present outcome outcome=Presented').Count-$presentBefore
    }
    $record=@{presented_during_interval=$presentDelta;now_playing=[bool]$NowPlaying;playlist=[bool]$Playlist;settings=[bool]$Settings;stats=[bool]$Stats;artwork_buffers=$imageBuffers;gpu_process_memory=$gpu;frontend=$frontend;state=$state;run=$run;pid=$p.Id;path=$exe;cpu_seconds=$cpu;wall_seconds=$wall;cpu_percent=100*$cpu/$wall;helpers=$helpers;threads=$threadCosts;tree_cpu_percent=100*$cpu/$wall+($helpers|ForEach-Object{$_.cpu_percent}|Measure-Object -Sum).Sum;working_set_bytes=$ws;private_bytes=$private;visible_ms=$visibleMs;before=$before;after=$after;valid=$valid}
    $samples+=$record;$samples|ConvertTo-Json -Depth 8|Set-Content "$evidence\samples.json"
    if(-not $valid){throw 'Invalid measurement state; retained raw sample'}
    if($state -eq 'visible'){
     Capture $h "$profile\home.png";$scroll=[Diagnostics.Stopwatch]::StartNew()
     for($i=0;$i -lt 180;$i++){[void][SliceWindow]::PostMessage($h,0x20A,[IntPtr](-1200 -shl 16),[IntPtr]((350 -shl 16) -bor 350));Start-Sleep -Milliseconds 16}
     Start-Sleep -Milliseconds 300;$p.Refresh();$record.scroll_wall_ms=$scroll.Elapsed.TotalMilliseconds;$record.scroll_working_set_bytes=$p.WorkingSet64;Capture $h "$profile\scrolled.png"
    }
   }finally{Stop-ProbeChild $p $h}
   $orphans=@(Tree $p);$record.exit=$p.ExitCode;$record.orphans=$orphans;$samples|ConvertTo-Json -Depth 8|Set-Content "$evidence\samples.json"
   if($orphans.Count){throw 'Owned helper survived shutdown'}
  }
 }
}
