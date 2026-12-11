# Invoked only inside slice.ps1's owned-process try/finally.
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function Invoke-Browse($prefix) {
 $deadline=[DateTime]::UtcNow.AddSeconds(8)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $all=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
  foreach($node in $all){
   if($node.Current.Name -like $prefix -and -not $node.Current.IsOffscreen -and $node.Current.IsEnabled){
    $pattern=$null
    if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke();Start-Sleep -Milliseconds 650;return}
    if($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select();Start-Sleep -Milliseconds 650;return}
    # Redesign r2: Library tabs are toggle buttons (pressed = current tab).
    if($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle();Start-Sleep -Milliseconds 650;return}
   }
  }
  Start-Sleep -Milliseconds 100
 }while([DateTime]::UtcNow -lt $deadline)
 @($all|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;offscreen=$_.Current.IsOffscreen}})|ConvertTo-Json|Set-Content "$profile\missing-uia.json"
 throw "Missing browse action: $prefix"
}
function Capture-Page($page){
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 350
  $dpi=[SliceWindow]::GetDpiForWindow($hwnd)
  if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,$(if($dpi -eq 168){1600}else{1000}),0x14)
   Start-Sleep -Milliseconds 350;Capture "$Frontend-$page-$dpi-$width"
  }
 }
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 350
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14);Start-Sleep -Milliseconds 350
}
if($Frontend -eq 'gpui') {
 . "$PSScriptRoot/live-status.ps1"
 $liveListener=[LiveStatus]::Start([System.Windows.Automation.AutomationElement]::FromHandle($hwnd))
}
try {
Capture-Page 'home'
Invoke-Browse 'Library';Capture-Page 'library'
Invoke-Browse 'Fixture playlist*';Capture-Page 'playlist'
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$header=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object{$_.Current.Name -eq 'Fixture playlist' -and -not $_.Current.IsOffscreen}
if(@($header).Count -eq 0){throw 'Playlist header has no readable UIA name'}

Invoke-Browse 'Pin to sidebar'
Invoke-Browse 'Home'
if($Frontend -eq 'gpui'){
 $opener=Get-ShellNavigationOpener $hwnd
 Invoke-ShellMenuItem $p $hwnd $opener $opener 'Fixture playlist'
 Start-Sleep -Milliseconds 650
}else{
 Invoke-Browse 'Fixture playlist'
}
Invoke-Browse 'Unpin'
Invoke-Browse 'Library';Invoke-Browse 'Albums';Invoke-Browse 'After hours*'
Capture 'album'
if($Frontend -eq 'gpui'){
 $bounds=[SliceWindow+Rect]::new()
 if(-not [SliceWindow]::GetWindowRect($hwnd,[ref]$bounds)){throw 'Missing owned navigation window bounds'}
 $narrowWidth=[int](900*[SliceWindow]::GetDpiForWindow($hwnd)/96)
 $height=$bounds.bottom-$bounds.top
 try {
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,0,0,$narrowWidth,$height,0x16)
  $null=Wait-ShellUiaNode $hwnd 'Navigation options' ([System.Windows.Automation.ControlType]::Button)
  Invoke-ShellHistory $p $hwnd 'Back';Start-Sleep -Milliseconds 650
  Invoke-ShellHistory $p $hwnd 'Forward';Start-Sleep -Milliseconds 650
 }finally{
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,0,0,($bounds.right-$bounds.left),$height,0x16)
 }
 Start-Sleep -Milliseconds 350
 Invoke-ShellHistory $p $hwnd 'Back';Start-Sleep -Milliseconds 650
 Invoke-ShellHistory $p $hwnd 'Forward';Start-Sleep -Milliseconds 650
}else{
 Invoke-Browse 'Back';Invoke-Browse 'Forward'
}
Invoke-Browse 'Library';Invoke-Browse 'Artists';Invoke-Browse 'Fixture artist*';Capture-Page 'artist'
Invoke-Browse 'Library';Invoke-Browse 'History';Capture 'history'
Invoke-Browse 'Library';Invoke-Browse 'Playlists';Invoke-Browse 'Empty playlist*';Capture 'empty'
if($Frontend -eq 'gpui'){
 $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
 $emptyNode=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'No items to show.')))
 Assert-LiveStatus $emptyNode 1
}

