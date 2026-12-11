param([string]$Package="$env:SILLON_NATIVE_ROOT\p11.5e\pkg",[string]$Name='a11y-1',[switch]$OrganisationFunctionalOnly)
$failed=$false
foreach($scenario in @(@('-smart-dj','-SmartDjScenario'),@('-organisation','-OrganisationScenario'),@('','-A11y'),@('-search','-SearchScenario'),@('-queue','-QueueScenario'),@('-settings','-SettingsScenario'),@('-history','-HistoryScenario'),@('-p115d','-P115dScenario'),@('-p115e','-P115eScenario'))){
 $extra=@();if($scenario[1] -eq '-SmartDjScenario'){$extra+='-SmartDjFunctionalOnly'};if($scenario[1] -eq '-P115eScenario'){$extra+='-P115eFunctionalOnly'};if($OrganisationFunctionalOnly -and $scenario[1] -eq '-OrganisationScenario'){$extra+= '-OrganisationFunctionalOnly'}
 & powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot/slice.ps1" -Package $Package -Name "$Name$($scenario[0])" -Fixture $scenario[1] @extra
 if($LASTEXITCODE -ne 0){$failed=$true}
}
if($failed){exit 1}
