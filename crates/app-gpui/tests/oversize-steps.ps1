# Executed only inside slice.ps1's owned-process try/finally. No playback.
Assert-AccountAction $false
Search 'oversize'
Start-Sleep -Seconds 7
$all=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
$nodes=@($all|ForEach-Object{[pscustomobject]@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;enabled=$_.Current.IsEnabled;help=$_.Current.HelpText;offscreen=$_.Current.IsOffscreen}})
$nodes|ConvertTo-Json -Depth 5|Set-Content -Encoding UTF8 "$profile\oversize-uia.json"
Capture 'oversize-error'
$errors=@($nodes|Where-Object {$_.name -match 'stopped receiving updates.*Close and reopen the app' -and -not $_.offscreen})
if($errors.Count -ne 1){throw 'Missing readable transport failure and recovery explanation'}
if(@($nodes|Where-Object name -eq "You're signed out.").Count -ne 1){throw 'Neutral account notice missing'}
foreach($name in @('Home','Library','Refresh','Sign in','Previous','Play','Next','Shuffle off','Repeat off','Playback options','Up next, *. Toggle queue','Seek position','Mute','Volume')){
 $node=@($nodes|Where-Object name -clike $name)
 if($node.Count -ne 1 -or $node[0].enabled){throw "Control not honestly disabled: $name"}
}
# Failed transport must leave neither a stale Playback options panel nor any hidden transport action reachable.
if(@($nodes|Where-Object {$_.name -match '^(Shuffle|Repeat): |^Open mini player$|^Equalizer,' -or ($_.name -eq 'Playback options' -and $_.type -ne 'ControlType.Button')}).Count){throw 'Closed playback options panel exposed stale actions after failure'}
$edit=@($nodes|Where-Object {$_.type -eq 'ControlType.Edit'})
if($edit.Count -ne 1 -or $edit[0].enabled){throw 'Search field is not disabled'}
# The custom title bar's window controls (redesign r2) must stay usable after a transport failure.
$windowControls=@('Minimize','Maximize','Restore','Close')
if(@($nodes|Where-Object {$_.name -in $windowControls -and -not $_.enabled}).Count -or @($nodes|Where-Object {$_.name -in $windowControls}).Count -ne 3){throw 'Title bar window controls must stay enabled'}
if(@($nodes|Where-Object {$_.type -in @('ControlType.Button','ControlType.Edit','ControlType.Slider') -and $_.enabled -and $_.name -notin $windowControls}).Count){throw 'Enabled-looking failed control'}
@{expected_failure=$true;readable_error_nodes=$errors.Count;controls_disabled=$true;account_notice=$true;exit='checked by slice finally'}|ConvertTo-Json|Set-Content "$profile\oversize-result.json"

. "$PSScriptRoot/live-status.ps1"
$errorNode=@($all|Where-Object {$_.Current.Name -match 'stopped receiving updates.*Close and reopen the app' -and -not $_.Current.IsOffscreen})[0]
Assert-LiveStatus $errorNode 2
