[CmdletBinding()]
param([switch]$Pin)
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$manifestPath = Join-Path $PSScriptRoot 'deps.json'
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$downloads = Join-Path $root 'vendor\.downloads'
New-Item -ItemType Directory -Force -Path $downloads | Out-Null

foreach ($prop in $manifest.PSObject.Properties) {
    $name = $prop.Name
    $dep = $prop.Value
    $fileName = [IO.Path]::GetFileName(([Uri]$dep.url).AbsolutePath)
    $file = Join-Path $downloads $fileName
    if (-not (Test-Path -LiteralPath $file)) {
        Write-Host "Downloading ${name}"
        Invoke-WebRequest -Uri $dep.url -OutFile $file
    }
    $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Pin) {
        $dep.sha256 = $hash
        Write-Host "${name}: pinned ${hash}"
    } elseif ($dep.sha256 -ne $hash) {
        throw "${name}: SHA-256 mismatch (expected $($dep.sha256), got ${hash}). Delete ${file} or re-pin deliberately."
    }

    $dest = Join-Path $root $dep.dest
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dest) | Out-Null
    if ($dep.PSObject.Properties.Name -contains 'extract') {
        $tmp = [IO.Path]::GetFullPath((Join-Path $downloads "${name}-extract"))
        if (-not $tmp.StartsWith(([IO.Path]::GetFullPath($downloads) + [IO.Path]::DirectorySeparatorChar), [StringComparison]::OrdinalIgnoreCase)) {
            throw "${name}: extraction directory is outside downloads"
        }
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $tmp | Out-Null
        # Windows bsdtar supports 7z and drive-letter paths; Git's tar does not.
        & "$env:SystemRoot\System32\tar.exe" -xf $file -C $tmp
        if ($LASTEXITCODE -ne 0) { throw "${name}: extraction failed" }
        $found = Get-ChildItem -LiteralPath $tmp -Recurse -Filter $dep.extract | Select-Object -First 1
        if (-not $found) { throw "${name}: $($dep.extract) not found in archive" }
        Copy-Item -LiteralPath $found.FullName -Destination $dest -Force
        Remove-Item -LiteralPath $tmp -Recurse -Force
    } else {
        Copy-Item -LiteralPath $file -Destination $dest -Force
    }
    Write-Host "${name} -> $($dep.dest)"
}

if ($Pin) {
    $manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $manifestPath -Encoding utf8
}
