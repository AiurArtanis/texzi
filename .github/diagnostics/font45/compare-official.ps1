param([Parameter(Mandatory)][string]$Evidence)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common

function Get-LineEvidence([string]$ImagePath, $Capture) {
    $image = [System.Drawing.Bitmap]::new($ImagePath)
    try {
        $window = $Capture.rootBounds
        $editor = $Capture.editorFirstLineBounds
        if (!$window -or !$editor) { throw 'The scoped first editor line was not located.' }
        # Window screenshots exclude the symmetric horizontal resize border in the UIA bounds.
        $insetX = [Math]::Max(0, ($window.width - $image.Width) / 2)
        $startX = [int][Math]::Max(0, [Math]::Floor($editor.x - $window.x - $insetX))
        $startY = [int][Math]::Max(0, [Math]::Floor($editor.y - $window.y))
        $endX = [int][Math]::Min($image.Width, $startX + [Math]::Ceiling(40 * $Capture.scaleFactor))
        $endY = [int][Math]::Min($image.Height, $startY + [Math]::Ceiling($editor.height))
        $darkCounts = @(for ($x = $startX; $x -lt $endX; $x++) {
            $count = 0
            for ($y = $startY; $y -lt $endY; $y++) {
                $rgb = $image.GetPixel($x, $y)
                if (($rgb.R * 299 + $rgb.G * 587 + $rgb.B * 114) -lt 142000) { $count++ }
            }
            $count
        })
        $caretColumns = @(for ($col = 0; $col -lt $darkCounts.Count; $col++) {
            if ($darkCounts[$col] -ge 0.80 * ($endY - $startY)) { $col }
        })
        if ($caretColumns.Count -gt 2) { throw 'Unexpected tall ink region in the editor crop.' }
        $ink = @(for ($y = $startY; $y -lt $endY; $y++) {
            for ($x = $startX; $x -lt $endX; $x++) {
                if (($x - $startX) -in $caretColumns) { continue }
                $rgb = $image.GetPixel($x, $y)
                if (($rgb.R * 299 + $rgb.G * 587 + $rgb.B * 114) -lt 142000) {
                    [pscustomobject]@{ x = $x; y = $y }
                }
            }
        })
        if (!$ink.Count) { throw 'The scoped first editor line has no visible ink.' }
        $occupiedX = @($ink.x | Sort-Object -Unique)
        $minX = $occupiedX[0]
        $maxX = $occupiedX[-1]
        $yRange = $ink.y | Measure-Object -Minimum -Maximum
        $minY = [int]$yRange.Minimum
        $maxY = [int]$yRange.Maximum
        $pixels = [System.Collections.Generic.List[byte]]::new()
        for ($y = $minY; $y -le $maxY; $y++) {
            for ($x = $minX; $x -le $maxX; $x++) {
                $rgb = $image.GetPixel($x, $y)
                $pixels.Add($rgb.R)
                $pixels.Add($rgb.G)
                $pixels.Add($rgb.B)
            }
        }
        [ordered]@{
            dpi = [int][Math]::Round(96 * $Capture.scaleFactor)
            crop = @($startX, $startY, $endX, $endY)
            inkBounds = @($minX, $minY, ($maxX + 1), ($maxY + 1))
            darkPixels = $ink.Count
            occupiedColumns = @($occupiedX | ForEach-Object { $_ - $startX })
            tallCaretColumns = $caretColumns
            alignedRgbSha256 = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($pixels.ToArray())).ToLowerInvariant()
        }
    } finally {
        $image.Dispose()
    }
}

$scenes = [ordered]@{}
foreach ($name in @('retina','regular','yahei')) {
    $path = Join-Path $Evidence $name
    $observed = Get-Content -LiteralPath (Join-Path $path 'result.json') -Raw | ConvertFrom-Json
    $scenes[$name] = [ordered]@{
        stack = $observed.stack
        activeSourceFamily = $observed.activeSourceFamily
        richPngSha256 = $observed.captures.'md-rich'.pngSha256
        captures = [ordered]@{}
    }
    foreach ($surface in @('txt','md-source','md-return')) {
        $scenes[$name].captures[$surface] = Get-LineEvidence (Join-Path $path "$surface.png") $observed.captures.$surface
    }
}
$comparisons = foreach ($surface in @('txt','md-source','md-return')) {
    $reference = $scenes.yahei.captures[$surface]
    [ordered]@{
        surface = $surface
        retinaRgbMatchesYaHei = $scenes.retina.captures[$surface].alignedRgbSha256 -eq $reference.alignedRgbSha256
        regularRgbMatchesYaHei = $scenes.regular.captures[$surface].alignedRgbSha256 -eq $reference.alignedRgbSha256
    }
}
[ordered]@{ scenes = $scenes; comparedFirstLine = '制度'; comparisons = @($comparisons) } |
    ConvertTo-Json -Depth 9 | Set-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
Get-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
