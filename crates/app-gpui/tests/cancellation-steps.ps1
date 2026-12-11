. "$PSScriptRoot/live-status.ps1"

function Nodes { [System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) }
function Named($prefix) { @(Nodes | Where-Object {$_.Current.Name -like $prefix -and -not $_.Current.IsOffscreen}) }
Invoke-Name 'Library';Start-Sleep -Milliseconds 800
$card=@(Named 'Fixture playlist*'|Where-Object{$_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button})[0]
if($null -eq $card){throw 'Missing fixture playlist'}
$card.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke();Start-Sleep -Seconds 1
$r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
$point=[IntPtr]((($r.top+600) -shl 16) -bor (($r.left+400) -band 65535))
$loading=$false
for($i=0;$i -lt 160;$i++){
 [void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr](-120 -shl 16),$point);Start-Sleep -Milliseconds 30
 if((Named 'Loading more…').Count){$loading=$true;break}
}
if(-not $loading){throw 'Could not start continuation'}
Assert-LiveStatus (@(Named 'Loading more…')[0]) 1
# Redesign r2: the title-bar reload is named Refresh.
Invoke-Name 'Refresh';Start-Sleep -Seconds 1
$afterCancel=(Named 'Loading more…').Count -gt 0
$updating=(Named 'Updating…').Count -gt 0
Assert-LiveStatus (@(Named 'Updating…')[0]) 1
Capture 'cancel-in-flight'
Start-Sleep -Seconds 6
$afterReload=(Named 'Loading more…').Count -gt 0
@{continuation_started=$loading;after_cancel_loading_more=$afterCancel;reload_updating=$updating;after_reload_loading_more=$afterReload;cancel_wait_seconds=1;reload_delay_seconds=6;more_delay_seconds=8}|ConvertTo-Json|Set-Content "$profile\cancellation-result.json"
if($afterCancel){throw 'Cancelled continuation still exposes Loading more while only page reload remains'}

if($afterReload){throw 'Cursor-free reload retained continuation progress'}
