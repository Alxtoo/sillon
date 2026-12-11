# Fresh GPUI-only ZIP, synthetic profile, no credentials or playback. Windows interactive desktop required.
# powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\crates\app-gpui\tests\package-smoke.ps1 -Archive <zip> -Evidence <new directory>
# -ValidateOnly checks the untouched extract without launching anything; -SkipSignIn records a coverage gap.
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][string]$Evidence,
    [switch]$SkipSignIn,
    [switch]$ValidateOnly
)
$ErrorActionPreference = 'Stop'
$Archive = (Get-Item -LiteralPath $Archive).FullName
$Evidence = [IO.Path]::GetFullPath($Evidence)
if (Test-Path -LiteralPath $Evidence) { throw 'Use a fresh evidence directory; existing profiles are never reused.' }
$null = New-Item -ItemType Directory -Path $Evidence
$extract = Join-Path $Evidence 'extract'
Expand-Archive -LiteralPath $Archive -DestinationPath $extract
$roots = @(Get-ChildItem -LiteralPath $extract -Force)
if ($roots.Count -ne 1 -or -not $roots[0].PSIsContainer) { throw 'Expected one ZIP payload folder.' }
$package = $roots[0].FullName
$expected = @('ytm-revamped-gpui.exe', 'ytm-revamped-cli.exe', 'ytm-revamped-sign-in.exe', 'node.exe',
    'bridge.mjs', 'libmpv-2.dll', 'yt-dlp.exe', 'README.txt', 'THIRD-PARTY-NOTICES.md')
