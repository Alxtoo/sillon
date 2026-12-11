param([Parameter(Mandatory)][string]$Package,[Parameter(Mandatory)][string]$Evidence,[int]$Art=1500,[int]$Notches=30,[int]$NotchMs=50)
# Loading/scroll measurement (redesign r2). $Package holds ytm-revamped-gpui.exe, node.exe,
# libmpv-2.dll and bridge.mjs = tests/fixture-bridge.mjs. Opens "Fixture large playlist"
# (1,500 rows, each with its own disk-cached synthetic artwork), wheels down then back up
# with posted WM_MOUSEWHEEL messages to the app window only, and summarizes the per-frame
# "GPUI artwork placeholders" debug trace. Offline: all traffic goes to a dead proxy.
$ErrorActionPreference='Stop'
$Evidence=[IO.Path]::GetFullPath($Evidence)
if(Test-Path $Evidence){throw 'Use a fresh evidence directory'}
$profile=Join-Path $Evidence 'profile'
New-Item -ItemType Directory "$profile\config","$profile\data\cache\img","$profile\tmp" -Force|Out-Null
"volume = 3.0`n[integrations]`ntray = false`nclose_to_tray = false`nmedia_controls = false"|Set-Content "$profile\config\config.toml"
. "$PSScriptRoot/windows.ps1"
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
# The Python launcher when present: a bare `python` may be the Microsoft Store stub.
$python=if(Get-Command py -ErrorAction SilentlyContinue){@('py','-3')}else{@('python')}
function Invoke-Python{& $python[0] @($python|Select-Object -Skip 1) -I @args}
# One distinct synthetic image per row under the runtime's disk-cache key (FNV-1a of the URL).
Invoke-Python "$PSScriptRoot/loading-scroll.py" seed "$profile\data\cache\img" $Art
if($LASTEXITCODE -ne 0){throw 'Artwork seed failed'}
$env:TEMP="$profile\tmp";$env:TMP=$env:TEMP
$env:HTTP_PROXY='http://127.0.0.1:1';$env:HTTPS_PROXY=$env:HTTP_PROXY;$env:ALL_PROXY=$env:HTTP_PROXY
$env:NO_PROXY='127.0.0.1,localhost,::1';$env:NODE_USE_ENV_PROXY='1';$env:P112_PROFILE=$profile
$env:YTM_FIXTURE_ART="$Art";$env:YTM_LOG='info,ytm_revamped_gpui=debug'
$exe=Join-Path $Package 'ytm-revamped-gpui.exe'
$p=Start-Process $exe -ArgumentList @('--profile',('"'+$profile+'"')) -WorkingDirectory $Evidence -PassThru -RedirectStandardOutput "$Evidence\stdout.log" -RedirectStandardError "$Evidence\stderr.log";$null=$p.Handle
function Invoke-Named($h,[string]$name){
 $deadline=[DateTime]::UtcNow.AddSeconds(10)
 do{
  $all=[Windows.Automation.AutomationElement]::FromHandle($h).FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
  foreach($node in $all){if($node.Current.Name -like $name -and $node.Current.IsEnabled -and -not $node.Current.IsOffscreen){$pattern=$null
   if($node.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke();return}
   if($node.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select();return}}}
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $deadline)
 @($all|ForEach-Object{$_.Current.Name})|ConvertTo-Json|Set-Content "$Evidence\missing-uia.json"
 throw "Missing $name"
}
$marks=[ordered]@{}
try{
 $h=[IntPtr]::Zero;$watch=[Diagnostics.Stopwatch]::StartNew()
 while($h -eq [IntPtr]::Zero){if($p.HasExited -or $watch.Elapsed.TotalSeconds -gt 20){throw 'Window startup failed'};$h=[SliceWindow]::Find($p.Id);Start-Sleep -Milliseconds 25}
 [void][SliceWindow]::SetWindowPos($h,[IntPtr]::Zero,50,50,1280,900,0x10)
 Start-Sleep -Seconds 3
 Invoke-Named $h 'Library';Start-Sleep -Seconds 1
 $marks.open=(Get-Date).ToUniversalTime().ToString('o')
 Invoke-Named $h 'Fixture large playlist*';Start-Sleep -Seconds 4
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($h,[ref]$r)
 $l=[IntPtr](((($r.top+$r.bottom)/2) -shl 16) -bor (($r.left+$r.right)/2))
 foreach($direction in @(-1,1)){
  $marks["wheel$direction"]=(Get-Date).ToUniversalTime().ToString('o')
  for($n=0;$n -lt $Notches;$n++){[void][SliceWindow]::PostMessage($h,0x020A,[IntPtr]((120*$direction) -shl 16),$l);Start-Sleep -Milliseconds $NotchMs}
  Start-Sleep -Seconds 2
 }
 $marks.done=(Get-Date).ToUniversalTime().ToString('o')
}finally{
 if(-not $p.HasExited){$h=[SliceWindow]::Find($p.Id);if($h -ne [IntPtr]::Zero){[void][SliceWindow]::PostMessage($h,0x0010,[IntPtr]::Zero,[IntPtr]::Zero)};if(-not $p.WaitForExit(15000)){Stop-Process -Id $p.Id -Force}}
}
$marks|ConvertTo-Json|Set-Content "$Evidence\marks.json"
$log=Get-ChildItem -LiteralPath $profile -Recurse -Filter 'ytm-revamped*.log'|Sort-Object LastWriteTime|Select-Object -Last 1
if(-not $log){throw 'No app log'}
Copy-Item $log.FullName "$Evidence\app.log"
Invoke-Python "$PSScriptRoot/loading-scroll.py" "$Evidence\app.log" "$Evidence\marks.json"|Tee-Object "$Evidence\summary.json"
