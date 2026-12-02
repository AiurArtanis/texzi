param([Parameter(Mandatory)][string]$Evidence)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common

function Get-Glyph([string]$ImagePath, $Capture) {
    $image = [System.Drawing.Bitmap]::new($ImagePath)
    try {
        $window = $Capture.rootBounds
        $editor = $Capture.editorFirstLineBounds
        if (!$window -or !$editor) { throw 'The scoped first editor line was not located.' }
        $startX = [int][Math]::Max(0, [Math]::Floor($editor.x - $window.x))
        $startY = [int][Math]::Max(0, [Math]::Floor($editor.y - $window.y))
        $endX = [int][Math]::Min($image.Width, $startX + [Math]::Ceiling(30 * $Capture.scaleFactor))
        $endY = [int][Math]::Min($image.Height, $startY + [Math]::Ceiling($editor.height))
        $ink = [System.Collections.Generic.List[object]]::new()
        for ($y = $startY; $y -lt $endY; $y++) {
            for ($x = $startX; $x -lt $endX; $x++) {
                $color = $image.GetPixel($x, $y)
                if ((($color.R * 299 + $color.G * 587 + $color.B * 114) / 1000) -lt 142) {
                    $ink.Add([pscustomobject]@{ x = $x; y = $y })
                }
            }
        }
        if ($ink.Count -eq 0) { throw 'The scoped first editor line has no visible ink.' }

        $columns = @($ink.x | Sort-Object -Unique)
        $caretWidth = 1
        while ($caretWidth -lt $columns.Count -and ($columns[$caretWidth] - $columns[$caretWidth - 1]) -eq 1) {
            $caretWidth++
        }
        if ($caretWidth -le 2 -and $caretWidth -lt $columns.Count -and ($columns[0] - $startX) -le 2) {
            $ink = @($ink | Where-Object { $_.x -ge $columns[$caretWidth] })
        }
        $xRange = $ink.x | Measure-Object -Minimum -Maximum
        $yRange = $ink.y | Measure-Object -Minimum -Maximum
        $minX = [int]$xRange.Minimum
        $minY = [int]$yRange.Minimum
        $maxX = [int]$xRange.Maximum
        $maxY = [int]$yRange.Maximum
        $pixels = [System.Collections.Generic.List[byte]]::new()
        for ($y = $minY; $y -le $maxY; $y++) {
            for ($x = $minX; $x -le $maxX; $x++) {
                $pixel = $image.GetPixel($x, $y)
                $pixels.Add($pixel.R)
                $pixels.Add($pixel.G)
                $pixels.Add($pixel.B)
            }
        }
        [ordered]@{
            png = [IO.Path]::GetFileName($ImagePath)
            dpi = [int][Math]::Round(96 * $Capture.scaleFactor)
            bounds = @($minX, $minY, $maxX + 1, $maxY + 1)
            inkSize = @($maxX - $minX + 1, $maxY - $minY + 1)
            darkPixels = $ink.Count
            alignedRgbSha256 = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($pixels.ToArray())).ToLowerInvariant()
        }
    } finally {
        $image.Dispose()
    }
}

$mixedPath = Join-Path $Evidence 'mixed'
$controlPath = Join-Path $Evidence 'yahei'
$mixed = Get-Content -LiteralPath (Join-Path $mixedPath 'result.json') -Raw | ConvertFrom-Json
$control = Get-Content -LiteralPath (Join-Path $controlPath 'result.json') -Raw | ConvertFrom-Json
$summary = foreach ($surface in @('txt','md-source','md-return')) {
    $first = Get-Glyph (Join-Path $mixedPath "$surface.png") $mixed.captures.$surface
    $second = Get-Glyph (Join-Path $controlPath "$surface.png") $control.captures.$surface
    [ordered]@{ surface = $surface; equal = $first.alignedRgbSha256 -eq $second.alignedRgbSha256; mixed = $first; control = $second }
}
[ordered]@{ caption = 'Aligned RGB of first CJK glyph'; results = @($summary) } |
    ConvertTo-Json -Depth 7 | Set-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
Get-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
