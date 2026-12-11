# R2 counterexamples, exercised only inside the owned offline search scenario.
if(-not $Fixture -or $Frontend -ne 'gpui'){throw 'Selection regression requires GPUI offline fixture'}
function Fixture-Requests { @(Get-Content "$profile/fixture-requests.jsonl" | ForEach-Object { $_ | ConvertFrom-Json }) }
function Forwarded-Count {
 $log=(Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 [regex]::Matches($log,'GPUI command forwarded').Count
}
function Has-Pause {
 $null -ne $ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Pause')))
}
function Find-SongOption {
 (Find-Named 'Search suggestions').FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.AndCondition(
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem)),
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Fixture track 0  Synthetic silence • Fixture album')))))
}
# The auditor's like -> unrelated Page -> suggestion case. No playback needed.
if($env:YTM_FIXTURE_MUTATION_FAIL -ne '1') {
Open-RowMenu;Invoke-Name 'Like / unlike';Start-Sleep -Milliseconds 700
Open-RowMenu;Find-Named 'Remove from liked songs'|Out-Null
Invoke-Name 'Add to queue'
Invoke-Name 'Library';Start-Sleep -Milliseconds 500
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('like context')
Find-QuerySuggestion 'like context'|Out-Null
$actions=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Suggestion actions'))))
$actions[0].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Find-Named 'Remove from liked songs'|Out-Null
Invoke-Name 'Remove from liked songs';Start-Sleep -Milliseconds 700
$requests=@(Fixture-Requests)
$mutations=@($requests|Where-Object {$_.method -in @('like','unlike')})
if($mutations.Count -ne 2 -or $mutations[0].method -ne 'like' -or $mutations[1].method -ne 'unlike' -or @($mutations|Where-Object{$_.params.video_id -ne 'p1100000000'}).Count){throw 'Like context fixture mutations differ'}
# An unknown-state Like first asks for the song's status (like/scroll 8884f2d): exactly one lookup, for the target, before the Like.
$lookups=@($requests|Where-Object {$_.method -eq 'track.like_status'})
if($lookups.Count -ne 1 -or $lookups[0].params.video_id -ne 'p1100000000' -or [array]::IndexOf($requests,$lookups[0]) -gt [array]::IndexOf($requests,$mutations[0])){throw 'Like context status lookup differs'}
$unexpected=@($requests|Where-Object {$_.method -notin @('hello','session.set','account.id','home','library','search.suggestions','track.like_status','like','unlike')})
if($unexpected.Count){throw "Unexpected like-context requests: $($unexpected.method -join ',')"}
@{before_navigation_label='Remove from liked songs';after_unrelated_page_label='Remove from liked songs';requests=$requests;mutations=$mutations}|ConvertTo-Json -Depth 6|Set-Content "$profile/like-context-result.json"
}
$matrix=@()
foreach($media in @($false,$true)) {
 foreach($selected in @($false,$true)) {
  # Opening the volume dialog moves focus; verify the slider before exposing the options.
  Assert-SafeVolume
  $query="selection-$media-$selected"
  $edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($query)
  $option=Find-QuerySuggestion $query
  if($media){$option=Find-SongOption}
  if(-not $option){throw 'Song option missing'}
  Start-Sleep -Milliseconds 500
  $selection=$option.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
  $before=Get-Content "$profile/fixture-requests.jsonl" -Raw
  if(Has-Pause){throw 'Playback before selection matrix'}
  $option.SetFocus();Start-Sleep -Milliseconds 150
  if($selection.Current.IsSelected){throw 'Focus implicitly selected an option'}
  # Both states, plus idempotent repeats; selection never accepts the option.
  foreach($action in @('Select','Select','RemoveFromSelection','RemoveFromSelection','AddToSelection','AddToSelection')) {
   switch($action){
    'Select' {$selection.Select();$expected=$true}
    'RemoveFromSelection' {$selection.RemoveFromSelection();$expected=$false}
    'AddToSelection' {$selection.AddToSelection();$expected=$true}
   }
   $until=[DateTime]::UtcNow.AddSeconds(3)
   do {Start-Sleep -Milliseconds 100;$observed=$selection.Current.IsSelected} while($observed -ne $expected -and [DateTime]::UtcNow -lt $until)
   @{media=$media;selected_case=$selected;action=$action;expected=$expected;observed=$observed;option=$option.Current.Name}|ConvertTo-Json -Compress|Add-Content "$profile/selection-actions.jsonl"
   if($observed -ne $expected){throw "Wrong selection after $action"}
   Find-Named 'Search suggestions'|Out-Null
   if((Has-Pause) -or (Get-Content "$profile/fixture-requests.jsonl" -Raw) -ne $before){throw "$action submitted a request or started playback"}
  }
  if(-not $selected){$selection.RemoveFromSelection();Start-Sleep -Milliseconds 150}
  if($selection.Current.IsSelected -ne $selected){throw 'Invoke starting selection differs'}
  $prior=@(Fixture-Requests)
  Assert-SafeVolumeCommands
  $commandsBefore=Forwarded-Count
  Invoke-Suggestion $option
  Start-Sleep -Milliseconds 900
  $after=@(Fixture-Requests)
  $new=@($after|Select-Object -Skip $prior.Count)
  $acceptedCommands=(Forwarded-Count)-$commandsBefore
  if($acceptedCommands -ne 1){throw "Invoke forwarded $acceptedCommands commands, expected one"}
  if($media) {
   if(-not (Has-Pause)){throw 'Song Invoke did not play'}
   if(@($new|Where-Object{$_.method -eq 'search'}).Count){throw 'Song Invoke searched'}
   # Track 1 is the existing player's legitimate preload, not a second activation.
   $streams=@($new|Where-Object{$_.method -eq 'stream.resolve'})
   if(@($streams|Where-Object{$_.params.video_id -notin @('p1100000000','p1100000001')}).Count){throw 'Unexpected stream target'}
   if(@($streams|Group-Object {$_.params.video_id}|Where-Object{$_.Count -gt 1}).Count){throw 'Duplicate stream target resolution'}
   Invoke-Name 'Pause';Start-Sleep -Milliseconds 250
  } else {
   $searches=@($new|Where-Object{$_.method -eq 'search'})
   if($searches.Count -ne 1 -or $searches[0].params.query -ne $query -or (Has-Pause)){throw 'Query Invoke did not search exactly once'}
  }
  if((Find-Named 'Music search').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Current.ExpandCollapseState.ToString() -ne 'Collapsed'){throw 'Invoke did not close suggestions'}
  $matrix+=@{media=$media;selected_before_invoke=$selected;selection_only_no_requests_or_playback=$true;invoke=$true;forwarded_commands=$acceptedCommands;requests=$new}
 }
}
@{cases=$matrix;volume=1;selection_actions=@('Select','AddToSelection','RemoveFromSelection')}|ConvertTo-Json -Depth 8|Set-Content "$profile/selection-route-result.json"
Invoke-Name 'Home';Start-Sleep -Milliseconds 400
