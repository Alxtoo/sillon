# P11.7d fix-r1 regression for F2: tray Quit must exit 0 with no lifecycle ERROR and no
# surviving descendant, with the main window visible, the mini player visible, or both hidden.
# The tray menu is opened through the shell's right-click callback, so the integration window
# becomes foreground exactly as a real right-click makes it; the menu is dismissed with
# WM_CANCELMODE and Quit (ID 6) is delivered as WM_COMMAND, the path a menu selection takes.
# Synthetic profile only; UIA and messages to the app's own windows; no SendInput.
# Run against a payload whose bridge.mjs is tests/fixture-bridge.mjs, for example:
#   tray-quit.ps1 -Exe <payload>\ytm-revamped-gpui.exe -Profile <fresh dir> -State visible
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Profile,
    [Parameter(Mandatory)][ValidateSet('visible', 'mini', 'hidden')][string]$State
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/windows.ps1"
if (-not ('TrayQuitWin' -as [type])) {
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class TrayQuitWin {
 delegate bool EnumProc(IntPtr h, IntPtr d);
 [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr d);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, System.Text.StringBuilder s, int n);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r);
 public static IntPtr Find(int pid, string cls, string title) {
  IntPtr found = IntPtr.Zero;
  EnumWindows((h, d) => { uint o; GetWindowThreadProcessId(h, out o); if (o != pid) return true;
   var c = new System.Text.StringBuilder(256); GetClassName(h, c, 256); var t = new System.Text.StringBuilder(256); GetWindowText(h, t, 256);
   if (c.ToString() == cls && (title == null || t.ToString().EndsWith(title))) { found = h; return false; } return true; }, IntPtr.Zero);
  return found;
 }
}
'@
}
function Wait-For([scriptblock]$Check, [string]$Label, [int]$Seconds = 30) {
    $w = [Diagnostics.Stopwatch]::StartNew()
    do { $r = & $Check; if ($r) { return $r }; if ($p.HasExited) { throw "Exited while waiting: $Label" }; Start-Sleep -Milliseconds 100 } while ($w.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timed out: $Label"
}
function Logs { (Get-ChildItem -LiteralPath "$Profile\data\logs" -Filter '*.log' -ErrorAction SilentlyContinue | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n" }
if (Test-Path -LiteralPath $Profile) { throw "Use a fresh synthetic profile: $Profile" }
$null = New-Item -ItemType Directory -Path "$Profile\config", "$Profile\tmp"
"volume = 3.0`n[shortcuts]`nglobal_enabled = false`n[integrations]`ntray = true`nclose_to_tray = true`nmedia_controls = false" | Set-Content -Encoding ascii "$Profile\config\config.toml"
$env:TEMP = "$Profile\tmp"; $env:TMP = $env:TEMP
$env:HTTP_PROXY = 'http://127.0.0.1:1'; $env:HTTPS_PROXY = $env:HTTP_PROXY; $env:ALL_PROXY = $env:HTTP_PROXY
$env:NO_PROXY = '127.0.0.1,localhost,::1'; $env:NODE_USE_ENV_PROXY = '1'; $env:P112_PROFILE = $Profile
$p = Start-Process -FilePath $Exe -ArgumentList @('--profile', ('"' + $Profile + '"')) -WorkingDirectory $Profile -PassThru `
    -RedirectStandardOutput "$Profile\console.out" -RedirectStandardError "$Profile\console.err"
$null = $p.Handle
$result = [ordered]@{ state = $State; pid = $p.Id; exe = $Exe }
$children = @()
try {
    $main = Wait-For { $h = [TrayQuitWin]::Find($p.Id, 'Zed::Window', 'Sillon'); if ($h -ne [IntPtr]::Zero -and [TrayQuitWin]::IsWindowVisible($h)) { $h } } 'main window'
    $null = Wait-For { (Logs) -match 'GPU startup marker cleared' } 'startup marker cleared'
    $integration = Wait-For { $h = [TrayQuitWin]::Find($p.Id, 'YtmGpuiIntegration', $null); if ($h -ne [IntPtr]::Zero) { $h } } 'integration window'
    Start-Sleep -Milliseconds 500
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | Where-Object { $_.CreationDate -ge $p.StartTime } | Select-Object ProcessId, CreationDate)
    switch ($State) {
        'mini' {
            Invoke-ShellPlaybackOption $p $main 'Open mini player'
            $null = Wait-For { $h = [TrayQuitWin]::Find($p.Id, 'Zed::Window', 'Mini player'); if ($h -ne [IntPtr]::Zero -and [TrayQuitWin]::IsWindowVisible($h)) { $h } } 'mini visible'
        }
        'hidden' {
            [void][TrayQuitWin]::PostMessage($main, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
            $null = Wait-For { -not [TrayQuitWin]::IsWindowVisible($main) } 'main hidden to tray'
        }
    }
    Start-Sleep -Milliseconds 500
    $result.main_visible = [TrayQuitWin]::IsWindowVisible($main)
    # WM_APP+75 / WM_RBUTTONUP: the integration window calls SetForegroundWindow and TrackPopupMenu.
    [void][TrayQuitWin]::PostMessage($integration, 0x804B, [IntPtr]1, [IntPtr]0x205)
    $menu = Wait-For { $h = [TrayQuitWin]::Find($p.Id, '#32768', $null); if ($h -ne [IntPtr]::Zero -and [TrayQuitWin]::IsWindowVisible($h)) { $h } } 'tray menu'
    $r = [IntPtr]::Zero; [void][TrayQuitWin]::SendMessageTimeout($integration, 0x1F, [IntPtr]::Zero, [IntPtr]::Zero, 2, 2000, [ref]$r)
    $null = Wait-For { $h = [TrayQuitWin]::Find($p.Id, '#32768', $null); $h -eq [IntPtr]::Zero -or -not [TrayQuitWin]::IsWindowVisible($h) } 'tray menu dismissed'
    [void][TrayQuitWin]::PostMessage($integration, 0x111, [IntPtr]6, [IntPtr]::Zero)
    $result.exited = $p.WaitForExit(15000)
} catch {
    $result.failure = $_.Exception.Message + ' @ ' + $_.InvocationInfo.ScriptLineNumber
} finally {
    # Only this run's own app and the children recorded above (never by image name).
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force; [void]$p.WaitForExit(5000); $result.forced = $true }
}
$result.exit = $p.ExitCode
Start-Sleep -Milliseconds 500
$result.survivors = @(foreach ($c in $children) { $l = Get-CimInstance Win32_Process -Filter "ProcessId=$($c.ProcessId)"; if ($l -and $l.CreationDate -eq $c.CreationDate) { $c.ProcessId } })
foreach ($s in $result.survivors) { Stop-Process -Id $s -Force -ErrorAction SilentlyContinue }
# Same single exemption as slice.ps1 / package-smoke.ps1: GPUI's AMD AGS driver-version probe.
$agsProbe = 'Failed to get gpu driver info: Loading dll: amd_ags_x64\.dll: The specified module could not be found\. \(0x8007007E\)'
$result.ignored_error_lines = @((Logs) -split "`n" | Where-Object { $_ -match '\bERROR\b' -and $_ -match $agsProbe })
$result.error_lines = @((Logs) -split "`n" | Where-Object { $_ -match '\bERROR\b' -and $_ -notmatch $agsProbe })
$result.pass = -not $result.failure -and $result.exited -and -not $result.forced -and $result.exit -eq 0 -and $result.survivors.Count -eq 0 -and $result.error_lines.Count -eq 0
$result | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 -LiteralPath "$Profile\tray-quit-result.json"
$result | ConvertTo-Json -Depth 4
if (-not $result.pass) { exit 1 }
