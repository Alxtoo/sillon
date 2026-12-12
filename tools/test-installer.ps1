#requires -Version 7.3
# Silent per-user install smoke for the Inno Setup exe built by package.ps1 -Installer.
# Checks that Setup refuses a folder inside the app data folders and a fresh install into a
# non-empty folder, installs into a scratch
# folder with the same files as the staged package, optionally starts the app on a scratch
# --profile (Setup and Uninstall must refuse while it runs), uninstalls, and checks that the
# installed files, shortcuts and Apps & features entry are gone while user files stay.
# -Upgrade first installs an older build (compiled here) and adds user files to the install
# folder; the upgrade must reuse that folder without /DIR and keep the user files. The older build
# uses the pre-rename name "YTM Revamped", so the upgrade must also replace its shortcuts.
# Setup must refuse a competing install and a replay of the older build after the upgrade.
# It refuses to run while this AppId or its shortcuts exist, so a real install is never touched.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Payload,
    [string]$Scratch = [IO.Directory]::CreateTempSubdirectory('ytm-installer-').FullName,
    [switch]$Upgrade,
    [switch]$Launch
)
$ErrorActionPreference = 'Stop'

$iss = (Resolve-Path -LiteralPath "$PSScriptRoot/../packaging/installer.iss").Path
$guid = [regex]::Match((Get-Content -LiteralPath $iss -Raw), '#define AppGuid "([0-9A-F-]{36})"').Groups[1].Value
if (-not $guid) { throw 'Could not read AppGuid from packaging/installer.iss.' }
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{$guid}_is1"
$startLink = Join-Path ([Environment]::GetFolderPath('Programs')) 'Sillon.lnk'
$desktopLink = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Sillon.lnk'
$oldLinks = @('Programs', 'DesktopDirectory') | ForEach-Object { Join-Path ([Environment]::GetFolderPath($_)) 'YTM Revamped.lnk' }
if ((Test-Path -LiteralPath $key) -or @(@($startLink, $desktopLink) + $oldLinks | Where-Object { Test-Path -LiteralPath $_ })) {
    throw 'Sillon (or YTM Revamped) is already installed for this user; uninstall it before running this test.'
}
$Setup = (Resolve-Path -LiteralPath $Setup).Path
$Payload = (Resolve-Path -LiteralPath $Payload).Path
New-Item -ItemType Directory -Force -Path $Scratch | Out-Null
$app = Join-Path $Scratch 'app'
$profile = Join-Path $Scratch 'profile'
$sentinel = Join-Path $profile 'data/sentinel.txt'
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $sentinel) | Out-Null
Set-Content -LiteralPath $sentinel -Value "sentinel $([guid]::NewGuid())"
$sentinelHash = (Get-FileHash -LiteralPath $sentinel).Hash
# Files a user put in the install folder, including a --profile inside it (relative path -> hash).
$userFiles = [ordered]@{}

# Without $dir, Setup picks the folder itself (the registered one on an upgrade).
function Invoke-Setup([string]$exe, [string]$dir, [string]$log, [switch]$Desktop, [switch]$Refused, [int]$RefusalCode) {
    $tasks = if ($Desktop) { '/MERGETASKS=desktopicon' } else { '/MERGETASKS=!desktopicon' }
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', $tasks, "/LOG=`"$(Join-Path $Scratch $log)`"")
    if ($dir) { $arguments += "/DIR=`"$dir`"" }
    $p = Start-Process -FilePath $exe -Wait -PassThru -ArgumentList $arguments
    if ($Refused -and $p.ExitCode -eq 0) { throw "$log : setup ran; expected a refusal." }
    if ($RefusalCode -and $p.ExitCode -ne $RefusalCode) { throw "$log : expected exit $RefusalCode, got $($p.ExitCode)." }
    if (-not $Refused -and $p.ExitCode -ne 0) { throw "$([IO.Path]::GetFileName($exe)) exited $($p.ExitCode); see $Scratch\$log." }
}

function Invoke-Uninstall([switch]$Refused) {
    $log = if ($Refused) { 'uninstall-refused.log' } else { 'uninstall.log' }
    $p = Start-Process -FilePath (Join-Path $app 'unins000.exe') -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$(Join-Path $Scratch $log)`"")
    if ($Refused) {
        if ($p.ExitCode -eq 0) { throw 'Uninstall ran while the app was running.' }
        return
    }
    if ($p.ExitCode -ne 0) { throw "Uninstaller exited $($p.ExitCode)." }
    # The uninstaller finishes from a temporary copy; give it time to remove its files.
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    while (((Test-Path -LiteralPath (Join-Path $app 'unins000.exe')) -or (Test-Path -LiteralPath $key)) -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 500
    }
    Start-Sleep -Seconds 2
}

