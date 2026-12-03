param(
    [Parameter(Mandatory)][string]$Evidence,
    [Parameter(Mandatory)][string]$BaselineGuiSha256,
    [Parameter(Mandatory)][string]$CandidateGuiSha256
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common

function Get-InkRow($Image, [int]$Left, [int]$Width, [int]$Y) {
    for ($x = $Left; $x -lt $Left + $Width; $x++) {
        $rgb = $Image.GetPixel($x, $Y)
        ($rgb.R * 299 + $rgb.G * 587 + $rgb.B * 114) -lt 142000
    }
}

function Get-LineEvidence([string]$ImagePath, $Capture) {
    if (!$Capture.editorFirstLineBounds -or !$Capture.rootBounds -or $Capture.scaleFactor -ne 1) {
        throw 'The synthetic first line must have a scoped caret and render at 96 DPI.'
    }
    if ((Get-FileHash -LiteralPath $ImagePath).Hash -ne $Capture.pngSha256) {
        throw "Unexpected capture bytes: $ImagePath"
    }
    $image = [System.Drawing.Bitmap]::new($ImagePath)
    try {
        if ($image.Width -ne $Capture.width -or $image.Height -ne $Capture.height) {
            throw 'The bitmap dimensions disagree with the captured window.'
        }
        $window = $Capture.rootBounds
        $editor = $Capture.editorFirstLineBounds
        $insetX = [Math]::Max(0, ($window.width - $image.Width) / 2)
        # Recovery selects the end of 制度. UIA x is the caret, two 16 DIP glyphs
        # to the right of the line start. The crop stops before the caret.
        $caretX = [int][Math]::Round($editor.x - $window.x - $insetX)
        $startY = [int][Math]::Round($editor.y - $window.y)
        $height = [int][Math]::Round($editor.height)
        if ($caretX -lt 32 -or $caretX -gt $image.Width -or $startY -lt 0 -or
            $height -lt 16 -or $startY + $height -gt $image.Height) {
            throw 'The caret-relative first line falls outside its bitmap.'
        }
        $firstRows = [Collections.Generic.List[object]]::new()
        $neighborPixels = 0
        for ($y = $startY; $y -lt $startY + $height; $y++) {
            $row = @(Get-InkRow $image ($caretX - 32) 16 $y)
            $firstRows.Add($row)
            $neighborPixels += @(Get-InkRow $image ($caretX - 16) 14 $y | Where-Object { $_ }).Count
        }
        [pscustomobject]@{
            caret = @($caretX, $startY, $height)
            firstRows = $firstRows
            neighborPixels = $neighborPixels
        }
    } finally {
        $image.Dispose()
    }
}

function Get-FirstBar($Rows) {
    for ($y = 0; $y -lt $Rows.Count; $y++) {
        $streak = 0
        foreach ($hasInk in $Rows[$y]) {
            $streak = if ($hasInk) { $streak + 1 } else { 0 }
            if ($streak -ge 5) { return $y }
        }
    }
    throw 'The first horizontal stroke of 制 was not found in the baseline crop.'
}

$sample = [Text.Encoding]::UTF8.GetBytes("制度`r`nA制度B 012`r`n")
$sampleSha = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($sample))
$families = @{ retina = @('Fira Code Retina'); regular = @('Fira Code'); yahei = @('微软雅黑', 'Microsoft YaHei') }
$reports = [ordered]@{}
$expectedImages = @{ baseline = $BaselineGuiSha256; candidate = $CandidateGuiSha256 }
$errors = [Collections.Generic.List[string]]::new()
foreach ($scene in @('retina', 'regular', 'yahei')) {
    $observations = @{}
    foreach ($case in @('baseline', 'candidate')) {
        $path = Join-Path $Evidence "$case/$scene"
        $manifest = Get-Content -LiteralPath (Join-Path $path 'result.json') -Raw | ConvertFrom-Json
        if ($manifest.appSha256 -ne $expectedImages[$case] -or $manifest.observation -ne 'passed' -or
            !$manifest.windowClosed -or $manifest.observerVersion -cne 'agent-desktop 1.3.1' -or
            $manifest.activeSourceFamily -notin $families[$scene] -or
            $manifest.syntheticFilesAfter.'sample.txt' -ne $sampleSha -or
            $manifest.syntheticFilesAfter.'sample.md' -ne $sampleSha) {
            throw "Unexpected workbench capture provenance for $case/$scene."
        }
        $observations[$case] = $manifest
    }

    $report = [ordered]@{ activeSourceFamily = $observations.candidate.activeSourceFamily; surfaces = [ordered]@{} }
    foreach ($surface in @('txt', 'md-source', 'md-return')) {
        $baselinePath = Join-Path $Evidence "baseline/$scene/$surface.png"
        $candidatePath = Join-Path $Evidence "candidate/$scene/$surface.png"
        $before = Get-LineEvidence $baselinePath $observations.baseline.captures.$surface
        $after = Get-LineEvidence $candidatePath $observations.candidate.captures.$surface
        $bar = Get-FirstBar $before.firstRows
        $afterBar = Get-FirstBar $after.firstRows
        if ($bar -lt 3) { throw 'There is no space to assess the three rows above the baseline stroke.' }
        $rows = ($bar - 3)..($bar - 1)
        $baselineInk = @($rows | ForEach-Object { $before.firstRows[$_] } | Where-Object { $_ }).Count
        $candidateInk = @($rows | ForEach-Object { $after.firstRows[$_] } | Where-Object { $_ }).Count
        $sameCaret = ($before.caret -join ',') -eq ($after.caret -join ',')
        $report.surfaces[$surface] = [ordered]@{
            baselineCaret = $before.caret
            candidateCaret = $after.caret
            baselineBarRow = $bar
            candidateBarRow = $afterBar
            baselineUpperInk = $baselineInk
            candidateUpperInk = $candidateInk
            baselineNeighborInk = $before.neighborPixels
            candidateNeighborInk = $after.neighborPixels
            sameCaret = $sameCaret
        }
        if ($baselineInk -ne 0 -or $candidateInk -lt 4 -or [Math]::Abs($afterBar - $bar) -gt 1 -or !$before.neighborPixels -or
            !$after.neighborPixels -or !$sameCaret) {
            $errors.Add("$scene/$surface did not show the expected stroke restoration at the same caret position.")
        }
    }
    $reports[$scene] = $report
}
[ordered]@{ fixtureSha256 = $sampleSha; scenes = $reports; errors = @($errors) } |
    ConvertTo-Json -Depth 9 | Set-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
Get-Content -LiteralPath (Join-Path $Evidence 'comparison.json')
if ($errors.Count) { throw ($errors -join ' ') }
