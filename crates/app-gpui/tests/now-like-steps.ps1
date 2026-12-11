# Only called inside slice.ps1's owned process and synthetic fixture lifetime.
if(-not $Fixture){throw 'Search scenario requires the offline fixture'}
function Find-Named([string]$name) {
 $until=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
  if($node){return $node};Start-Sleep -Milliseconds 100
 } while([DateTime]::UtcNow -lt $until)
 Capture 'now-like-missing'
 $ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{@{name=$_.Current.Name;focused=$_.Current.HasKeyboardFocus;offscreen=$_.Current.IsOffscreen}}|ConvertTo-Json|Set-Content "$profile/now-like-missing.json"
 throw "Missing UIA control: $name"
}
Click-Slider 'Volume' 0.01
Assert-SafeVolume
Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album';Start-Sleep -Milliseconds 900
Invoke-Name 'Pause';Start-Sleep -Milliseconds 250
Invoke-Name 'Library';Start-Sleep -Milliseconds 400
Invoke-Name 'Liked songs';Start-Sleep -Milliseconds 800
Open-RowMenu
Find-Named 'Remove from liked songs' | Out-Null
$beforeLabel='Remove from liked songs'
if($Frontend -eq 'gpui'){
 # The row menu and Volume dialog share the popup surface.
 $menuType=[System.Windows.Automation.ControlType]::Menu
 $menu=Find-ShellUiaNode $ui '*' $menuType
 if(-not $menu){throw 'Row menu missing before volume change'}
 Close-ShellPopup $p $hwnd $menu.Current.Name $menuType
 Use-ShellVolume $p $hwnd {
  param($slider)
  $slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue(2)
  Start-Sleep -Milliseconds 500
  Assert-SafeVolume $slider
  if($slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value -ne 2){throw 'Volume setting did not reach 2%'}
 }
 $reopened=$true
}else{
 $volume=Find-Named 'Volume'
 $volume.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).SetValue(2)
 Start-Sleep -Milliseconds 500
 $menu=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Remove from liked songs')))
 $reopened=$null -eq $menu
}
if($reopened){Open-RowMenu}
Find-Named 'Remove from liked songs' | Out-Null
$afterLabel='Remove from liked songs'
Capture 'consistent-now-menu'
Invoke-Name 'Remove from liked songs';Start-Sleep -Milliseconds 600
$requests=@(Get-Content "$profile/fixture-requests.jsonl"|ForEach-Object{$_|ConvertFrom-Json})
$writes=@($requests|Where-Object{$_.method -in @('like','unlike')})
if($writes.Count -ne 1 -or $writes[0].method -ne 'unlike' -or $writes[0].params.video_id -ne 'p1100000000'){throw 'Expected exactly one fixture unlike'}
@{before_volume_menu=$beforeLabel;after_volume_menu=$afterLabel;menu_reopened_after_volume=$reopened;volume=2;chosen='Remove from liked songs';actual_method=$writes[0].method;writes=$writes;fixture_requests=$requests;conformance=$true}|ConvertTo-Json -Depth 6|Set-Content "$profile/now-like-result.json"
