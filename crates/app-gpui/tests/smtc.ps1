param([Parameter(Mandatory)][string]$OutputPath,[Parameter(Mandatory)][string]$ExpectedAppId,[ValidateSet('Read','Pause','Play')][string]$Action='Read')
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$managerType=[Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager,Windows.Media.Control,ContentType=WindowsRuntime]
$method=[System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($op,$type) { $task=$method.MakeGenericMethod($type).Invoke($null,@($op)); if(-not $task.Wait(5000)){throw 'WinRT timeout'}; return $task.Result }
$manager=Await ($managerType::RequestAsync()) $managerType
# Read only the identifiers until the exact owned session is selected.
$sessions=@($manager.GetSessions()|Where-Object {$_.SourceAppUserModelId -eq $ExpectedAppId})
if($sessions.Count -ne 1){throw "Expected exactly one own SMTC session for $ExpectedAppId; found $($sessions.Count)"}
$session=$sessions[0]
$mediaType=[Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties,Windows.Media.Control,ContentType=WindowsRuntime]
$properties=Await ($session.TryGetMediaPropertiesAsync()) $mediaType
$before=$session.GetPlaybackInfo().PlaybackStatus.ToString()
$ok=$true
if($Action -eq 'Pause'){$ok=Await ($session.TryPauseAsync()) ([bool])}
if($Action -eq 'Play'){$ok=Await ($session.TryPlayAsync()) ([bool])}
@{app_id=$ExpectedAppId;title=$properties.Title;artist=$properties.Artist;status=$before;action=$Action;accepted=$ok}|ConvertTo-Json|Set-Content $OutputPath
if(-not $ok){throw 'Own SMTC request not accepted'}
