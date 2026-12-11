if(-not $Fixture){throw 'Local fake extension probe requires offline fixture'}
function Ext-Node($name) {
 $deadline=[DateTime]::UtcNow.AddSeconds(8)
 do {
  $script:ui=[System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
  $node=$ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants,(New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,$name)))
  if($node){return $node};Start-Sleep -Milliseconds 80
 }while([DateTime]::UtcNow -lt $deadline)
 throw "Missing extension control $name"
}
function Ext-Action($name){
 $node=Ext-Node $name;$pattern=$null
 if($node.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
 elseif($node.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){$pattern.Select()}
 else{throw "No extension action for $name"}
 Start-Sleep -Milliseconds 200
}

Ext-Action 'Settings';Ext-Action 'Extensions'
if(-not $ExtensionPersisted) {
 # Slint's switch is named without the version.
 Ext-Action $(if($Frontend -eq 'slint'){'Enable Audit permissions'}else{'Enable Audit permissions 1'})
 $confirm=Ext-Node 'Confirm enable'
 $consent=@($ui.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|ForEach-Object{$_.Current.Name})
 $consent|ConvertTo-Json|Set-Content "$profile\extension-consent-uia.json" -Encoding UTF8
 $disclosure=@($consent|Where-Object{$_ -like 'Extensions are separate programs*'})
 if($disclosure.Count -ne 1){throw 'Missing complete program/trust disclosure'}
 foreach($phrase in @('Extensions are separate programs that run on your PC.', 'Only enable ones you trust.', "see what's playing", 'see playback state', 'see playback position', 'read the queue', 'control playback', 'add songs to the queue')) {
  if(-not $disclosure[0].Contains($phrase)){throw "Missing capability disclosure: $phrase"}
 }
 if($confirm.Current.IsOffscreen -or (Ext-Node 'Cancel extension enable').Current.IsOffscreen){throw 'New consent actions were not revealed'}
 Capture 'extension-consent'
 Ext-Action 'Confirm enable'
}
$deadline=[DateTime]::UtcNow.AddSeconds(8)
do {
 $marker=Test-Path "$profile\config\extensions\audit-permissions\audit-started.txt"
 if($marker){break};Start-Sleep -Milliseconds 80
}while([DateTime]::UtcNow -lt $deadline)
if(-not $marker){throw 'Local fake extension never initialized'}
$null=Ext-Node 'Running'
$null=Ext-Node 'Audit capability disclosure'
$null=Ext-Node 'Only enable extensions you trust.'
Capture 'extension-running'
Remember-Descendants
@{persisted=$ExtensionPersisted.IsPresent;initialized=$marker;status='Running';complete_disclosure=(-not $ExtensionPersisted);volume=3}|ConvertTo-Json|Set-Content "$profile\extension-result.json"