function Get-Files([string]$dir) {
    Get-ChildItem -LiteralPath $dir -Recurse -File -Force | ForEach-Object {
        "$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)  $([IO.Path]::GetRelativePath($dir, $_.FullName))"
    } | Sort-Object
}

function Assert-UserFiles([string]$when) {
    foreach ($entry in $userFiles.GetEnumerator()) {
        $path = Join-Path $app $entry.Key
        if (-not (Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path).Hash -ne $entry.Value) {
            throw "User file $($entry.Key) did not survive $when."
        }
    }
}

function Assert-OneEntry {
    $entries = @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' |
        Where-Object { (Get-ItemProperty -LiteralPath $_.PSPath).DisplayName -in @('Sillon', 'YTM Revamped') })
    if ($entries.Count -ne 1) { throw "Expected one Apps & features entry, found $($entries.Count)." }
    if ((Get-ItemProperty -LiteralPath $key).'Inno Setup: App Path' -ne $app) { throw "Apps & features entry does not point at $app." }
}

$installed = $false
try {
    # A folder inside the app data folders is refused before anything is written. The names are
    # new and differently cased, so a broken guard would only create a new, empty-named folder.
    $n = 0
    foreach ($dataDir in @("$env:LOCALAPPDATA\ytm-revamped".ToUpperInvariant(), "$env:APPDATA\YTM-Revamped")) {
        $target = Join-Path $dataDir "installer-test-$([guid]::NewGuid())"
        Invoke-Setup $Setup $target "install-appdata-$((++$n)).log" -Refused
        if ((Test-Path -LiteralPath $target) -or (Test-Path -LiteralPath $key)) {
            if (Test-Path -LiteralPath (Join-Path $target 'unins000.exe')) { $app = $target; $installed = $true }
            throw "Setup installed into the app data folder $target."
        }
    }
    Write-Host 'Refused install folders inside both app data folders.'

    # A fresh install refuses a folder that already has files, so a shipped name never replaces one.
    $foreign = Join-Path $Scratch 'foreign'
    New-Item -ItemType Directory -Force -Path $foreign | Out-Null
    $foreignFile = Join-Path $foreign 'README.txt'
    Set-Content -LiteralPath $foreignFile -Value "foreign $([guid]::NewGuid())"
    $foreignHash = (Get-FileHash -LiteralPath $foreignFile).Hash
    Invoke-Setup $Setup $foreign 'install-foreign.log' -Refused
    if ((Test-Path -LiteralPath $key) -or @(Get-ChildItem -LiteralPath $foreign -Force).Count -ne 1 -or
        (Get-FileHash -LiteralPath $foreignFile).Hash -ne $foreignHash) {
        if (Test-Path -LiteralPath (Join-Path $foreign 'unins000.exe')) { $app = $foreign; $installed = $true }
        throw 'Setup wrote into a non-empty folder on a fresh install.'
    }
    Write-Host 'Refused a fresh install into a non-empty folder.'

    if ($Upgrade) {
        $iscc = @((Get-Command ISCC.exe -ErrorAction Ignore).Source,
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") |
            Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
        if (-not $iscc) { throw 'Inno Setup 6 ISCC.exe is needed for -Upgrade.' }
        # The older build lacks README.txt, so the upgrade adds a file name it never shipped.
        $oldPayload = Join-Path $Scratch 'payload-0.0.1'
        New-Item -ItemType Directory -Force -Path $oldPayload | Out-Null
        Get-ChildItem -LiteralPath $Payload -File | Where-Object Name -ne 'README.txt' | Copy-Item -Destination $oldPayload
        $sums = Join-Path $oldPayload 'SHA256SUMS.txt'
        Set-Content -LiteralPath $sums -Value @(Get-Content -LiteralPath $sums | Where-Object { $_ -notmatch '  README\.txt$' })
        & $iscc /Q '/DAppVersion=0.0.1' '/DAppNumericVersion=0.0.1' '/DAppName=YTM Revamped' "/DPayloadDir=$oldPayload" "/O$Scratch" $iss
        if ($LASTEXITCODE -ne 0) { throw "ISCC exited $LASTEXITCODE." }
        $oldSetup = Join-Path $Scratch 'ytm-revamped-0.0.1-win-x64-setup.exe'
        Invoke-Setup $oldSetup $app 'install-previous.log' -Desktop
        $installed = $true
        foreach ($link in $oldLinks) { if (-not (Test-Path -LiteralPath $link)) { throw "The older build made no shortcut $link" } }
        # An otherwise valid upgrade must fail while another Setup holds the shared name.
        $created = $false
        $mutex = [Threading.Mutex]::new($false, "Global\$guid.Setup", [ref]$created)
        try {
            if (-not $created) { throw 'Another Sillon installer is already running.' }
            Invoke-Setup $Setup $null 'install-locked.log' -Refused -RefusalCode 1  # InitializeSetup
            if ((Get-ItemProperty -LiteralPath $key).DisplayVersion -ne '0.0.1') { throw 'Concurrent Setup changed the installed version.' }
        } finally {
            $mutex.Dispose()
        }
        Write-Host 'Refused a competing Setup while the installer mutex was held.'
        # A manual repair of the identical version still works once the lock is free.
        Invoke-Setup $oldSetup $null 'install-repair.log' -Desktop
        # A user file under a name the new release adds blocks the upgrade untouched.
        $userReadme = Join-Path $app 'README.txt'
        Set-Content -LiteralPath $userReadme -Value "user readme $([guid]::NewGuid())"
        $readmeHash = (Get-FileHash -LiteralPath $userReadme).Hash
        Invoke-Setup $Setup $null 'install-collision.log' -Refused
        if ((Get-FileHash -LiteralPath $userReadme).Hash -ne $readmeHash -or (Get-ItemProperty -LiteralPath $key).DisplayVersion -ne '0.0.1') {
            throw 'The upgrade overwrote a user file with a name the old release never shipped.'
        }
        Remove-Item -LiteralPath $userReadme
        Write-Host 'Refused an upgrade that would overwrite a user file the old release never shipped.'
        Set-Content -LiteralPath (Join-Path $app 'user-file.txt') -Value "user $([guid]::NewGuid())"
        New-Item -ItemType Directory -Force -Path (Join-Path $app 'profile/data') | Out-Null
        Set-Content -LiteralPath (Join-Path $app 'profile/data/library.db') -Value "profile $([guid]::NewGuid())"
        foreach ($name in @('user-file.txt', 'profile\data\library.db')) {
            $userFiles[$name] = (Get-FileHash -LiteralPath (Join-Path $app $name)).Hash
        }
        # No /DIR: the upgrade must find the registered folder itself.
        Invoke-Setup $Setup $null 'install.log' -Desktop
        # The old installer has the same AppId and owns a subset of the new payload. No
        # collision or app mutex blocks it. Verify the newer registration and bytes below.
        Invoke-Setup $oldSetup $null 'install-stale.log' -Refused -RefusalCode 7  # PrepareToInstall
        Write-Host 'Refused the older Setup after the upgrade.'
    } else {
        Invoke-Setup $Setup $app 'install.log' -Desktop
    }
    $installed = $true

    $version = [regex]::Match([IO.Path]::GetFileName($Setup), '^ytm-revamped-(.+)-win-x64-setup\.exe$').Groups[1].Value
    $entry = Get-ItemProperty -LiteralPath $key
    if ($entry.DisplayVersion -ne $version -or $entry.DisplayName -ne 'Sillon' -or $entry.Publisher -ne 'Alxtoo' -or
        $entry.DisplayIcon -ne "$app\ytm-revamped-gpui.exe") {
        throw "Unexpected Apps & features entry: $($entry.DisplayName) $($entry.DisplayVersion) at $($entry.'Inno Setup: App Path')."
    }
    $installedVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo("$app\ytm-revamped-gpui.exe").ProductVersion
    if ($installedVersion -cne $version) { throw "The installed app is version '$installedVersion', not $version." }
    Assert-OneEntry
    foreach ($link in @($startLink, $desktopLink)) { if (-not (Test-Path -LiteralPath $link)) { throw "Missing shortcut: $link" } }
    foreach ($link in $oldLinks) { if (Test-Path -LiteralPath $link) { throw "Pre-rename shortcut remains: $link" } }
    Assert-UserFiles 'the upgrade'
    $ignored = @('unins000.exe', 'unins000.dat') + @($userFiles.Keys)
    $actual = @(Get-Files $app | Where-Object { ($_ -split '  ', 2)[1] -notin $ignored })
    if (Compare-Object @(Get-Files $Payload) $actual) { throw 'Installed files differ from the staged package.' }
    Write-Host "Installed $($actual.Count) files matching the staged package; version $version; one Apps & features entry."
    if ($Upgrade) { Write-Host "Upgrade reused $app without /DIR, replaced the YTM Revamped shortcuts and kept $($userFiles.Count) user file(s)." }

    if ($Launch) {
        $gpui = Start-Process -FilePath (Join-Path $app 'ytm-revamped-gpui.exe') -ArgumentList @('--profile', "`"$profile`"") -PassThru
        try {
            $deadline = [DateTime]::UtcNow.AddSeconds(60)
            while ($gpui.MainWindowHandle -eq 0 -and -not $gpui.HasExited -and [DateTime]::UtcNow -lt $deadline) {
                Start-Sleep -Milliseconds 500
                $gpui.Refresh()
            }
            if ($gpui.HasExited -or $gpui.MainWindowHandle -eq 0) { throw 'The installed app did not show a window.' }
            Invoke-Setup $Setup $null 'install-running.log' -Refused
            Invoke-Uninstall -Refused
            if (-not (Test-Path -LiteralPath $key) -or -not (Test-Path -LiteralPath (Join-Path $app 'ytm-revamped-gpui.exe'))) {
                throw 'The refused uninstall removed files or the Apps & features entry.'
            }
            if ($gpui.HasExited) { throw 'The app exited during the refused Setup or uninstall.' }
            Write-Host 'Setup and Uninstall refused while the installed app was running (AppMutex).'
            Add-Type -Namespace Win32 -Name User32 -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);'
            [void][Win32.User32]::PostMessageW($gpui.MainWindowHandle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) # WM_CLOSE
            if (-not $gpui.WaitForExit(30000)) { throw 'The installed app did not exit after WM_CLOSE.' }
            Write-Host "Installed app showed its window and exited with code $($gpui.ExitCode) after WM_CLOSE."
        } finally {
            if (-not $gpui.HasExited) { $gpui.Kill($true) }
        }
    }

    Invoke-Uninstall
    $installed = $false
    if (Test-Path -LiteralPath $key) { throw 'Apps & features entry remains after uninstall.' }
    foreach ($link in @($startLink, $desktopLink) + $oldLinks) { if (Test-Path -LiteralPath $link) { throw "Shortcut remains after uninstall: $link" } }
    Assert-UserFiles 'uninstall'
    $left = @(if (Test-Path -LiteralPath $app) { Get-ChildItem -LiteralPath $app -Recurse -File -Force |
        ForEach-Object { [IO.Path]::GetRelativePath($app, $_.FullName) } })
    if (Compare-Object @($left | Sort-Object) @($userFiles.Keys | Sort-Object)) {
        throw "Uninstall left installed files or removed user files: $($left -join ', ')"
    }
    if (-not $userFiles.Count -and (Test-Path -LiteralPath $app)) { throw 'Uninstall left the empty install folder.' }
    if ((Get-FileHash -LiteralPath $sentinel).Hash -ne $sentinelHash) { throw 'Profile sentinel changed during uninstall.' }
    Write-Host "Uninstall removed the installed files, shortcuts and Apps & features entry; kept $($userFiles.Count) user file(s) and profile data."
} finally {
    if ($installed -and (Test-Path -LiteralPath (Join-Path $app 'unins000.exe'))) { Invoke-Uninstall }
}
