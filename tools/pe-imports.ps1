#requires -Version 7.3
# Read PE32+ x64 import names without loading or executing the image.
function Get-PeImports([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    function U16([long]$Offset) { [BitConverter]::ToUInt16($bytes, $Offset) }
    function U32([long]$Offset) { [BitConverter]::ToUInt32($bytes, $Offset) }
    if ((U16 0) -ne 0x5a4d) { throw "Not a PE file: $Path" }
    $pe = [long](U32 0x3c)
    if ((U32 $pe) -ne 0x4550 -or (U16 ($pe + 4)) -ne 0x8664) {
        throw "Not an x64 PE file: $Path"
    }
    $optional = $pe + 24
    $optionalSize = U16 ($pe + 20)
    if ($optionalSize -lt 240 -or (U16 $optional) -ne 0x20b -or (U32 ($optional + 108)) -lt 14) {
        throw "Invalid PE32+ optional header: $Path"
    }
    $sections = @(for ($i = 0; $i -lt (U16 ($pe + 6)); $i++) {
        $section = $optional + $optionalSize + 40 * $i
        [pscustomobject]@{
            Rva = [long](U32 ($section + 12))
            Size = [long](U32 ($section + 16))
            Offset = [long](U32 ($section + 20))
        }
    })
    function Resolve-Rva([long]$Rva, [long]$Size) {
        foreach ($section in $sections) {
            $delta = $Rva - $section.Rva
            $offset = $section.Offset + $delta
            if ($delta -ge 0 -and $delta + $Size -le $section.Size -and $offset + $Size -le $bytes.Length) {
                return $offset
            }
        }
        throw "Invalid import RVA in $Path"
    }
    # Ordinary imports and RVA-based delay imports both create runtime dependencies.
    foreach ($table in @(@{ Index = 1; Stride = 20; Name = 12 }, @{ Index = 13; Stride = 32; Name = 4 })) {
        $directory = $optional + 112 + 8 * $table.Index
        $rva = [long](U32 $directory)
        $size = [long](U32 ($directory + 4))
        if ($rva -eq 0 -and $size -eq 0) { continue }
        if ($rva -eq 0 -or $size -lt $table.Stride) { throw "Invalid import directory in $Path" }
        $offset = Resolve-Rva $rva $size
        $terminated = $false
        for ($entry = $offset; $entry + $table.Stride -le $offset + $size; $entry += $table.Stride) {
            $nonzero = $false
            for ($field = 0; $field -lt $table.Stride; $field += 4) {
                if ((U32 ($entry + $field)) -ne 0) { $nonzero = $true }
            }
            if (-not $nonzero) { $terminated = $true; break }
            if ($table.Index -eq 13 -and (U32 $entry) -ne 1) { throw "Unsupported delay import in $Path" }
            $nameRva = U32 ($entry + $table.Name)
            $name = Resolve-Rva $nameRva 1
            $end = [Array]::IndexOf($bytes, [byte]0, [int]$name)
            if ($end -le $name) { throw "Invalid import name in $Path" }
            $null = Resolve-Rva $nameRva ($end - $name + 1)
            [Text.Encoding]::ASCII.GetString($bytes, $name, $end - $name)
        }
        if (-not $terminated) { throw "Unterminated import table in $Path" }
    }
}

function Assert-StaticCrt([string]$Path) {
    $imports = @(Get-PeImports $Path)
    $dynamicCrt = @($imports | Where-Object { $_ -match '^(VCRUNTIME140|MSVCP140).*\.dll$' })
    if ($dynamicCrt.Count) {
        throw "Package self-test: $([IO.Path]::GetFileName($Path)) imports $($dynamicCrt -join ', '). Rebuild with target-feature=+crt-static."
    }
    Write-Host "Static CRT self-test passed: $([IO.Path]::GetFileName($Path))"
}
