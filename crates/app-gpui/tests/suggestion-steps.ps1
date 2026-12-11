# Called only within the owned offline slice scenario.
if(-not $Fixture -or $Frontend -ne 'gpui'){throw 'Suggestion regression requires GPUI offline fixture'}
function Assert-FixturePlaylistPin([bool]$Expected) {
 $deadline=[DateTime]::UtcNow.AddSeconds(5)
 do {
  $opener=Get-ShellNavigationOpener $hwnd
  if($opener -or -not $Expected){break}
  Start-Sleep -Milliseconds 50
 }while([DateTime]::UtcNow -lt $deadline)
 $pinned=$false
 if($opener){
  $pinned=Use-ShellPopup $p $hwnd $opener $opener ([System.Windows.Automation.ControlType]::Menu) {
   param($menu)
   [bool](Find-ShellUiaNode $menu 'Fixture playlist' -Action)
  }
 }
 if($pinned -ne $Expected){throw "Unexpected Fixture playlist pin state: $pinned"}
}
Invoke-Name 'Library';Start-Sleep -Milliseconds 500
$playlist=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object{$_.Current.Name -like 'Fixture playlist*' -and $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button}|Select-Object -First 1
if(-not $playlist){throw 'Playlist missing'}
$playlist.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Find-Named 'Pin to sidebar'|Out-Null;Invoke-Name 'Pin to sidebar'
Assert-FixturePlaylistPin $true
Invoke-Name 'Home';Start-Sleep -Milliseconds 400
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('fixture')
$option=Find-QuerySuggestion 'fixture'
$selection=$option.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
if($selection.Current.IsSelected){throw 'New suggestion unexpectedly selected'}
$option.SetFocus();$selection.Select();Start-Sleep -Milliseconds 200
$selected=$selection.Current.IsSelected
if(-not $selected){throw 'UIA-selected active suggestion has no selected state'}
$list=Find-Named 'Search suggestions'
$selectedItems=$list.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern).Current.GetSelection()
if($selectedItems.Count -ne 1 -or $selectedItems[0].Current.Name -ne 'fixture'){throw 'List selection does not report active suggestion'}
$combo=Find-Named 'Music search'
# The managed facade predates ControllerFor; reuse the native-property route from live-status.ps1.
Add-Type -ReferencedAssemblies UIAutomationClient,UIAutomationTypes @'
using System;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows.Automation;
public static class SuggestionRelations {
 [DllImport("UIAutomationCore.dll")] static extern int UiaGetPropertyValue(IntPtr node,int property,[MarshalAs(UnmanagedType.Struct)] out object value);
 public static int ControlledCount(AutomationElement element) {
  var handle=(SafeHandle)typeof(AutomationElement).GetField("_hnode",BindingFlags.Instance|BindingFlags.NonPublic).GetValue(element);
  object value; Marshal.ThrowExceptionForHR(UiaGetPropertyValue(handle.DangerousGetHandle(),30104,out value));
  GC.KeepAlive(element);
  var nodes=value as Array;
  return nodes==null ? 0 : nodes.Length;
 }
}
'@
$controlledCount=[SuggestionRelations]::ControlledCount($combo)
if($controlledCount -ne 1){throw "Search combo controls $controlledCount nodes, expected its suggestions list"}
$expanded=$combo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Current.ExpandCollapseState.ToString()
if($expanded -ne 'Expanded'){throw 'Search combo not expanded'}
$all=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition))
$row=$all|Where-Object{$_.Current.ControlType -eq [System.Windows.Automation.ControlType]::ListItem -and $_.Current.Name -like 'Fixture playlist*'}|Select-Object -First 1
if(-not $row){throw 'Playlist suggestion missing'}
$bounds=$row.Current.BoundingRectangle
$pt=[SliceWindow+Point]::new();$pt.x=[int]($bounds.Left+100);$pt.y=[int]($bounds.Top+$bounds.Height/2)
[void][SliceWindow]::ScreenToClient($hwnd,[ref]$pt)
$point=[IntPtr](($pt.y -shl 16) -bor ($pt.x -band 65535))
[void][SliceWindow]::SendMessage($hwnd,0x204,[IntPtr]2,$point)
[void][SliceWindow]::SendMessage($hwnd,0x205,[IntPtr]0,$point)
$unpin=Find-Named 'Unpin from sidebar'
$unpin.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Start-Sleep -Milliseconds 400
Assert-FixturePlaylistPin $false
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('fixture')
Find-QuerySuggestion 'fixture'|Out-Null
$buttons=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Suggestion actions'))))
if($buttons.Count -ne 2){throw 'Expected two suggestion menu buttons'}
$buttons[1].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
Find-Named 'Pin to sidebar'|Out-Null;Invoke-Name 'Pin to sidebar'
Assert-FixturePlaylistPin $true
# Accept a query to check collapsed state, then the caller reopens suggestions.
$edit.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('fixture')
Invoke-Suggestion (Find-QuerySuggestion 'fixture')
Start-Sleep -Milliseconds 400
$collapsed=(Find-Named 'Music search').GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Current.ExpandCollapseState.ToString()
if($collapsed -ne 'Collapsed'){throw 'Search combo did not collapse on acceptance'}
@{selection_item=$true;active_is_selected=$selected;selection_container=$true;expanded=$expanded;collapsed=$collapsed;controls_count=$controlledCount;already_pinned_label='Unpin from sidebar';right_click_menu=$true;pin_update_label='Pin to sidebar';uia_ellipsis=$true}|ConvertTo-Json|Set-Content "$profile/suggestion-result.json"
