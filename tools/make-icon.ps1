# Regenerate the committed artwork on Windows: pwsh tools/make-icon.ps1
[CmdletBinding()]
param([string]$EvidenceDirectory)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot '../crates/app/assets'
[xml]$svg = Get-Content -LiteralPath (Join-Path $assets 'app.svg') -Raw
if ($svg.svg.viewBox -ne '0 0 256 256') { throw 'Expected a 256 px SVG viewBox.' }
$sizes = @(16, 20, 24, 32, 40, 48, 64, 256)
if ($EvidenceDirectory) {
    New-Item -ItemType Directory -Force -Path $EvidenceDirectory | Out-Null
}

function Render-Mark([int]$size) {
    $large = [System.Drawing.Bitmap]::new($size * 4, $size * 4)
    $graphics = [System.Drawing.Graphics]::FromImage($large)
    try {
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $graphics.ScaleTransform($size * 4 / 256, $size * 4 / 256)
        # The design source uses only circles and polygons; reject unsupported shapes.
        foreach ($shape in $svg.svg.ChildNodes) {
            switch ($shape.LocalName) {
                'circle' {
                    [single]$r = $shape.r
                    [single]$x = [single]$shape.cx - $r
                    [single]$y = [single]$shape.cy - $r
                    if ($shape.fill -ne 'none') {
                        $brush = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml($shape.fill))
                        try { $graphics.FillEllipse($brush, $x, $y, 2 * $r, 2 * $r) }
                        finally { $brush.Dispose() }
                    } else {
                        $pen = [System.Drawing.Pen]::new([System.Drawing.ColorTranslator]::FromHtml($shape.stroke), [single]$shape.'stroke-width')
                        try { $graphics.DrawEllipse($pen, $x, $y, 2 * $r, 2 * $r) }
                        finally { $pen.Dispose() }
                    }
                }
                'polygon' {
                    [System.Drawing.PointF[]]$points = foreach ($pair in $shape.points.Split(' ')) {
                        $xy = $pair.Split(',')
                        [System.Drawing.PointF]::new([single]$xy[0], [single]$xy[1])
                    }
                    $brush = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml($shape.fill))
                    try { $graphics.FillPolygon($brush, $points) }
                    finally { $brush.Dispose() }
                }
                default { throw "Unsupported SVG shape: $($shape.LocalName)" }
            }
        }
        $bitmap = [System.Drawing.Bitmap]::new($size, $size)
        $scaled = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $scaled.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBilinear
            $scaled.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
            $scaled.DrawImage($large, [System.Drawing.Rectangle]::new(0, 0, $size, $size))
        } finally { $scaled.Dispose() }
        return $bitmap
    } finally {
        $graphics.Dispose()
        $large.Dispose()
    }
}

$entries = foreach ($size in $sizes) {
    $bitmap = Render-Mark $size
    $stream = [System.IO.MemoryStream]::new()
    $writer = [System.IO.BinaryWriter]::new($stream)
    try {
        if ($EvidenceDirectory -and $size -in @(16, 32, 256)) {
            $bitmap.Save((Join-Path $EvidenceDirectory "app-$size.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        }
        if ($size -eq 256) {
            $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
            [System.IO.File]::WriteAllBytes((Join-Path $assets 'app-256.png'), $stream.ToArray())
        } else {
            # ICO DIBs store bottom-up BGRA pixels followed by a DWORD-aligned AND mask.
            $maskStride = [int]([Math]::Ceiling($size / 32.0) * 4)
            $writer.Write([uint32]40)
            $writer.Write([int32]$size)
            $writer.Write([int32]($size * 2))
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]0)
            $writer.Write([uint32]($size * $size * 4 + $maskStride * $size))
            $writer.Write([byte[]]::new(16))
            for ($y = $size - 1; $y -ge 0; $y--) {
                for ($x = 0; $x -lt $size; $x++) {
                    $p = $bitmap.GetPixel($x, $y)
                    $writer.Write([byte[]]@($p.B, $p.G, $p.R, $p.A))
                }
            }
            for ($y = $size - 1; $y -ge 0; $y--) {
                $mask = [byte[]]::new($maskStride)
                for ($x = 0; $x -lt $size; $x++) {
                    if ($bitmap.GetPixel($x, $y).A -eq 0) {
                        $index = [int][Math]::Floor($x / 8)
                        $mask[$index] = $mask[$index] -bor (0x80 -shr ($x % 8))
                    }
                }
                $writer.Write($mask)
            }
        }
        [pscustomobject]@{ Size = $size; Bytes = $stream.ToArray() }
    } finally {
        $writer.Dispose()
        $stream.Dispose()
        $bitmap.Dispose()
    }
}

$ico = [System.IO.MemoryStream]::new()
$writer = [System.IO.BinaryWriter]::new($ico)
try {
    $writer.Write([uint16]0)
    $writer.Write([uint16]1)
    $writer.Write([uint16]$entries.Count)
    $offset = 6 + 16 * $entries.Count
    foreach ($entry in $entries) {
        $dimension = if ($entry.Size -eq 256) { 0 } else { $entry.Size }
        $writer.Write([byte[]]@($dimension, $dimension, 0, 0))
        $writer.Write([uint16]1)
        $writer.Write([uint16]32)
        $writer.Write([uint32]$entry.Bytes.Length)
        $writer.Write([uint32]$offset)
        $offset += $entry.Bytes.Length
    }
    foreach ($entry in $entries) { $writer.Write([byte[]]$entry.Bytes) }
    [System.IO.File]::WriteAllBytes((Join-Path $assets 'app.ico'), $ico.ToArray())
} finally {
    $writer.Dispose()
    $ico.Dispose()
}
