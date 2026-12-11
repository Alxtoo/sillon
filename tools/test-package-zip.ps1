#requires -Version 7.3
# Exercise a locally built ZIP from a fresh working directory and synthetic profile.
# -GpuiCandidate remains a no-op for existing GPUI smoke commands.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Archive, [Parameter(Mandatory)][string]$YoutubeiVersion, [switch]$GpuiCandidate)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$zip = Get-Item -LiteralPath $Archive
$scratch = [IO.Directory]::CreateTempSubdirectory('ytm-package-')
$savedPath, $savedNodePath, $savedNodeOptions = $env:PATH, $env:NODE_PATH, $env:NODE_OPTIONS
Push-Location -LiteralPath $scratch.FullName
try {
    [IO.Compression.ZipFile]::ExtractToDirectory($zip.FullName, $scratch.FullName)
    $roots = @(Get-ChildItem -Force)
    if ($roots.Count -ne 1 -or !$roots[0].PSIsContainer) { throw 'Expected one ZIP payload folder.' }
    $folder = $roots[0].FullName
    $expected = @('ytm-revamped-gpui.exe', 'ytm-revamped-cli.exe', 'ytm-revamped-sign-in.exe', 'node.exe', 'bridge.mjs',
        'libmpv-2.dll', 'yt-dlp.exe', 'README.txt', 'THIRD-PARTY-NOTICES.md')
    $files = @(Get-ChildItem -LiteralPath $folder -Force)
    if (($files | Where-Object PSIsContainer) -or
        (Compare-Object ($expected + 'SHA256SUMS.txt') $files.Name -CaseSensitive)) {
        throw 'Unexpected ZIP contents.'
    }
    $sums = foreach ($name in ($expected | Sort-Object)) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $folder $name) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $name"
    }
    $manifest = @(Get-Content -LiteralPath (Join-Path $folder 'SHA256SUMS.txt'))
    if (Compare-Object $sums $manifest -CaseSensitive) { throw 'ZIP checksum manifest mismatch.' }

    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $env:NODE_PATH = $null
    $env:NODE_OPTIONS = $null
    $profile = Join-Path $scratch.FullName 'profile'
    # Invalid arguments must exit before opening WebView2 or contacting a service.
    $signIn = [Diagnostics.ProcessStartInfo]::new((Join-Path $folder 'ytm-revamped-sign-in.exe'))
    $signIn.UseShellExecute = $false
    $signIn.CreateNoWindow = $true
    $signIn.RedirectStandardOutput = $true
    $signIn.Environment['APPDATA'] = Join-Path $scratch.FullName 'appdata'
    $signIn.Environment['LOCALAPPDATA'] = Join-Path $scratch.FullName 'localappdata'
    foreach ($arg in @('--profile', $profile, '--sign-in', '--package-smoke-invalid')) { $signIn.ArgumentList.Add($arg) }
    $child = [Diagnostics.Process]::Start($signIn)
    try {
        $stdout = $child.StandardOutput.ReadToEndAsync()
        if (-not $child.WaitForExit(10000)) { throw 'Packaged sign-in helper did not reject invalid arguments.' }
        if ($child.ExitCode -ne 2 -or $stdout.GetAwaiter().GetResult().Length -ne 0) {
            throw 'Packaged sign-in helper must exit 2 without stdout for invalid arguments.'
        }
    } finally {
        if (-not $child.HasExited) { $child.Kill($true); $child.WaitForExit() }
        $child.Dispose()
    }
    $shuffle = @(& "$folder/ytm-revamped-cli.exe" --profile $profile shuffle-sim --seed 1 --show 0)
    if ($shuffle.Count -ne 1 -or $shuffle[0] -notmatch '^mode=balanced ') { throw 'Packaged CLI shuffle simulation failed.' }
    $response = @('{"id":1,"method":"hello","params":{}}' | & "$folder/node.exe" "$folder/bridge.mjs")
    if ($response.Count -ne 1) { throw 'Expected one bridge hello response.' }
    $hello = $response[0] | ConvertFrom-Json
    if ($hello.id -ne 1 -or $hello.ok -ne $true -or $hello.result.protocol -ne 1 -or $hello.result.youtubei -cne $YoutubeiVersion) {
        throw 'Packaged bridge handshake failed.'
    }
    Write-Host "ZIP smoke passed ($($expected.Count) payload hashes, sign-in argument rejection, CLI shuffle and bridge hello)."
} finally {
    $env:PATH, $env:NODE_PATH, $env:NODE_OPTIONS = $savedPath, $savedNodePath, $savedNodeOptions
    Pop-Location
    if ($scratch.Parent.FullName -eq [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath())) {
        Remove-Item -LiteralPath $scratch.FullName -Recurse -Force
    }
}