$files = @(Get-ChildItem -LiteralPath $package -Force)
if (($files | Where-Object PSIsContainer) -or (Compare-Object ($expected + 'SHA256SUMS.txt') $files.Name -CaseSensitive)) {
    throw 'Unexpected GPUI-only ZIP contents.'
}
$sums = @(foreach ($name in ($expected | Sort-Object)) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $package $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
})
if (Compare-Object $sums @(Get-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt')) -CaseSensitive) {
    throw 'ZIP checksum manifest mismatch.'
}
$result = [ordered]@{ archive = $Archive; archive_sha256 = (Get-FileHash -LiteralPath $Archive).Hash; package = $package
    original_payload_verified = $true; sign_in = 'not run'; pass = $false }
if ($ValidateOnly) {
    $result | ConvertTo-Json | Set-Content -Encoding utf8 -LiteralPath "$Evidence\zip-validation.json"
    'ZIP structure and hashes passed; native checks not run (-ValidateOnly).'
    return
}

. "$PSScriptRoot/windows.ps1"
$profile = Join-Path $Evidence 'profile'
$null = New-Item -ItemType Directory -Path "$profile\config", "$profile\tmp", "$Evidence\appdata", "$Evidence\localappdata"
@'
volume = 0.0
[shortcuts]
global_enabled = false
[integrations]
tray = true
close_to_tray = true
media_controls = false
'@ | Set-Content -Encoding ascii -LiteralPath "$profile\config\config.toml"
$savedEnvironment = @{}
$isolatedEnvironment = @{
    TEMP = "$profile\tmp"; TMP = "$profile\tmp"; APPDATA = "$Evidence\appdata"; LOCALAPPDATA = "$Evidence\localappdata"
    PATH = "$env:SystemRoot\System32;$env:SystemRoot"; NODE_PATH = $null; NODE_OPTIONS = $null
    HTTP_PROXY = 'http://127.0.0.1:1'; HTTPS_PROXY = 'http://127.0.0.1:1'; ALL_PROXY = 'http://127.0.0.1:1'
    NO_PROXY = '127.0.0.1,localhost,::1'; NODE_USE_ENV_PROXY = '1'; P112_PROFILE = $profile
    YTM_LOG = 'info,ytm_revamped_gpui=debug'; WEBVIEW2_USER_DATA_FOLDER = $null; WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = $null
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--proxy-server=127.0.0.1:1 --proxy-bypass-list=<-loopback> --host-resolver-rules="MAP * ~NOTFOUND" --disable-background-networking --disable-component-update'
}
# Do not inherit a previous fixture scenario or developer resource override.
foreach ($entry in @(Get-ChildItem Env: | Where-Object { $_.Name -like 'YTM_*' })) { $savedEnvironment[$entry.Name] = $entry.Value; [Environment]::SetEnvironmentVariable($entry.Name, $null, 'Process') }
foreach ($name in $isolatedEnvironment.Keys) {
    if (-not $savedEnvironment.ContainsKey($name)) { $savedEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
    [Environment]::SetEnvironmentVariable($name, $isolatedEnvironment[$name], 'Process')
}
$owned = @{}
$startedProcesses = @()
$began = [DateTime]::UtcNow
function Remember-Descendants {
    $all = @(Get-CimInstance Win32_Process)
    $live = @{}
    foreach ($record in @($owned.Values)) {
        foreach ($candidate in $all) {
            if ($candidate.ProcessId -eq $record.ProcessId -and $candidate.CreationDate -eq $record.CreationDate) { $live[[string]$candidate.ProcessId] = $candidate }
        }
    }
    do {
        $added = $false
        foreach ($candidate in $all) {
            $parent = $live[[string]$candidate.ParentProcessId]
            if ($parent -and -not $live.ContainsKey([string]$candidate.ProcessId) -and $candidate.CreationDate -ge $parent.CreationDate) {
                $live[[string]$candidate.ProcessId] = $candidate; $added = $true
            }
        }
    } while ($added)
    foreach ($candidate in $all) {
        # Also catch an orphan missed between samples, using this fresh extract/profile's unique path.
        $inPackage = $candidate.ExecutablePath -and $candidate.ExecutablePath.StartsWith($package + '\', [StringComparison]::OrdinalIgnoreCase)
        $ourWebView = $candidate.Name -eq 'msedgewebview2.exe' -and $candidate.CommandLine -and $candidate.CommandLine.IndexOf($profile, [StringComparison]::OrdinalIgnoreCase) -ge 0
        if ($live.ContainsKey([string]$candidate.ProcessId) -or (($inPackage -or $ourWebView) -and $candidate.CreationDate.ToUniversalTime() -ge $began)) {
            $owned[[string]$candidate.ProcessId] = $candidate | Select-Object ProcessId, ParentProcessId, CreationDate, Name, ExecutablePath
        }
    }
    ConvertTo-Json -InputObject @($owned.Values) -Depth 4 | Set-Content -Encoding utf8 -LiteralPath "$Evidence\owned-processes.json"
}
function Live-Owned {
    $all = @(Get-CimInstance Win32_Process)
    foreach ($record in $owned.Values) {
        $all | Where-Object { $_.ProcessId -eq $record.ProcessId -and $_.CreationDate -eq $record.CreationDate }
    }
}
function Start-Owned([string]$File, [string[]]$Arguments, [string]$Tag, [switch]$Gui, [string]$InputFile) {
    $options = @{ FilePath = $File; ArgumentList = $Arguments; WorkingDirectory = $Evidence; PassThru = $true
        WindowStyle = 'Hidden'; RedirectStandardOutput = "$Evidence\$Tag.stdout"; RedirectStandardError = "$Evidence\$Tag.stderr" }
    if ($Gui) { $options.WindowStyle = 'Normal' }
    if ($InputFile) { $options.RedirectStandardInput = $InputFile }
    $process = Start-Process @options
    $null = $process.Handle
    $script:startedProcesses += $process
    $record = Get-CimInstance Win32_Process -Filter "ProcessId=$($process.Id)"
    if ($record) { $owned[[string]$record.ProcessId] = $record | Select-Object ProcessId, ParentProcessId, CreationDate, Name, ExecutablePath }
    return $process
}
function Wait-For([scriptblock]$Check, [string]$Label, [int]$Seconds = 30) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        Remember-Descendants
        $value = & $Check
        if ($value) { return $value }
        if ($app -and $app.HasExited) { throw "App exited while waiting for $Label (exit $($app.ExitCode))" }
        Start-Sleep -Milliseconds 150
    } while ($watch.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timed out waiting for $Label"
}
function Logs { (Get-ChildItem -LiteralPath "$profile\data\logs" -Filter '*.log' -ErrorAction SilentlyContinue | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n" }
function Invoke-Uia([IntPtr]$Window, [string]$Name) {
    $node = Wait-For {
        $control = [System.Windows.Automation.AutomationElement]::FromHandle($Window).FindFirst([System.Windows.Automation.TreeScope]::Descendants,
            (New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $Name)))
        if ($control -and $control.Current.IsEnabled -and -not $control.Current.IsOffscreen) { $control }
    } "UIA $Name"
    $node.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}
function Run-Console([string]$File, [string[]]$Arguments, [string]$Tag, [int]$ExpectedExit = 0, [string]$InputFile) {
    $process = Start-Owned $File $Arguments $Tag -InputFile $InputFile
    if (-not $process.WaitForExit(15000)) { throw "Console command timed out: $Tag" }
    if ($process.ExitCode -ne $ExpectedExit) { throw "Console command $Tag exited $($process.ExitCode), expected $ExpectedExit" }
    return [string](Get-Content -LiteralPath "$Evidence\$Tag.stdout" -Raw)
}
function Open-SignIn {
    Invoke-Uia $main 'Sign in'
    $child = Wait-For {
        Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id)" | Where-Object {
            $_.ExecutablePath -eq (Join-Path $package 'ytm-revamped-sign-in.exe') -and $_.CreationDate -ge $app.StartTime
        } | Select-Object -First 1
    } 'packaged sign-in child'
    $window = Wait-For {
        $h = [SliceWindow]::Titled($child.ProcessId, 'Sign in to YouTube Music'); if ($h -ne [IntPtr]::Zero) { $h }
    } 'sign-in window'
    $null = Wait-For {
        Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object {
            $owned.ContainsKey([string]$_.ProcessId) -and $_.CommandLine -like '*--proxy-server=127.0.0.1:1*' -and $_.CommandLine -like '*MAP * ~NOTFOUND*'
        } | Select-Object -First 1
    } 'WebView2 with network isolation arguments'
    return @{ process = $child; window = $window }
}
try {
    # Fail before launch if this runtime cannot inventory process ownership.
    Remember-Descendants
    $cliProfile = Join-Path $Evidence 'cli-profile'
    $cliOutput = Run-Console (Join-Path $package 'ytm-revamped-cli.exe') @('--profile', ('"' + $cliProfile + '"'), 'shuffle-sim', '--seed', '1', '--show', '0') 'cli'
    if ($cliOutput.Trim() -notmatch '^mode=balanced ') { throw 'Packaged CLI shuffle-sim failed.' }
    $result.cli = $true
    $rejected = Run-Console (Join-Path $package 'ytm-revamped-sign-in.exe') @('--profile', ('"' + $cliProfile + '"'), '--sign-in', '--package-smoke-invalid') 'signin-invalid' 2
    if ($rejected.Length) { throw 'Invalid sign-in invocation wrote stdout.' }
    '{"id":1,"method":"hello","params":{}}' | Set-Content -Encoding ascii -LiteralPath "$Evidence\hello.stdin"
    $hello = (Run-Console (Join-Path $package 'node.exe') @(('"' + (Join-Path $package 'bridge.mjs') + '"')) 'bridge' 0 "$Evidence\hello.stdin") | ConvertFrom-Json
    if ($hello.id -ne 1 -or $hello.ok -ne $true -or $hello.result.protocol -ne 1 -or -not $hello.result.youtubei) { throw 'Original packaged bridge handshake failed.' }
    $result.bridge_version = $hello.result.youtubei
    # Only the disposable extract changes; retain the verified real bridge and both hashes.
    Move-Item -LiteralPath (Join-Path $package 'bridge.mjs') -Destination "$Evidence\original-bridge.mjs"
    Copy-Item -LiteralPath "$PSScriptRoot\fixture-bridge.mjs" -Destination (Join-Path $package 'bridge.mjs')
    $result.fixture_sha256 = (Get-FileHash -LiteralPath (Join-Path $package 'bridge.mjs')).Hash
    $app = Start-Owned (Join-Path $package 'ytm-revamped-gpui.exe') @('--profile', ('"' + $profile + '"')) 'app' -Gui
    $main = Wait-For { $h = [SliceWindow]::Find($app.Id); if ($h -ne [IntPtr]::Zero) { $h } } 'visible GPUI window'
    $null = Wait-For { (Logs) -match 'GPU startup marker cleared after Presented' } 'first present and settled startup marker'
    $null = Wait-For { (Logs) -match 'GPUI SMTC created for main HWND' } 'Windows media controls on the main window'
    $result.smtc_created = $true
    $null = Wait-For { (Get-Content -LiteralPath "$profile\fixture-requests.jsonl" -Raw -ErrorAction SilentlyContinue) -match '"method":"home"' } 'packaged Node/bridge resource discovery'
    if (-not @($owned.Values | Where-Object { $_.ParentProcessId -eq $app.Id -and $_.ExecutablePath -eq (Join-Path $package 'node.exe') }).Count) { throw 'Bridge did not use packaged Node.' }
    $result.launch_ready_resources = $true
    # A same-profile second launch must reveal the hidden owner and exit successfully.
    Close-OwnedWindow $app $main
    $null = Wait-For { -not [SliceWindow]::IsWindowVisible($main) } 'close-to-tray'
    $second = Start-Owned (Join-Path $package 'ytm-revamped-gpui.exe') @('--profile', ('"' + $profile + '"')) 'activation' -Gui
    if (-not $second.WaitForExit(10000) -or $second.ExitCode -ne 0) { throw 'Same-profile second launch failed.' }
    $null = Wait-For { [SliceWindow]::IsWindowVisible($main) } 'same-profile owner reveal'
    $result.same_profile_activation = $true
    if (-not $SkipSignIn) {
        $firstSignIn = Open-SignIn
        Remember-Descendants
        $cancelled = Get-Process -Id $firstSignIn.process.ProcessId
        $null = $cancelled.Handle
        Close-OwnedWindow $cancelled $firstSignIn.window
        $null = Wait-For {
            $live = Get-CimInstance Win32_Process -Filter "ProcessId=$($firstSignIn.process.ProcessId)"
            -not ($live -and $live.CreationDate -eq $firstSignIn.process.CreationDate)
        } 'sign-in cancel exit'
        if (-not $cancelled.WaitForExit(1000) -or $cancelled.ExitCode -ne 1) { throw 'Sign-in cancel must exit 1.' }
        $secondSignIn = Open-SignIn
        $result.sign_in = 'launch, network flags and cancel passed; second child open for tray quit'
    } else { $result.sign_in = 'SKIPPED explicitly (-SkipSignIn); WebView2 lifecycle untested' }
    Invoke-ShellPlaybackOption $app $main 'Open mini player'
    $mini = Wait-For { $h = [SliceWindow]::Mini($app.Id); if ($h -ne [IntPtr]::Zero) { $h } } 'mini player'
    $result.mini = $true
    $receipt = [regex]::Match((Logs), 'GPUI tray ready.*hwnd=(\d+)')
    if (-not $receipt.Success) { throw 'No tray HWND receipt.' }
    $tray = [IntPtr]::new([long]$receipt.Groups[1].Value)
    $owner = [uint32]0; [void][SliceWindow]::GetWindowThreadProcessId($tray, [ref]$owner)
    if ($owner -ne $app.Id) { throw 'Tray HWND ownership mismatch.' }
    if (-not $SkipSignIn) {
        $live = Get-CimInstance Win32_Process -Filter "ProcessId=$($secondSignIn.process.ProcessId)"
        if (-not $live -or $live.CreationDate -ne $secondSignIn.process.CreationDate -or -not [SliceWindow]::IsWindowVisible($secondSignIn.window)) { throw 'Second sign-in child closed before app quit.' }
    }
    Remember-Descendants
    # WM_COMMAND ID 6 is the native tray Quit action, shared with tray-quit.ps1.
    if (-not [SliceWindow]::PostMessage($tray, 0x111, [IntPtr]6, [IntPtr]::Zero)) { throw 'Tray Quit message failed.' }
    if (-not $app.WaitForExit(15000) -or $app.ExitCode -ne 0) { throw 'Tray Quit did not exit cleanly.' }
    $result.tray_quit_exit = $app.ExitCode
    if (Test-Path -LiteralPath "$profile\config\session.bin") { throw 'Credential-free smoke unexpectedly persisted a session.' }
    if (Test-Path -LiteralPath "$profile\data\gpu_starting") { throw 'GPU startup marker survived orderly exit.' }
    # Same single exemption as slice.ps1: GPUI's driver-version probe on hosts without AMD AGS
    # (amd_ags_x64.dll); the line stays recorded, every other ERROR still fails.
    $agsProbe = 'Failed to get gpu driver info: Loading dll: amd_ags_x64\.dll: The specified module could not be found\. \(0x8007007E\)'
    $result.ignored_error_lines = @((Logs) -split "`n" | Where-Object { $_ -match '\bERROR\b' -and $_ -match $agsProbe })
    $result.error_lines = @((Logs) -split "`n" | Where-Object { $_ -match '\bERROR\b' -and $_ -notmatch $agsProbe })
    if ($result.error_lines.Count) { throw 'Lifecycle ERROR in synthetic run.' }
    $result.pass = $true
} catch {
    $result.failure = $_.Exception.Message + ' @ ' + $_.InvocationInfo.ScriptLineNumber
} finally {
    try {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        do { Remember-Descendants; $survivors = @(Live-Owned); if (-not $survivors.Count) { break }; Start-Sleep -Milliseconds 200 } while ($result.pass -and $watch.Elapsed.TotalSeconds -lt 10)
        $result.survivors = @($survivors | Select-Object ProcessId, CreationDate, Name, ExecutablePath)
        if ($survivors.Count) {
            $result.pass = $false
            # Failure cleanup only, with PID and creation-time identity rechecked; never kill by image name.
            foreach ($record in @($survivors | Sort-Object CreationDate -Descending)) {
                $live = Get-CimInstance Win32_Process -Filter "ProcessId=$($record.ProcessId)"
                if ($live -and $live.CreationDate -eq $record.CreationDate) { Stop-Process -Id $live.ProcessId -Force -ErrorAction SilentlyContinue }
            }
        }
        foreach ($process in $startedProcesses) { if (-not $process.HasExited) { $result.pass = $false; $process.Kill(); [void]$process.WaitForExit(5000) } }
        $result.cleanup_survivors = @(Live-Owned | Select-Object ProcessId, CreationDate, Name, ExecutablePath)
        if ($result.cleanup_survivors.Count) { $result.pass = $false }
    } catch { $result.pass = $false; $result.cleanup_failure = $_.Exception.Message }
    foreach ($name in $savedEnvironment.Keys) { [Environment]::SetEnvironmentVariable($name, $savedEnvironment[$name], 'Process') }
    $result | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 -LiteralPath "$Evidence\package-smoke-result.json"
}
$result | ConvertTo-Json -Depth 5
if (-not $result.pass) { throw "Packaged native smoke failed; see $Evidence\package-smoke-result.json" }
