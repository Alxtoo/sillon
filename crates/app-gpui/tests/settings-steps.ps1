# Owned by slice.ps1: UIA and messages only, fixture-only, no account or integration service calls.
if(-not $Fixture){throw 'Settings requires offline fixture'}
Add-Type -AssemblyName System.Windows.Forms
[void][SliceWindow]::SetThreadDpiAwarenessContext([IntPtr]::new(-4))
function Settings-Node($name,[switch]$Action) {
 $until=[DateTime]::UtcNow.AddSeconds(8)
 do {
  $ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $nodes=$ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
  foreach($node in $nodes) {
   # Tab selection is a semantic UIA action even when Slint clips the horizontal strip.
   $category=$name -in @('Account','Appearance','Playback & Audio','Audio Studio','Shortcuts','Integrations','History & Library','Extensions','About')
   if($node.Current.IsOffscreen -and -not ($Action -and $category)){
    $r=New-Object SliceWindow+Rect;[void][SliceWindow]::GetWindowRect($hwnd,[ref]$r)
    $point=[IntPtr]((($r.top+350) -shl 16) -bor (($r.right-150) -band 65535))
    [void][SliceWindow]::SendMessage($hwnd,0x20A,[IntPtr](-120 -shl 16),$point)
    continue
   }
   if(-not $Action){return $node}
   foreach($pattern in $node.GetSupportedPatterns()) { if($pattern.ProgrammaticName -match 'InvokePattern|TogglePattern|SelectionItemPattern'){return $node} }
  }
  Start-Sleep -Milliseconds 80
 } while([DateTime]::UtcNow -lt $until)
 $ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{@{name=$_.Current.Name;type=$_.Current.ControlType.ProgrammaticName;offscreen=$_.Current.IsOffscreen}}|ConvertTo-Json|Set-Content "$profile/settings-missing.json"
 Capture 'settings-missing'; throw "Missing settings node $name"
}
function Settings-Invoke($name) {
 $node=Settings-Node $name -Action;$pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select()}
 else{throw "No settings action $name"}
 Start-Sleep -Milliseconds 250
}
function Settings-On($name,$expected) {
 $node=Settings-Node $name -Action
 $actual=$node.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq [System.Windows.Automation.ToggleState]::On
 if($actual -ne $expected){throw "Unexpected toggle $name = $actual"}
}
function Settings-Log { (Get-ChildItem "$profile/data/logs/*.log"|ForEach-Object{Get-Content $_.FullName -Raw}) -join "`n" }
function First-Frame($theme,$accent,$density,$scale,$motion) {
 $logs=Settings-Log
 $starts=[regex]::Matches($logs,'GPUI appearance installed before window creation')
 $frames=[regex]::Matches($logs,'[^\r\n]*GPUI frame state[^\r\n]*')
 $install=$starts[$starts.Count-1].Index
 $frame=@($frames|Where-Object{$_.Index -gt $install})[0]
 $present=$logs.IndexOf('GPUI first Presented',$install)
 if(-not $frame -or $present -lt $frame.Index){throw 'No observed render after theme installation and before first Presented'}
 foreach($part in @("theme=$theme","accent=$accent","density=$density","text_scale=$scale","reduced_motion=$motion")){if(-not $frame.Value.Contains($part)){throw "Wrong first frame: $part"}}
 $volume=Read-ShellVolume $p $hwnd
 if($volume -gt 5 -or $volume -lt 0){throw 'Unsafe startup volume'}
 @{theme=$theme;accent=$accent;density=$density;scale=$scale;reduced_motion=$motion;volume=$volume;first_frame=$frame.Value;install_before_render=$true;render_before_present=$true}|ConvertTo-Json -Compress|Add-Content "$profile/first-frame.jsonl"
}
if($FirstFrame){First-Frame 'midnight' 'iris' 'Compact' 120 'true'}
function Settings-Find($name) {
 [System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
}
# GPUI's UIA Invoke is a click at the node's centre, which does nothing on a tab the narrow strip
# clips. Reveal it as a pointer user would: wheel over the strip until the tab is fully painted.
function Category-Reveal($section) {
 for($i=0;$i -lt 60;$i++){
  $tab=(Settings-Node $section -Action).Current.BoundingRectangle
  $panel=@([System.Windows.Automation.AutomationElement]::FromHandle($hwnd).FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object{$_.Current.Name -like 'Settings: *'})
  if($panel.Count -ne 1){throw 'Settings panel group not found'}
  $box=$panel[0].Current.BoundingRectangle
  # Side layout lists every category beside the panel; the narrow strip sits above it, as wide.
  if($tab.Bottom -gt $box.Top -or ($tab.Left -ge $box.Left -and $tab.Right -le $box.Right)){return}
  $delta=if($tab.Left -lt $box.Left){120}else{-120}
  $point=[IntPtr](([int]($tab.Top+$tab.Height/2) -shl 16) -bor ([int](($box.Left+$box.Right)/2) -band 65535))
  [void][SliceWindow]::PostMessage($hwnd,0x20A,[IntPtr]($delta -shl 16),$point);Start-Sleep -Milliseconds 120
 }
 Capture 'settings-category-hidden';throw "Category $section could not be revealed"
}
# Content unique to each P11.5d section, present in both frontends.
$sectionMarkers=@{'Audio Studio'='Equalizer preset name';'Shortcuts'="Allow global shortcuts (work when the app isn't focused)";'Extensions'='Open extensions folder'}
if($Frontend -eq 'gpui'){$sectionMarkers['Audio Studio']='Equalizer bands'}
function Assert-Section($section) {
 $until=[DateTime]::UtcNow.AddSeconds(5)
 do {
  $ok=$true
  if($Frontend -eq 'gpui' -and -not (Settings-Find "Settings: $section")){$ok=$false}
  foreach($other in $sectionMarkers.Keys){
   $shown=[bool](Settings-Find $sectionMarkers[$other])
   if($sectionMarkers.ContainsKey($section) -and $shown -ne ($other -eq $section)){$ok=$false}
  }
  if($ok){return}
  Start-Sleep -Milliseconds 100
 } while([DateTime]::UtcNow -lt $until)
 Capture 'settings-wrong-section';throw "Selected settings section is not $section"
}
Settings-Invoke 'Settings'
if($SettingsGallery){
 foreach($screen in [System.Windows.Forms.Screen]::AllScreens){
  [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1280,1000,0x14)
  Start-Sleep -Milliseconds 350;$dpi=[SliceWindow]::GetDpiForWindow($hwnd)
  if($dpi -notin @(96,168)){continue}
  foreach($width in @(900,1280)){
   [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,([Math]::Min($screen.WorkingArea.Height-50,1500)),0x14)
   # The P11.5d seed gallery covers only the sections that slice changed.
   $sections=if($P115dSeed){@('Audio Studio','Shortcuts','Extensions')}else{@('Account','Appearance','Playback & Audio','Audio Studio','Shortcuts','Integrations','History & Library','Extensions','About')}
   foreach($section in $sections){
    # Slint omits fully clipped tabs from UIA: select at a wide layout, then capture the requested
    # width. GPUI selects at the requested width, revealing the tab in the strip first.
    if($Frontend -eq 'slint'){
     [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),1800,([Math]::Min($screen.WorkingArea.Height-50,1500)),0x14)
     Start-Sleep -Milliseconds 200
    } else {Category-Reveal $section}
    Settings-Invoke $section
    [void][SliceWindow]::SetWindowPos($hwnd,[IntPtr]0,($screen.WorkingArea.X+30),($screen.WorkingArea.Y+30),$width,([Math]::Min($screen.WorkingArea.Height-50,1500)),0x14)
    Start-Sleep -Milliseconds 200
    Assert-Section $section
    $tag="$Frontend-$($section.Replace(' ','-').Replace('&','and'))-$width-$dpi"
    Capture $tag
    @{file="$profile/$tag.png";section=$section;frontend=$Frontend;width=$width;dpi=$dpi;selected_verified=$section}|ConvertTo-Json -Compress|Add-Content "$profile/settings-captures.jsonl"
   }
  }
 }
 @{gallery=$true;frontend=$Frontend}|ConvertTo-Json|Set-Content "$profile/settings-result.json"
 return
}
Settings-Invoke 'Appearance'
Settings-Invoke 'Graphite';Settings-On 'Graphite' $true
Settings-Invoke 'sage';Settings-On 'sage' $true
Settings-Invoke 'Compact';Settings-On 'Compact' $true
Settings-Invoke '110 %';Settings-On '110 %' $true;Settings-Invoke 'Reduced'
Capture 'settings-live'
Settings-Invoke 'Playback & Audio';Settings-Invoke 'Loudness normalization';Settings-On 'Loudness normalization' $false
Start-Sleep -Milliseconds 900
$config=Get-Content "$profile/config/config.toml" -Raw
foreach($text in @('theme = "graphite"','accent = "sage"','density = "compact"','text_scale = 110','normalization = false')){if(-not $config.Contains($text)){throw "Missing persisted $text"}}
Remember-Descendants
Close-OwnedWindow $p $hwnd
if(-not $p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw 'First settings run did not exit cleanly'}
$p=Start-Process (Join-Path $Package 'ytm-revamped-gpui.exe') -ArgumentList @('--profile',$profile) -WorkingDirectory $profile -WindowStyle Normal -PassThru -RedirectStandardOutput "$profile/relaunch.stdout" -RedirectStandardError "$profile/relaunch.stderr";$null=$p.Handle;$started=$p.StartTime
$hwnd=[IntPtr]::Zero
for($i=0;$i -lt 200;$i++){$hwnd=[SliceWindow]::Find($p.Id);if($hwnd -ne [IntPtr]::Zero){break};if($p.HasExited){throw 'Relaunch exited'};Start-Sleep -Milliseconds 30}
if($hwnd -eq [IntPtr]::Zero){throw 'Relaunch window missing'}
$ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$null=Read-ShellVolume $p $hwnd;Capture 'relaunch-earliest-uia'
Start-Sleep -Milliseconds 500
First-Frame 'graphite' 'sage' 'Compact' 110 'true'
Settings-Invoke 'Settings';Settings-Invoke 'Appearance'
foreach($name in @('Graphite','sage','Compact','110 %')){Settings-On $name $true}
Settings-Invoke 'Playback & Audio';Settings-On 'Loudness normalization' $false
@{live=$true;persistence=$true;first_frame=$true;normalization=$false;no_service_actions=$true}|ConvertTo-Json|Set-Content "$profile/settings-result.json"
