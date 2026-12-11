#requires -Version 7.3
# Validate output before writes or cleanup. Existing vendor binaries are reused.
# If any are missing, fetch-deps.ps1 verifies pinned downloads and may clean its
# vendor/.downloads/<name>-extract scratch directory outside dist. That fetch step
# runs whenever a vendor binary is missing, with or without -SkipBuild.
# Normal builds may also replace bridge/node_modules (npm ci), bridge/dist
# (esbuild), and target/ (cargo); -SkipBuild leaves these build outputs untouched.
# The package contains the GPUI app, CLI and isolated WebView2 sign-in helper.
# -GpuiCandidate remains a no-op for existing GPUI packaging commands.
# -Installer implies -Zip and compiles packaging/installer.iss with Inno Setup 6. Without it,
# an existing setup exe is left alone. dist/SHA256SUMS.txt lists the downloads left in dist.
# -Installer refuses the placeholder update public key (crates/app-runtime/src/updates/public_key.txt)
# and removes a stale dist/latest.json. -SignKey <secret key> (with -Installer) signs the setup exe
# and writes dist/latest.json with the update-sign example (docs/release.md "Updates"); it builds
# that example into target/ even with -SkipBuild. Keep the key outside the repository.
# -Installer refuses a staged ytm-revamped-gpui.exe whose ProductVersion is not the Cargo version or
# that lacks the public key line, so -SkipBuild cannot sign a stale build.
[CmdletBinding()]
param([switch]$SkipBuild, [switch]$Zip, [switch]$Installer, [switch]$GpuiCandidate, [string]$SignKey)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$root = Split-Path -Parent $PSScriptRoot
$platform = 'x86_64-pc-windows-msvc'
$rustcInfoCache = $env:CARGO_CACHE_RUSTC_INFO
$staging = $null
Push-Location $root
try {
    # Metadata must not write target/.rustc_info.json before guards or with -SkipBuild.
    $env:CARGO_CACHE_RUSTC_INFO = '0'
    # Read only workspace metadata before guards; do not resolve or download dependencies.
    $metadata = cargo metadata --locked --offline --no-deps --format-version 1 | ConvertFrom-Json
    $app = @($metadata.packages | Where-Object { $_.name -eq 'ytm-revamped' })
    if ($app.Count -ne 1 -or $app[0].version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') {
        throw 'Cannot determine a safe package version from cargo metadata.'
    }
    $version = $app[0].version
    $packageName = "ytm-revamped-$version"
    $cargoPackages = @('-p', 'ytm-revamped', '-p', 'ytm-revamped-gpui')
    $executables = @('ytm-revamped-sign-in.exe', 'ytm-revamped-cli.exe', 'ytm-revamped-gpui.exe')
    $dist = [IO.Path]::GetFullPath((Join-Path $root 'dist'))
    $destination = [IO.Path]::GetFullPath((Join-Path $dist $packageName))
    $archive = Join-Path $dist "$packageName-win-x64.zip"
    $setup = Join-Path $dist "$packageName-win-x64-setup.exe"
    $checksums = Join-Path $dist 'SHA256SUMS.txt'
    $updateManifest = Join-Path $dist 'latest.json'
    if ($SignKey) {
        if (-not $Installer) { throw '-SignKey signs the installer; add -Installer.' }
        $SignKey = [IO.Path]::GetFullPath($SignKey)
        if ($SignKey.StartsWith($root + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Refusing an update signing key inside the repository.'
        }
        if (-not (Test-Path -LiteralPath $SignKey -PathType Leaf)) { throw "Update signing key not found: $SignKey" }
    }
    if ($Installer) {
        $updateKey = Get-Content -LiteralPath (Join-Path $root 'crates/app-runtime/src/updates/public_key.txt') -Raw
        if ($updateKey.Contains('REPLACE-WITH-UPDATE-PUBLIC-KEY')) {
            throw 'The installed app could not verify updates: paste the update public key into crates/app-runtime/src/updates/public_key.txt first (docs/release.md "Updates").'
        }
        $Zip = $true
        $iscc = @((Get-Command ISCC.exe -ErrorAction Ignore).Source,
            "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") |
            Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
        if (-not $iscc) {
            throw 'Inno Setup 6 ISCC.exe was not found on PATH, in %LOCALAPPDATA%\Programs\Inno Setup 6 or in Program Files (x86)\Inno Setup 6. Install it (winget install --id JRSoftware.InnoSetup -e --scope user) or omit -Installer.'
        }
    }
    function Assert-SafeOutput {
        if (-not $destination.StartsWith($dist + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Package directory is outside dist.'
        }
        foreach ($path in @($dist, $destination, $archive, $setup, $checksums, $updateManifest)) {
            if ((Test-Path -LiteralPath $path) -and ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Refusing linked package output: $path"
            }
        }
        if ((Test-Path -LiteralPath $destination) -and
            (Get-ChildItem -LiteralPath $destination -Recurse -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint })) {
            throw 'Refusing to clean package output containing links.'
        }
    }
    Assert-SafeOutput

    $vendorFiles = @('vendor/node/node.exe', 'vendor/yt-dlp/yt-dlp.exe', 'vendor/mpv/libmpv-2.dll')
    if ($vendorFiles | Where-Object { -not (Test-Path -LiteralPath (Join-Path $root $_) -PathType Leaf) }) {
        & "$PSScriptRoot/fetch-deps.ps1"
    }
    if (-not $SkipBuild) {
        Push-Location (Join-Path $root 'bridge')
        try {
            npm ci
            npm run build
        } finally { Pop-Location }
        cargo build --locked --release @cargoPackages --bins --target $platform
    }

    $metadata = cargo metadata --locked --format-version 1 --filter-platform $platform | ConvertFrom-Json
    $release = Join-Path $metadata.target_directory "$platform/release"
    $inputs = [ordered]@{
        'node.exe' = Join-Path $root 'vendor/node/node.exe'
        'bridge.mjs' = Join-Path $root 'bridge/dist/bridge.mjs'
        'libmpv-2.dll' = Join-Path $root 'vendor/mpv/libmpv-2.dll'
        'yt-dlp.exe' = Join-Path $root 'vendor/yt-dlp/yt-dlp.exe'
        'README.txt' = Join-Path $root 'packaging/README.txt'
    }
    foreach ($exe in $executables) { $inputs[$exe] = Join-Path $release $exe }
    $template = Join-Path $root 'packaging/THIRD-PARTY-NOTICES.md'
    $bridgeNotices = Join-Path $root 'bridge/dist/bridge.mjs.LEGAL.txt'
    foreach ($file in @($inputs.Values) + @($template)) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf) -or (Get-Item -LiteralPath $file).Length -eq 0) {
            throw "Missing or empty package input: $file. Run tools/package.ps1 without -SkipBuild to build the release outputs."
        }
    }

    # metadata can retain inactive optional edges; tree applies the build's feature/target resolution.
    $included = [Collections.Generic.HashSet[string]]::new()
    $tree = cargo tree --locked @cargoPackages --target $platform --edges normal,build --prefix none --format '{p}'
    foreach ($line in $tree) {
        if ([string]::IsNullOrWhiteSpace($line)) { continue } # Cargo separates package roots with a blank line.
        if ($line -notmatch '^(\S+) v(\S+)') { throw "Unrecognised cargo tree package: $line" }
        [void]$included.Add("$($Matches[1])@$($Matches[2])")
    }
    $deps = Get-Content -LiteralPath "$PSScriptRoot/deps.json" -Raw | ConvertFrom-Json
    $mpvBuild = [IO.Path]::GetFileName(([Uri]$deps.libmpv.url).AbsolutePath)
    $notices = [Collections.Generic.List[string]]::new()
    $notices.Add((Get-Content -LiteralPath $template -Raw).TrimEnd())
    $notices.Add("`n## Bundled libmpv build`n")
    $notices.Add("shinchiro mpv-winbuild-cmake: **$mpvBuild** (GPL-licensed).")
    $notices.Add("Pinned build: $($deps.libmpv.url)")
    $notices.Add('Source/build recipes: https://github.com/shinchiro/mpv-winbuild-cmake; mpv source: https://github.com/mpv-player/mpv.')
    $notices.Add("`n## Rust crate licence summary`n")
    $notices.Add("Generated from cargo metadata for $packageName on $platform. Includes reachable runtime and build-time crates; excludes dev-only edges and unrelated workspace packages. Build tools are included for attribution, not claimed as bundled runtime libraries. Licence expressions below are upstream metadata, not a redistribution approval.")
    $notices.Add("`n| Crate | Version | Declared licence | Source |`n| --- | --- | --- | --- |")
    foreach ($crate in ($metadata.packages | Where-Object { $included.Contains("$($_.name)@$($_.version)") -and $_.id -notin $metadata.workspace_members } | Sort-Object name, version)) {
        $licence = if ($crate.license) { $crate.license.Replace('|', '\|') } else { 'See upstream licence file; review required' }
        $source = if ($crate.repository -match '^https://') { $crate.repository } else { "https://crates.io/crates/$($crate.name)/$($crate.version)" }
        $notices.Add("| $($crate.name) | $($crate.version) | $licence | $source |")
    }
    $assets = @($metadata.packages | Where-Object { $_.name -eq 'gpui-kit-assets' -and $included.Contains("$($_.name)@$($_.version)") })
    if ($assets.Count -ne 1) { throw 'Could not identify the bundled GPUI Kit assets.' }
    $assetLicence = Join-Path (Split-Path -Parent $assets[0].manifest_path) 'LICENSE-LUCIDE'
    $notices.Add("`n## GPUI Kit bundled Lucide icons`n")
    $notices.Add((Get-Content -LiteralPath $assetLicence -Raw).TrimEnd())
    # esbuild only emits this file when the bundle contains preserved legal comments.
    if (Test-Path -LiteralPath $bridgeNotices -PathType Leaf) {
        $notices.Add("`n## Bundled bridge licence comments`n`n``````text")
        $notices.Add((Get-Content -LiteralPath $bridgeNotices -Raw).TrimEnd())
        $notices.Add('```')
    }

    # Validate a fresh payload before replacing either output.
    Assert-SafeOutput
    $staging = New-Item -ItemType Directory -Path (Join-Path $dist "package-$([guid]::NewGuid())")
    $package = (New-Item -ItemType Directory -Path (Join-Path $staging.FullName $packageName)).FullName
    foreach ($entry in $inputs.GetEnumerator()) {
        Copy-Item -LiteralPath $entry.Value -Destination (Join-Path $package $entry.Key)
    }
    $notices | Set-Content -LiteralPath (Join-Path $package 'THIRD-PARTY-NOTICES.md') -Encoding utf8NoBOM

    $expected = @($inputs.Keys) + @('THIRD-PARTY-NOTICES.md')
    $sums = foreach ($name in ($expected | Sort-Object)) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $package $name) -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $name"
    }
    $sums | Set-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt') -Encoding ascii

    # Resources::locate requires these four companions beside the exe; never start the GUI.
    . "$PSScriptRoot/pe-imports.ps1"
    foreach ($name in $executables) {
        Assert-StaticCrt (Join-Path $package $name)
    }
    foreach ($name in @('node.exe', 'bridge.mjs', 'libmpv-2.dll', 'yt-dlp.exe')) {
        if (-not (Test-Path -LiteralPath (Join-Path $package $name) -PathType Leaf)) {
            throw "Package self-test: missing companion $name"
        }
    }
    $actual = @(Get-ChildItem -LiteralPath $package -Force)
    if (($actual | Where-Object { $_.PSIsContainer }) -or
        (Compare-Object ($expected + @('SHA256SUMS.txt') | Sort-Object) ($actual.Name | Sort-Object))) {
        throw 'Package self-test: unexpected or missing files.'
    }
    # The manifest covers every payload file; it cannot hash itself.
    foreach ($line in (Get-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt'))) {
        $hash, $name = $line -split '  ', 2
        if ((Get-FileHash -LiteralPath (Join-Path $package $name) -Algorithm SHA256).Hash -ne $hash) {
            throw "Package self-test: SHA-256 mismatch for $name"
        }
    }
    Write-Host "Package self-test passed ($($actual.Count) files)."
    if ($Zip) {
        $pending = Join-Path $staging.FullName 'payload.zip'
        Compress-Archive -LiteralPath $package -DestinationPath $pending
        $bridgeDeps = (Get-Content -Raw -LiteralPath "$root/bridge/package.json" | ConvertFrom-Json).dependencies
        & "$PSScriptRoot/test-package-zip.ps1" -Archive $pending -YoutubeiVersion $bridgeDeps.'youtubei.js'
    }
    if ($Installer) {
        # Setup is stamped, and signed, with $version: the staged app must be that build, made with
        # the update key above. -SkipBuild could otherwise package an older binary.
        $gpuiExe = Join-Path $package 'ytm-revamped-gpui.exe'
        $built = [Diagnostics.FileVersionInfo]::GetVersionInfo($gpuiExe).ProductVersion
        if ($built -cne $version) {
            throw "The staged ytm-revamped-gpui.exe is version '$built', not $version. Run tools/package.ps1 without -SkipBuild."
        }
        $keyLine = @($updateKey -split '\r?\n' | ForEach-Object { $_.Trim() } |
            Where-Object { $_ -and -not $_.StartsWith('#') -and -not $_.StartsWith('untrusted comment:') })[-1]
        if (-not $keyLine -or -not [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($gpuiExe)).Contains($keyLine)) {
            throw 'The staged ytm-revamped-gpui.exe was not built with the update public key in crates/app-runtime/src/updates/public_key.txt. Run tools/package.ps1 without -SkipBuild.'
        }
        # VersionInfoVersion accepts only the numeric part of a semver pre-release or build.
        & $iscc /Q "/DAppVersion=$version" "/DAppNumericVersion=$($version -replace '[-+].*$')" "/DPayloadDir=$package" "/O$($staging.FullName)" (Join-Path $root 'packaging/installer.iss')
        $pendingSetup = Join-Path $staging.FullName ([IO.Path]::GetFileName($setup))
        if (-not (Test-Path -LiteralPath $pendingSetup -PathType Leaf)) { throw 'Inno Setup did not produce the expected setup exe.' }
    }
    Assert-SafeOutput
    if (Test-Path -LiteralPath $destination) { Remove-Item -LiteralPath $destination -Recurse -Force }
    [IO.Directory]::Move($package, $destination)
    Write-Host "Folder: $destination ($((($actual | Measure-Object Length -Sum).Sum)) bytes)"
    if ($Zip) {
        [IO.File]::Move($pending, $archive, $true)
        Write-Host "Zip: $archive ($((Get-Item -LiteralPath $archive).Length) bytes)"
    } elseif (Test-Path -LiteralPath $archive) {
        Remove-Item -LiteralPath $archive -Force
    }
    if ($Installer) {
        [IO.File]::Move($pendingSetup, $setup, $true)
        Write-Host "Installer: $setup ($((Get-Item -LiteralPath $setup).Length) bytes)"
        # A manifest from an earlier build would point updaters at this setup with another signature.
        if (Test-Path -LiteralPath $updateManifest) { Remove-Item -LiteralPath $updateManifest -Force }
        if ($SignKey) {
            cargo run --locked --quiet -p ytm-app-runtime --example update-sign -- sign --key $SignKey --file $setup --version $version
            if (-not (Test-Path -LiteralPath $updateManifest -PathType Leaf)) { throw 'update-sign did not write latest.json.' }
            Write-Host "Update manifest: $updateManifest"
        }
    }
    # Release download checksums for the downloads now in dist (an earlier setup exe is kept);
    # the payload folder keeps its own SHA256SUMS.txt. Staged, then moved like the downloads.
    $downloads = @($archive, $setup) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }
    if ($downloads) {
        $pendingSums = Join-Path $staging.FullName 'SHA256SUMS.txt'
        $downloads | ForEach-Object {
            "$((Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant())  $([IO.Path]::GetFileName($_))"
        } | Set-Content -LiteralPath $pendingSums -Encoding ascii
        [IO.File]::Move($pendingSums, $checksums, $true)
        Write-Host "Checksums: $checksums"
    } elseif (Test-Path -LiteralPath $checksums) {
        Remove-Item -LiteralPath $checksums -Force
    }
} finally {
    $env:CARGO_CACHE_RUSTC_INFO = $rustcInfoCache
    Pop-Location
    if ($staging -and $staging.Parent.FullName -eq $dist) {
        Remove-Item -LiteralPath $staging.FullName -Recurse -Force
    }
}
