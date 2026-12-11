Assert-AccountAction $false
# Runs only inside slice.ps1's owned-process try/finally, with its synthetic profile.
$nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
function Read-A11yNodes($elements) {
 $elements|ForEach-Object{[pscustomobject]@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;focusable=$_.Current.IsKeyboardFocusable;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}}
}
$records=@(Read-A11yNodes $nodes)
$records|ConvertTo-Json -Depth 5|Set-Content "$profile\uia-start.json"
foreach($name in @('Home','Library','Refresh','Sign in','Mute','Previous','Play','Next','After hours  Album • Fixture collection','Fixture track 0  Synthetic silence • Fixture album')){
 $entry=@($records|Where-Object{$_.name -eq $name -and $_.patterns -contains 'InvokePatternIdentifiers.Pattern'})
 if($entry.Count -eq 0){throw "Missing named Invoke control: $name"}
}
$queue=Find-ShellUiaNode $ui 'Up next, *. Toggle queue' ([System.Windows.Automation.ControlType]::Button)
if(-not $queue -or -not $queue.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)){throw 'Missing named Invoke control for Up next'}
function Read-A11yPopup($popup) {
 Read-A11yNodes ($popup.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition))
}
function Assert-A11yInvoke($root,[string]$name) {
 $node=Find-ShellUiaNode $root $name -Action
 if(-not $node -or -not $node.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)){throw "Missing named Invoke control: $name"}
}
function Assert-A11yToggle($root,[string]$name,$state) {
 $node=Find-ShellUiaNode $root $name -Action
 if(-not $node -or $node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne $state){throw "Missing $state toggle: $name"}
}
$options=Find-ShellUiaNode $ui 'Playback options' ([System.Windows.Automation.ControlType]::Button)
if(-not $options -or -not $options.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)){throw 'Missing ExpandCollapse disclosure: Playback options'}
# Redesign r2: Shuffle/Repeat are transport toggles (off) and selected segments in the Playback options panel.
foreach($name in @('Shuffle off','Repeat off')){Assert-A11yToggle $ui $name ([System.Windows.Automation.ToggleState]::Off)}
$records+=@(Use-ShellPlaybackOptions $p $hwnd {
 param($panel)
 Assert-A11yInvoke $panel 'Open mini player'
 foreach($name in @('Shuffle: Off','Repeat: Off')){Assert-A11yToggle $panel $name ([System.Windows.Automation.ToggleState]::On)}
 foreach($name in @('Shuffle: Random','Repeat: All')){Assert-A11yToggle $panel $name ([System.Windows.Automation.ToggleState]::Off)}
 Read-A11yPopup $panel
})
$prefixes=@('Open Now Playing','Settings')
$navigationOpener=Get-ShellNavigationOpener $hwnd
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
$rect=[SliceWindow+Rect]::new()
if(-not [SliceWindow]::GetWindowRect($hwnd,[ref]$rect)){throw 'Missing owned accessibility window bounds'}
$widthDip=96*($rect.right-$rect.left)/[SliceWindow]::GetDpiForWindow($hwnd)
if($widthDip -ge 1200){
 $prefixes+=@('Back','Forward')
}elseif($navigationOpener -eq 'Navigation options'){
 $prefixes+='Navigation options'
}elseif(@($nodes|Where-Object{$_.Current.Name -like 'Back*' -or $_.Current.Name -like 'Forward*'}).Count){
 $prefixes+=@('Back','Forward')
}
foreach($prefix in $prefixes){
 $node=@($nodes|Where-Object{$_.Current.Name -like "$prefix*"})
 if($node.Count -ne 1){throw "Missing or ambiguous $prefix control"}
 if($prefix -eq 'Settings' -and -not $node[0].Current.IsEnabled){throw 'Settings destination must be enabled'}
}
# Row hearts legitimately read "Like / unlike: ..." while like state is unknown (P114B-R4-001),
# so the player's like control is selected by its exact name (P114B-R5-001).
$playerLike=@($nodes|Where-Object{$_.Current.Name -eq 'Like — no track playing'})
if($playerLike.Count -ne 1){throw 'Missing or ambiguous player Like control'}
if($playerLike[0].Current.IsEnabled){throw 'Player Like must be disabled with no track playing'}
function Assert-A11yRange($node,[string]$name){
 if(-not $node.Current.IsKeyboardFocusable){throw "Not focusable: $name"}
 $range=$node.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern)
 if($range.Current.Minimum -ne 0 -or $range.Current.Maximum -ne 100 -or $range.Current.IsReadOnly){throw "Invalid range: $name"}
 if($name -eq 'Volume'){$range.SetValue(1)}
}
Assert-A11yRange (Wait-ShellUiaNode $hwnd 'Seek position' ([System.Windows.Automation.ControlType]::Slider)) 'Seek position'
$records+=@(Use-ShellVolume $p $hwnd {
 param($slider,$popup)
 # Inline (redesign r2) volume has no popup; Mute sits beside the slider in the main window.
 Assert-A11yInvoke $(if($popup){$popup}else{$ui}) 'Mute'
 Assert-A11yRange $slider 'Volume'
 if($popup){Read-A11yPopup $popup}
})
$records|ConvertTo-Json -Depth 5|Set-Content "$profile\uia.json"
$buttons=@($records|Where-Object{$_.type -eq 'ControlType.Button'})
if(@($buttons|Where-Object{[string]::IsNullOrWhiteSpace($_.name)}).Count){throw 'Unnamed icon/button'}
Start-Sleep -Milliseconds 200
Assert-SafeVolume
Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album'
Start-Sleep -Milliseconds 700
Invoke-Name 'Pause'
Add-Type -AssemblyName System.Windows.Forms
$shots=@()
foreach($width in @(900,1280)){
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,$width,800,0x14)
 Start-Sleep -Milliseconds 400
 Capture "gpui-$width"
 $rect=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($hwnd,[ref]$rect)
 $shots+=@{file="gpui-$width.png";requested_width=$width;physical_width=$rect.right-$rect.left;physical_height=$rect.bottom-$rect.top;dpi=[SliceWindow]::GetDpiForWindow($hwnd)}
}
foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
 Start-Sleep -Milliseconds 400
 $dpi=[SliceWindow]::GetDpiForWindow($hwnd)
 if($dpi -gt 96){
  Capture "gpui-dpi-$dpi"
  $rect=[SliceWindow+Rect]::new();[void][SliceWindow]::GetWindowRect($hwnd,[ref]$rect)
  $shots+=@{file="gpui-dpi-$dpi.png";requested_width=1280;physical_width=$rect.right-$rect.left;physical_height=$rect.bottom-$rect.top;dpi=$dpi};break
 }
}
$shots|ConvertTo-Json|Set-Content "$profile\gallery.json"
@{buttons=$buttons.Count;named=$true;rangevalue_focusable=2;rows_cards_invoke=$true;volume=1;exit='checked by slice finally'}|ConvertTo-Json|Set-Content "$profile\a11y-result.json"
'Accessible names, Invoke and focusable writable RangeValue passed.'


