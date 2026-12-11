#requires -Version 7.3
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/pe-imports.ps1"
$scratch = Join-Path ([IO.Path]::GetTempPath()) "ytm-pe-test-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
    $path = Join-Path $scratch 'fixture.exe'
    function Write-Fixture([string[]]$Names, [switch]$Delay) {
        $bytes = [byte[]]::new(2048)
        function Put16($Offset, [uint16]$Value) { [BitConverter]::GetBytes($Value).CopyTo($bytes, $Offset) }
        function Put32($Offset, [uint32]$Value) { [BitConverter]::GetBytes($Value).CopyTo($bytes, $Offset) }
        Put16 0 0x5a4d
        Put32 0x3c 0x80
        Put32 0x80 0x4550
        Put16 0x84 0x8664
        Put16 0x86 1
        Put16 0x94 240
        Put16 0x98 0x20b
        Put32 0x104 16
        $directory = if ($Delay) { 0x170 } else { 0x110 }
        $stride = if ($Delay) { 32 } else { 20 }
        $nameField = if ($Delay) { 4 } else { 12 }
        Put32 $directory 0x1000
        Put32 ($directory + 4) (($Names.Count + 1) * $stride)
        Put32 0x194 0x1000
        Put32 0x198 0x600
        Put32 0x19c 0x200
        for ($i = 0; $i -lt $Names.Count; $i++) {
            $entry = 0x200 + $stride * $i
            if ($Delay) { Put32 $entry 1 }
            Put32 ($entry + $nameField) (0x1200 + 64 * $i)
            [Text.Encoding]::ASCII.GetBytes($Names[$i]).CopyTo($bytes, (0x400 + 64 * $i))
        }
        [IO.File]::WriteAllBytes($path, $bytes)
    }
    function Expect-Failure([scriptblock]$Action, [string]$Pattern) {
        try { & $Action } catch {
            if ($_.Exception.Message -notlike $Pattern) { throw }
            return
        }
        throw "Expected failure matching $Pattern"
    }
    Write-Fixture @('KERNEL32.dll', 'vulkan-1.dll')
    if ((@(Get-PeImports $path) -join ',') -ne 'KERNEL32.dll,vulkan-1.dll') { throw 'Import names differ' }
    Assert-StaticCrt $path
    foreach ($name in @('VCRUNTIME140.dll', 'VCRUNTIME140_1.dll', 'msvcp140.dll', 'MSVCP140_ATOMIC_WAIT.dll')) {
        foreach ($delay in @($false, $true)) {
            Write-Fixture @('KERNEL32.dll', $name) -Delay:$delay
            Expect-Failure { Assert-StaticCrt $path } '*imports*Rebuild*crt-static*'
        }
    }
    Write-Fixture @()
    Assert-StaticCrt $path
    Write-Fixture @('KERNEL32.dll')
    $bytes = [IO.File]::ReadAllBytes($path)
    [BitConverter]::GetBytes([uint32]4294967280).CopyTo($bytes, 0x20c)
    [IO.File]::WriteAllBytes($path, $bytes)
    Expect-Failure { Assert-StaticCrt $path } '*Invalid import RVA*'
    [IO.File]::WriteAllBytes($path, [byte[]]::new(64))
    Expect-Failure { Assert-StaticCrt $path } '*Not a PE file*'
    Write-Host 'PE import tests passed (13 cases).'
} finally {
    Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $scratch
}
