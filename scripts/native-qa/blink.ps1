# Only the lossless current synthetic editor or draft, passed in memory.
$ErrorActionPreference = 'Stop'
$inputData = [Console]::In.ReadToEnd() | ConvertFrom-Json
$r = $inputData.rect
$compare = $inputData.kind -eq 'compare'
$expected = if ($compare) { 11 } else { 10 }
if ($inputData.frames.Count -ne $expected -or $r.w -lt 100 -or $r.h -lt 10) { exit 1 }
switch ($inputData.kind) {
    'compare' { $minX = 0; $maxX = 32 }
    'origin' { $minX = 0; $maxX = 4 }
    'returned' { $minX = 0; $maxX = 4 }
    'empty'  { $minX = 0; $maxX = 32 }
    'filled' { $minX = 35; $maxX = 150 }
    default { exit 1 }
}
$states = @{}
$last = ''
$changes = 0
$seen = 0
foreach ($image in $inputData.frames) {
    $stream = [IO.MemoryStream]::new([Convert]::FromBase64String($image))
    $src = [Drawing.Bitmap]::new($stream)
    try {
        $bounds = [Drawing.Rectangle]::new($r.x, $r.y, $r.w, $r.h)
        $format = [Drawing.Imaging.PixelFormat]::Format32bppArgb
        $data = $src.LockBits($bounds, [Drawing.Imaging.ImageLockMode]::ReadOnly, $format)
        try {
            $bytes = [byte[]]::new(4 * $r.w * $r.h)
            for ($y = 0; $y -lt $r.h; ++$y) {
                $address = [IntPtr]::Add($data.Scan0, $y * $data.Stride)
                [Runtime.InteropServices.Marshal]::Copy($address, $bytes, 4 * $y * $r.w, 4 * $r.w)
            }
        } finally { $src.UnlockBits($data) }
    } finally { $src.Dispose(); $stream.Dispose() }
    $key = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
    if ($last -and $key -ne $last) { ++$changes }
    if ($compare -and ++$seen -eq 11) {
        if ($states.Count -ne 2) { exit 1 }
        if ($states.ContainsKey($key)) { exit 21 }
        exit 22
    }
    $last = $key
    $states[$key] = $bytes
}
if ($states.Count -ne 2 -or $changes -lt 2) { exit 1 }
$keys = @($states.Keys)
$a = $states[$keys[0]]
$b = $states[$keys[1]]
$xs = [Collections.Generic.HashSet[int]]::new()
$ys = [Collections.Generic.HashSet[int]]::new()
$count = 0
for ($i = 0; $i -lt $a.Length; $i += 4) {
    if ([BitConverter]::ToInt32($a, $i) -eq [BitConverter]::ToInt32($b, $i)) { continue }
    $x = ($i / 4) % $r.w
    $y = [Math]::Floor($i / 4 / $r.w)
    if ($x -gt $maxX -or $x -lt $minX -or $y -gt 64 -or [Math]::Abs([int]$a[$i+1] - [int]$b[$i+1]) -lt 32) { exit 1 }
    [void]$xs.Add($x)
    [void]$ys.Add($y)
    ++$count
}
if ($xs.Count -notin 1..3 -or $ys.Count -notin 10..48 -or $count -ne $xs.Count * $ys.Count) { exit 1 }
foreach ($axis in @('xs','ys')) {
    $span = (Get-Variable -Name $axis -ValueOnly) | Measure-Object -Minimum -Maximum
    if ($span.Maximum - $span.Minimum + 1 -ne $span.Count) { exit 1 }
}
exit 0