function Capture-175($surface) {
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 400
  if([SliceWindow]::GetDpiForWindow($hwnd) -eq 168){
   foreach($width in @(900,1280)){
    [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,1800,0x14)
    Start-Sleep -Milliseconds 400; Capture "$surface-175-$width"
   }
   break
  }
 }
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 400
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,1000,0x14)
 Start-Sleep -Milliseconds 400
}
function Assert-NamedText($name) {
 $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
 if($null -eq $node -or $node.Current.IsOffscreen){throw "Missing readable UIA text: $name"}
}

# PR2 surfaces: UIA only, no gain increase, no desktop input.
[void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,1280,900,0x14);Start-Sleep -Milliseconds 500
Invoke-Name 'Open Now Playing'; Start-Sleep -Milliseconds 500
foreach($width in @(900,1280)) {
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,$width,900,0x14)
 Start-Sleep -Milliseconds 400; Capture "now-$width"
}
foreach($text in @('Fixture track 0','Synthetic silence','Fixture album')){Assert-NamedText $text}
Capture-175 'now'
Invoke-Name 'Audio Studio'; Start-Sleep -Milliseconds 400
foreach($width in @(900,1280)) {
 [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,50,50,$width,1000,0x14)
 Start-Sleep -Milliseconds 400; Capture "studio-$width"
}
Capture-175 'studio'
$nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
@($nodes|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;patterns=@($_.GetSupportedPatterns()|ForEach-Object{$_.ProgrammaticName})}})|ConvertTo-Json -Depth 5|Set-Content "$profile\studio-uia.json"
foreach($name in @('Preamp','31 Hz','63 Hz','125 Hz','250 Hz','500 Hz','1 kHz','2 kHz','4 kHz','8 kHz','16 kHz')) {
 # Static text and its slider may share a name; require exactly one actual range control.
 $ranges=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.AndCondition(
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)),
  (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::IsRangeValuePatternAvailableProperty,$true)))))
 if($ranges.Count -ne 1){throw "Expected one named range: $name"}
 $node=$ranges[0]
 if($node.Current.Orientation -ne [System.Windows.Automation.OrientationType]::Vertical){throw "Expected vertical fader: $name"}
 if($node.GetCurrentPropertyValue([System.Windows.Automation.AutomationElement]::IsValuePatternAvailableProperty)){throw "Fader exposes a text value: $name"}
 $range=$node.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern)
 if(-not $node.Current.IsKeyboardFocusable -or $range.Current.Maximum -ne $(if($name -eq 'Preamp'){6}else{12}) -or $range.Current.Minimum -ne -12 -or $range.Current.SmallChange -ne 0.5 -or $range.Current.IsReadOnly){throw "Invalid Studio range $name"}
 if($range.Current.Value -ne 0){throw "Studio fixture must start flat: $name"}
 if($name -eq 'Preamp'){$preampRange=$range;$range.SetValue(-0.5)}
}
Invoke-Name ('Save as'+[char]0x2026);Start-Sleep -Milliseconds 200
Invoke-Name 'Save as';Start-Sleep -Milliseconds 400
Assert-NamedText 'Use a name of 1–40 characters, without control characters.'
Capture 'studio-validation'
$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName}}|ConvertTo-Json|Set-Content "$profile\validation-uia.json"
# P11.5d: Reset is immediate as in Slint. The equalizer is disabled, so returning the
# -0.5 dB preamp to flat changes no audible gain.
Invoke-Name 'Reset to Flat';Start-Sleep -Milliseconds 300;Capture 'reset-immediate'
if($preampRange.Current.Value -ne 0){throw 'UIA Reset failed to restore the preamp to 0 dB'}
if($ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'Reset equalizer')))){throw 'Reset must not ask for confirmation'}
Invoke-Name 'Close Now Playing';Start-Sleep -Milliseconds 200
# Redesign r2: rows have no inline "Track actions" button; the Menu key opens the focused row's menu
# (as slice.ps1 Invoke-PlayNext). Invoking the silent fixture row focuses it; it is paused after the menu.
Invoke-Name 'Fixture track 0  Synthetic silence • Fixture album';Start-Sleep -Milliseconds 700
[void][SliceWindow]::PostMessage($hwnd,0x100,[IntPtr]0x5D,[IntPtr]::Zero);[void][SliceWindow]::PostMessage($hwnd,0x101,[IntPtr]0x5D,[IntPtr]::Zero)
Start-Sleep -Milliseconds 600;Capture 'menu'
$menu=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Menu)))
if($null -eq $menu){throw 'Menu role absent'}
Invoke-Name 'Add to queue';Start-Sleep -Milliseconds 200
Invoke-Name 'Pause';Start-Sleep -Milliseconds 200
@{now_playing=$true;metadata_readable=3;validation_readable=$true;range_maxima_focusability=$true;studio_ranges=11;menu_invoke=$true;reset_immediate=$true;gain_change='preamp -0.5 dB only; EQ stays disabled'}|ConvertTo-Json|Set-Content "$profile\p113b-result.json"

# P11.4a named destinations, headers, pins, states and continuation.
. "$PSScriptRoot/navigation-steps.ps1"
