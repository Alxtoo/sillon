param([Parameter(Mandatory)][string]$BasePackage,[Parameter(Mandatory)][string]$CandidatePackage,[string]$Name='fix1-cpu')
$ErrorActionPreference='Stop'
$root="$env:SILLON_NATIVE_ROOT\p11.3b\profiles\"
$evidence=[IO.Path]::GetFullPath((Join-Path $root $Name))
if(-not $evidence.StartsWith($root,[StringComparison]::OrdinalIgnoreCase) -or (Test-Path $evidence)){throw 'Fresh synthetic directory required'}
New-Item -ItemType Directory $evidence|Out-Null
$env:TEMP=Join-Path $root 'unit-temp';$env:TMP=$env:TEMP;$env:YTM_LOG='info,ytm_revamped_gpui::artwork=debug'
. "$PSScriptRoot/windows.ps1"
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function State($h){
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r);$uncovered=0
 foreach($xy in @(@(($r.left+30),($r.top+50)),@(($r.right-30),($r.top+50)),@(($r.left+30),($r.bottom-30)),@(($r.right-30),($r.bottom-30)),@((($r.left+$r.right)/2),(($r.top+$r.bottom)/2)))){
  $pt=[SliceWindow+Point]::new();$pt.x=[int]$xy[0];$pt.y=[int]$xy[1]
  if([SliceWindow]::GetAncestor([SliceWindow]::WindowFromPoint($pt),2) -eq $h){$uncovered++}
 }
 @{visible=[SliceWindow]::IsWindowVisible($h);minimized=[SliceWindow]::IsIconic($h);dpi=[SliceWindow]::GetDpiForWindow($h);uncovered=$uncovered;rect=@($r.left,$r.top,$r.right,$r.bottom)}
}
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class CpuSample {
 [DllImport("kernel32.dll")] public static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
 public static long[] Read(){long i,k,u; if(!GetSystemTimes(out i,out k,out u))throw new Exception("GetSystemTimes"); return new long[]{i,k,u};}
}
'@
if((100*0.1/20) -ne 0.5){throw 'CPU normalization self-check'}
$samples=@()
for($run=1;$run -le 5;$run++){
 # Alternate paired order to avoid a systematic warm-order advantage.
 $order=if($run % 2){@('base','candidate')}else{@('candidate','base')}
 foreach($revision in $order){
  $package=if($revision -eq 'base'){$BasePackage}else{$CandidatePackage}
  $profile=Join-Path $evidence "$revision-$run"
  New-Item -ItemType Directory "$profile\config","$profile\data\cache\img" -Force|Out-Null
  "volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false"|Set-Content "$profile\config\config.toml"
  Copy-Item (Join-Path $root 'slice-1\data\cache\img\*.img') "$profile\data\cache\img\"
  $exe=Join-Path $package 'ytm-revamped-gpui.exe'
  $h=[IntPtr]::Zero;$watch=[Diagnostics.Stopwatch]::StartNew();$children=@()
  $p=Start-Process $exe -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile\stdout.log" -RedirectStandardError "$profile\stderr.log";$null=$p.Handle
  @{pid=$p.Id;path=$p.Path;started=$p.StartTime}|ConvertTo-Json|Set-Content "$profile\owned-app.json"
  try {
   while($h -eq [IntPtr]::Zero){if($p.HasExited -or $watch.Elapsed.TotalSeconds -gt 20){throw 'Window startup failed'};$h=[SliceWindow]::Find($p.Id);Start-Sleep -Milliseconds 25}
   [void][SliceWindow]::SetWindowPos($h,[IntPtr]::new(-1),50,50,960,680,0x10)
   "Settling $revision $run (30 s)";Start-Sleep -Seconds 30
   $before=State $h
   $all=@(Get-CimInstance Win32_Process|Select-Object ProcessId,ParentProcessId,CreationDate)
   $ids=@($p.Id);$added=$true
   while($added){$added=$false;foreach($child in $all){if($child.ParentProcessId -in $ids -and $child.ProcessId -notin $ids -and $child.CreationDate -ge $p.StartTime){$ids+=$child.ProcessId;$children+=$child;$added=$true}}}
   $children|ConvertTo-Json -Depth 5|Set-Content "$profile\owned-children.json"
   $system0=[CpuSample]::Read();$p.Refresh();$cpu0=$p.TotalProcessorTime.TotalSeconds
   $sw=[Diagnostics.Stopwatch]::StartNew();Start-Sleep -Seconds 20
   $p.Refresh();$wall=$sw.Elapsed.TotalSeconds;$cpu=$p.TotalProcessorTime.TotalSeconds-$cpu0;$system1=[CpuSample]::Read()
   $after=State $h
   $valid=$before.dpi -eq 96 -and $after.dpi -eq 96 -and $before.visible -and $after.visible -and -not $before.minimized -and -not $after.minimized -and $before.uncovered -eq 5 -and $after.uncovered -eq 5 -and (($before.rect -join ',') -eq '50,50,1010,730') -and (($after.rect -join ',') -eq '50,50,1010,730')
   $total=($system1[1]-$system0[1])+($system1[2]-$system0[2]);$idle=$system1[0]-$system0[0]
   $record=@{revision=$revision;run=$run;path=$exe;sha256=(Get-FileHash $exe).Hash;cpu_seconds=$cpu;wall_seconds=$wall;cpu_percent=100*$cpu/$wall;quantum_ms=15.625;system_busy_percent=100*($total-$idle)/$total;working_set_bytes=$p.WorkingSet64;before=$before;after=$after;valid=$valid}
   $samples+=$record;$samples|ConvertTo-Json -Depth 8|Set-Content "$evidence\samples.json"
   if(-not $valid){throw 'Invalid state; raw sample retained'}
  } finally {
   if(-not $p.HasExited){Close-OwnedWindow $p $h;if(-not $p.WaitForExit(15000)){$p.Kill();$p.WaitForExit();throw 'Owned close timeout'}}
  }
  $survivors=@(foreach($child in $children){$live=Get-CimInstance Win32_Process -Filter "ProcessId=$($child.ProcessId)";if($live -and $live.CreationDate -eq $child.CreationDate){$live.ProcessId}})
  $record.exit=$p.ExitCode;$record.orphans=$survivors;$samples|ConvertTo-Json -Depth 8|Set-Content "$evidence\samples.json"
  if($survivors.Count -or $p.ExitCode -ne 0){throw 'Owned process did not exit cleanly'}
 }
}
