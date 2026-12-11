param([string]$Package="$env:SILLON_NATIVE_ROOT\p11.2c\pkg\fixture",[string]$Name='startup-volume-r1')
$ErrorActionPreference='Stop'
$root="$env:SILLON_NATIVE_ROOT\p11.2c\profiles\"
$evidence=[IO.Path]::GetFullPath((Join-Path $root $Name))
if(-not $evidence.StartsWith($root,[StringComparison]::OrdinalIgnoreCase) -or (Test-Path $evidence)){throw 'Use fresh synthetic evidence'}
New-Item -ItemType Directory $evidence|Out-Null
$env:TEMP=Join-Path $root 'unit-temp';$env:TMP=$env:TEMP;$env:YTM_LOG='info,ytm_revamped_gpui=debug'
. "$PSScriptRoot/windows.ps1"
$results=@()
for($run=1;$run -le 5;$run++){
 $profile=Join-Path $evidence "run-$run"
 New-Item -ItemType Directory "$profile\config" -Force|Out-Null
 "volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false"|Set-Content "$profile\config\config.toml"
 $p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList @('--profile',$profile) -WorkingDirectory $evidence -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\stdout.log" -RedirectStandardError "$profile\stderr.log"
 $null=$p.Handle;$h=[IntPtr]::Zero;$watch=[Diagnostics.Stopwatch]::StartNew();$reads=[Collections.Generic.List[object]]::new();$children=@()
 @{pid=$p.Id;path=$p.Path;started=$p.StartTime}|ConvertTo-Json|Set-Content "$profile\owned-app.json"
 try{
  while($h -eq [IntPtr]::Zero){
   if($p.HasExited -or $watch.Elapsed.TotalSeconds -gt 20){throw 'No window'}
   $h=[SliceWindow]::Find($p.Id)
  }
  $visibleMs=$watch.Elapsed.TotalMilliseconds
  # Open as soon as the provider exposes the button; telemetry still checks every first frame.
  Use-ShellVolume $p $h {
   param($slider)
   if($watch.Elapsed.TotalMilliseconds -ge $visibleMs+2500){throw 'No startup volume observed within 2500 ms of window visibility'}
   do{
    $value=$slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
    $reads.Add(@{ms=$watch.Elapsed.TotalMilliseconds;value=$value})
    if($value -ne 3){throw "Startup volume was $value"}
    Start-Sleep -Milliseconds 20
   }while($watch.Elapsed.TotalMilliseconds -lt $visibleMs+2500)
  }
  if(-not $reads.Count){throw 'No startup volume observed'}
 }finally{
  $children=@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)"|Where-Object{$_.CreationDate -ge $p.StartTime}|Select-Object ProcessId,CreationDate,ExecutablePath)
  $reads|ConvertTo-Json|Set-Content "$profile\reads.json"
  if(-not $p.HasExited){
   if($h -eq [IntPtr]::Zero){$h=[SliceWindow]::Find($p.Id)}
   if($h -ne [IntPtr]::Zero){[void][SliceWindow]::PostMessage($h,0x10,[IntPtr]0,[IntPtr]0)}
   if(-not $p.WaitForExit(15000)){$p.Kill();$p.WaitForExit();throw "Stuck own PID $($p.Id)"}
  }
  $survivors=@($children|Where-Object{$c=Get-CimInstance Win32_Process -Filter "ProcessId=$($_.ProcessId)"; $c -and $c.CreationDate -eq $_.CreationDate})
  $results+=@{run=$run;pid=$p.Id;visible_ms=$visibleMs;reads=$reads;exit=$p.ExitCode;children=$children;survivors=$survivors}
  $results|ConvertTo-Json -Depth 6|Set-Content "$evidence\results.json"
  if($p.ExitCode -ne 0 -or $survivors.Count){throw 'Startup check cleanup failed'}
  $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
  $frames=[regex]::Matches($logs,'GPUI frame state position=[0-9.]+ playing=\w+ volume=([0-9.]+)')
  if(-not $frames.Count){throw 'No first-frame evidence'}
  foreach($frame in $frames){if([double]$frame.Groups[1].Value -ne 3){throw 'Frame displayed stale volume'}}
 }
}
