Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class SliceWindow {
 [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access,bool inherit,uint id);
 [DllImport("kernel32.dll")] static extern int GetThreadDescription(IntPtr thread,out IntPtr description);
 [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
 [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr memory);
 public static string ThreadDescription(int id) {
  var h=OpenThread(0x0800,false,(uint)id);if(h==IntPtr.Zero)return "unavailable";
  try {IntPtr text;if(GetThreadDescription(h,out text)<0)return "unavailable";try{return Marshal.PtrToStringUni(text);}finally{LocalFree(text);}}finally{CloseHandle(h);}
 }
 public delegate bool EnumProc(IntPtr h,IntPtr d);
 [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p,IntPtr d);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out uint p);
 [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h,System.Text.StringBuilder s,int n);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int mode);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int w,int height,uint flags);
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetWindowDpiAwarenessContext(IntPtr h);
 [DllImport("user32.dll")] public static extern bool AreDpiAwarenessContextsEqual(IntPtr a,IntPtr b);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr h);
 [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h,System.Text.StringBuilder s,int n);
 public static IntPtr Titled(int pid,string title) {IntPtr result=IntPtr.Zero;EnumWindows((h,d)=>{uint owner;GetWindowThreadProcessId(h,out owner);var s=new System.Text.StringBuilder(256);GetWindowText(h,s,256);if(owner==pid&&s.ToString().Contains(title)&&IsWindowVisible(h)){result=h;return false;}return true;},IntPtr.Zero);return result;}
 [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point p);
 [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h,uint f);
 [DllImport("user32.dll")] public static extern bool RegisterHotKey(IntPtr h,int id,uint modifiers,uint key);
 [DllImport("user32.dll")] public static extern bool UnregisterHotKey(IntPtr h,int id);
 public struct Point {public int x,y;}
 [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h,ref Point p);
 public struct Rect {public int left,top,right,bottom;}
 public static IntPtr Find(int pid) {IntPtr result=IntPtr.Zero;EnumWindows((h,d)=>{uint owner;GetWindowThreadProcessId(h,out owner);var s=new System.Text.StringBuilder(256);GetClassName(h,s,256);var title=new System.Text.StringBuilder(256);GetWindowText(h,title,256);if(owner==pid&&s.ToString()=="Zed::Window"&&!title.ToString().Contains("Mini")&&IsWindowVisible(h)){result=h;return false;}return true;},IntPtr.Zero);return result;}
 public static IntPtr Mini(int pid) {IntPtr result=IntPtr.Zero;EnumWindows((h,d)=>{uint owner;GetWindowThreadProcessId(h,out owner);var s=new System.Text.StringBuilder(256);GetClassName(h,s,256);var title=new System.Text.StringBuilder(256);GetWindowText(h,title,256);if(owner==pid&&s.ToString()=="Zed::Window"&&title.ToString()=="Mini player"&&IsWindowVisible(h)){result=h;return false;}return true;},IntPtr.Zero);return result;}
}
'@
# Close an owned top-level window: WM_CLOSE only for a visible Zed::Window of that exact PID
# (hidden GPUI platform HWNDs hang on WM_CLOSE); any other class (Slint) via UIA WindowPattern.
function Close-OwnedWindow($p, [IntPtr]$h) {
 if ($p.HasExited -or $h -eq [IntPtr]::Zero) { return }
 $owner = [uint32]0; [void][SliceWindow]::GetWindowThreadProcessId($h, [ref]$owner)
 if ($owner -ne $p.Id) { throw "Refusing to close HWND $h not owned by PID $($p.Id)" }
 if (-not [SliceWindow]::IsWindowVisible($h)) { [void][SliceWindow]::ShowWindow($h, 4) }
 $class = New-Object Text.StringBuilder 256; [void][SliceWindow]::GetClassName($h, $class, 256)
 if ($class.ToString() -eq 'Zed::Window') {
  [void][SliceWindow]::PostMessage($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
 } else {
  [System.Windows.Automation.AutomationElement]::FromHandle($h).GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Close()
 }
}

function Find-ShellUiaNode($Root, [string]$Name, $ControlType, [switch]$Action) {
 $element=[System.Windows.Automation.AutomationElement]
 $condition=if($ControlType){
  New-Object System.Windows.Automation.PropertyCondition($element::ControlTypeProperty,$ControlType)
 }elseif(-not [System.Management.Automation.WildcardPattern]::ContainsWildcardCharacters($Name)){
  New-Object System.Windows.Automation.PropertyCondition($element::NameProperty,$Name)
 }else{
  [System.Windows.Automation.Condition]::TrueCondition
 }
 $found=@($Root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)|Where-Object{
  $_.Current.Name -clike $Name -and -not $_.Current.IsOffscreen -and
   (-not $Action -or ($_.Current.IsEnabled -and @($_.GetSupportedPatterns()|Where-Object {
    $_ -in @([System.Windows.Automation.InvokePattern]::Pattern,[System.Windows.Automation.TogglePattern]::Pattern)
   }).Count))
 })
 if($found.Count -gt 1){throw "Ambiguous shell UIA control: $Name"}
 if($found.Count){return $found[0]}
}

