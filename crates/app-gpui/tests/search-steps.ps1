# Only called inside slice.ps1's owned process and synthetic fixture lifetime.
if(-not $Fixture){throw 'Search scenario requires the offline fixture'}
$initialLikeLabel=if($Frontend -eq 'gpui'){'Like / unlike'}else{'Add to liked songs'}
function Find-Named([string]$name) {
 $until=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
  if($node){return $node};Start-Sleep -Milliseconds 100
 } while([DateTime]::UtcNow -lt $until)
 throw "Missing UIA control: $name"
}
function Find-QuerySuggestion([string]$query) {
 if($Frontend -ne 'gpui'){return (Find-Named $query)}
 $condition=New-Object System.Windows.Automation.AndCondition(
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$query)),
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem)))
 $until=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
  if($node -and -not $node.Current.IsOffscreen){return $node}
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $until)
 throw "Missing query option: $query"
}
function Open-TrackMenu {
 $existing=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$initialLikeLabel)))
 if($existing -and -not $existing.Current.IsOffscreen){return}
if($Frontend -eq 'gpui') { Open-RowMenu }
else {
 $row=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object {$_.Current.Name -like '*Fixture track 1*' -and $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button}|Select-Object -First 1
 if(-not $row){throw 'Filtered Slint row absent'}
 $row.SetFocus();[void][SliceWindow]::SendMessage($hwnd,0x100,[IntPtr]93,[IntPtr]1);[void][SliceWindow]::SendMessage($hwnd,0x101,[IntPtr]93,[IntPtr]::new(0xC0000001))
}
 Start-Sleep -Milliseconds 200
 Find-Named $initialLikeLabel|Out-Null
}
function Capture-Matrix([string]$surface) {
 [void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  foreach($width in @(900,1280)){
   [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+20),($screen.WorkingArea.Y+20),$width,1000,0x14)
   Start-Sleep -Milliseconds 300
   $dpi=[SliceWindow]::GetDpiForWindow($hwnd)
   if($dpi -eq 168){[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+20),($screen.WorkingArea.Y+20),$width,1600,0x14);Start-Sleep -Milliseconds 300}
   if($surface -eq 'menu'){Open-TrackMenu}
   Capture "$Frontend-$surface-$dpi-$width"
  }
 }
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 200
}
Add-Type -AssemblyName System.Windows.Forms
$edit=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Edit)))
if(-not $edit){throw 'Search input absent'}
# slice.ps1 establishes and verifies safe volume before starting the input trace.
if($Frontend -eq 'gpui'){
 . "$PSScriptRoot/suggestion-selection-steps.ps1"
 . "$PSScriptRoot/suggestion-steps.ps1"
}
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('fixture')
Start-Sleep -Milliseconds 600
$suggestion=Find-QuerySuggestion 'fixture'
Capture-Matrix 'suggestions'
if($Frontend -eq 'gpui'){Invoke-Suggestion $suggestion}else{$suggestion.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}
Start-Sleep -Milliseconds 700
if($Frontend -eq 'gpui' -and $ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Pause')))){throw 'Query suggestion incorrectly activated background content'}
Capture-Matrix 'results'
Invoke-Name 'Library';Start-Sleep -Milliseconds 500
$playlist=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object {$_.Current.Name -like 'Fixture playlist*' -and $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button}|Select-Object -First 1
if(-not $playlist){throw 'Fixture playlist absent'}
$playlist.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Start-Sleep -Milliseconds 800
$edits=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Edit))))
$filter=$edits|Where-Object {$_.Current.Name -match 'Filter'}|Select-Object -First 1
if(-not $filter){throw 'Named song filter absent'}
$filter.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('track 1')
Start-Sleep -Seconds 2
Capture-Matrix 'filter'
# Slint closes context menus as filter continuations update their rows.
$deadline=[DateTime]::UtcNow.AddSeconds(45)
do {
 $searching=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object {$_.Current.Name -like 'Searching*loaded so far*'})
 if($searching.Count -eq 0){break};Start-Sleep -Milliseconds 200
} while([DateTime]::UtcNow -lt $deadline)
if($searching.Count){throw 'Fixture filter did not finish bounded continuations'}
Open-TrackMenu
Start-Sleep -Milliseconds 200
Find-Named $initialLikeLabel|Out-Null
Capture-Matrix 'menu'
Open-TrackMenu
if($Frontend -eq 'gpui'){. "$PSScriptRoot/live-status.ps1"}
Invoke-Name $initialLikeLabel
if($Frontend -eq 'gpui'){Assert-LiveStatus (Find-Named 'Updating…') 1}
Start-Sleep -Milliseconds 700
$failure=$env:YTM_FIXTURE_MUTATION_FAIL -eq '1'
if($Frontend -eq 'gpui') {
 if($failure){
  Assert-LiveStatus (Find-Named "You're offline.") 1
  Open-RowMenu;Find-Named 'Add to liked songs'|Out-Null
 } else {
  Open-RowMenu;Find-Named 'Remove from liked songs'|Out-Null
  Invoke-Name 'Remove from liked songs';Start-Sleep -Milliseconds 500
 }
}
@{search_value_pattern=$true;suggestion_acceptance=$(if($Frontend -eq 'gpui'){'Invoke (option child)'}else{'Invoke'});filter_value_pattern=$true;menu=$true;fixture_like=$true;mutation_failure_rollback=$failure;mutation_live_status=($Frontend -eq 'gpui');frontend=$Frontend}|ConvertTo-Json|Set-Content "$profile/search-result.json"