Invoke-Browse 'Library';Invoke-Browse 'Failed playlist*';Capture 'offline'
if($Frontend -eq 'gpui') {
 $offline=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,"You're offline.")))
 Assert-LiveStatus $offline 1
}
Invoke-Browse 'Library';Invoke-Browse 'Failure state playlist*';Capture 'failed'
if($Frontend -eq 'gpui') {
 $statuses=@([System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition))
 $assertive=@($statuses|Where-Object {[LiveStatus]::Setting($_) -eq 2})
 if($assertive.Count -eq 0){throw 'No assertive failure status'}
 Assert-LiveStatus $assertive[0] 2
}
Invoke-Browse 'Refresh';Capture 'retried'
Invoke-Browse 'Library';Invoke-Browse 'Fixture playlist*'
if($Frontend -eq 'gpui'){
 $r=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
 $point=[IntPtr]((($r.top+600) -shl 16) -bor (($r.left+400) -band 65535))
 function Page-Nodes { [System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) }
 function Read-Anchor { @(Page-Nodes | Where-Object { $_.Current.Name -like 'Fixture track *  *' -and -not $_.Current.IsOffscreen } | Sort-Object { $_.Current.BoundingRectangle.Top }) | Select-Object -First 1 }
 $loading=$false
 for($i=0;$i -lt 160;$i++){
  [void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr](-120 -shl 16),$point);Start-Sleep -Milliseconds 30
  if(@(Page-Nodes|Where-Object{$_.Current.Name -eq 'Loading more…'}).Count){$loading=$true;break}
 }
 if(-not $loading){throw 'No native loading-more state'}
 Assert-LiveStatus (@(Page-Nodes|Where-Object{$_.Current.Name -eq 'Loading more…'})[0]) 1
 $beforeAnchor=Read-Anchor;$beforeName=$beforeAnchor.Current.Name
 $deadline=[DateTime]::UtcNow.AddSeconds(10)
 do {Start-Sleep -Milliseconds 100;$busy=@(Page-Nodes|Where-Object{$_.Current.Name -eq 'Loading more…'}).Count}while($busy -and [DateTime]::UtcNow -lt $deadline)
 $afterAnchor=Read-Anchor;$afterName=$afterAnchor.Current.Name
 @{before=$beforeName;after=$afterName;loading_seen=$loading}|ConvertTo-Json|Set-Content "$profile\anchor-result.json"
 if($busy -or $beforeName -ne $afterName){throw 'Native append moved the visible identity anchor'}
 Capture 'paginated'
 $logs=(Get-ChildItem "$profile\data\logs\*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n"
 if($logs -notmatch 'GPUI append applied'){throw 'No native append evidence'}
}
@{frontend=$Frontend;destinations=@('Home','Library','playlist','album','artist','History');pins=$true;back_forward=$true;empty_retry=$true;pagination=($Frontend -eq 'gpui');input='UIA Invoke/SelectionItem and owned-window messages only'}|ConvertTo-Json -Depth 4|Set-Content "$profile\navigation-result.json"

} finally {
 if($Frontend -eq 'gpui') {
  [LiveStatus]::Stop()
  @{listener=$liveListener;events=@([LiveStatus]::Events.ToArray())}|ConvertTo-Json -Depth 4|Set-Content "$profile\live-events.json"
 }
}
if($Frontend -eq 'gpui' -and $liveListener -eq 'listening' -and [LiveStatus]::Events.Count -eq 0){throw 'No live-region events observed'}