function Wait-ShellUiaNode([IntPtr]$Window, [string]$Name, $ControlType) {
 $deadline=[DateTime]::UtcNow.AddSeconds(5)
 do {
  $root=[System.Windows.Automation.AutomationElement]::FromHandle($Window)
  $node=Find-ShellUiaNode $root $Name $ControlType
  if($node){return $node}
  Start-Sleep -Milliseconds 50
 }while([DateTime]::UtcNow -lt $deadline)
 throw "Missing shell UIA control: $Name"
}

function Invoke-ShellUiaNode($Node) {
 if(-not $Node.Current.IsEnabled){throw "Disabled shell UIA control: $($Node.Current.Name)"}
 $pattern=$null
 if($Node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($Node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 # Disclosure openers (Account, Playback options) may expose only ExpandCollapse.
 elseif($Node.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)){$pattern.Expand()}
 else{throw "Missing Invoke, Toggle or ExpandCollapse: $($Node.Current.Name)"}
}

function Wait-ShellPopupClosed($Process, [IntPtr]$Window, [string]$Title, $ControlType) {
 $deadline=[DateTime]::UtcNow.AddSeconds(5)
 do {
  if($Process.HasExited -or -not [SliceWindow]::IsWindowVisible($Window)){return}
  $root=[System.Windows.Automation.AutomationElement]::FromHandle($Window)
  if(-not (Find-ShellUiaNode $root $Title $ControlType)){return}
  Start-Sleep -Milliseconds 50
 }while([DateTime]::UtcNow -lt $deadline)
 throw "Shell popup stayed open: $Title"
}

function Close-ShellPopup($Process, [IntPtr]$Window, [string]$Title, $ControlType) {
 if($Process.HasExited -or -not [SliceWindow]::IsWindowVisible($Window)){return}
 $root=[System.Windows.Automation.AutomationElement]::FromHandle($Window)
 if(-not (Find-ShellUiaNode $root $Title $ControlType)){return}
 if([SliceWindow]::Find($Process.Id) -ne $Window){throw 'Escape target is not the owned GPUI main window'}
 # The GPUI message pump handles keyboard input before window message dispatch.
 if(-not [SliceWindow]::PostMessage($Window,0x100,[IntPtr]27,[IntPtr]1)){throw 'Could not queue owned Escape down'}
 if(-not [SliceWindow]::PostMessage($Window,0x101,[IntPtr]27,[IntPtr]::new(0xC0000001))){throw 'Could not queue owned Escape up'}
 Wait-ShellPopupClosed $Process $Window $Title $ControlType
}

function Use-ShellPopup($Process, [IntPtr]$Window, [string]$Opener, [string]$Title, $ControlType, [scriptblock]$Action) {
 if($Process.HasExited -or [SliceWindow]::Find($Process.Id) -ne $Window){throw 'Popup opener is not in the owned GPUI main window'}
 $button=Wait-ShellUiaNode $Window $Opener ([System.Windows.Automation.ControlType]::Button)
 Invoke-ShellUiaNode $button
 try {
  $popup=Wait-ShellUiaNode $Window $Title $ControlType
  & $Action $popup
 }finally{
  Close-ShellPopup $Process $Window $Title $ControlType
 }
}

function Invoke-ShellMenuItem($Process, [IntPtr]$Window, [string]$Opener, [string]$Title, [string]$Name) {
 $menuType=[System.Windows.Automation.ControlType]::Menu
 Use-ShellPopup $Process $Window $Opener $Title $menuType {
  param($menu)
  $item=Find-ShellUiaNode $menu $Name -Action
  if(-not $item){throw "Missing shell menu action: $Name"}
  Invoke-ShellUiaNode $item
  Wait-ShellPopupClosed $Process $Window $Title $menuType
 }
}

# Redesign r2: the "More playback options" menu became the Now Playing column's "Playback options"
# button and panel (AccessKit Dialog = UIA Window). The column exists from 800 DIP wide.
function Use-ShellPlaybackOptions($Process, [IntPtr]$Window, [scriptblock]$Action) {
 Use-ShellPopup $Process $Window 'Playback options' 'Playback options' ([System.Windows.Automation.ControlType]::Window) $Action
}

# Invokes a panel action, e.g. 'Open mini player'; Shuffle/Repeat segments leave the panel open
# and Use-ShellPopup closes it with Escape.
function Invoke-ShellPlaybackOption($Process, [IntPtr]$Window, [string]$Name) {
 Use-ShellPlaybackOptions $Process $Window {
  param($panel)
  $item=Find-ShellUiaNode $panel $Name -Action
  if(-not $item){throw "Missing playback option: $Name"}
  Invoke-ShellUiaNode $item
 }
}

function Use-ShellVolume($Process, [IntPtr]$Window, [scriptblock]$ReadOrChange) {
 $sliderType=[System.Windows.Automation.ControlType]::Slider
 $root=[System.Windows.Automation.AutomationElement]::FromHandle($Window)
 # Redesign r2: the Now Playing column carries the volume slider inline whenever it is shown.
 if((Find-ShellUiaNode $root 'Volume' $sliderType) -or (Find-ShellUiaNode $root 'Close Now Playing' ([System.Windows.Automation.ControlType]::Button))){
  & $ReadOrChange (Wait-ShellUiaNode $Window 'Volume' $sliderType)
  return
 }
 # AccessKit maps Dialog to UIA Window.
 Use-ShellPopup $Process $Window 'Volume' 'Volume' ([System.Windows.Automation.ControlType]::Window) {
  param($popup)
  $slider=Find-ShellUiaNode $popup 'Volume' $sliderType
  if(-not $slider){throw 'Volume dialog has no visible slider'}
  & $ReadOrChange $slider $popup
 }
}

function Read-ShellVolume($Process, [IntPtr]$Window) {
 Use-ShellVolume $Process $Window {
  param($slider)
  $slider.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern).Current.Value
 }
}

function Invoke-ShellQueue([IntPtr]$Window) {
 Invoke-ShellUiaNode (Wait-ShellUiaNode $Window 'Up next, *. Toggle queue' ([System.Windows.Automation.ControlType]::Button))
}

function Get-ShellNavigationOpener([IntPtr]$Window) {
 $root=[System.Windows.Automation.AutomationElement]::FromHandle($Window)
 $buttonType=[System.Windows.Automation.ControlType]::Button
 foreach($label in @('Navigation options','Pinned playlists')){
  if(Find-ShellUiaNode $root $label $buttonType){return $label}
 }
}

function Invoke-ShellHistory($Process, [IntPtr]$Window, [string]$Name) {
 if((Get-ShellNavigationOpener $Window) -eq 'Navigation options'){
  Invoke-ShellMenuItem $Process $Window 'Navigation options' 'Navigation options' $Name
 }else{
  Invoke-ShellUiaNode (Wait-ShellUiaNode $Window $Name ([System.Windows.Automation.ControlType]::Button))
 }
}
