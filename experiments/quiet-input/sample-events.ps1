#requires -Version 7.0
param(
    [Parameter(Mandatory)] [string] $TestExe,
    [Parameter(Mandatory)] [string] $OutputDirectory,
    [ValidateRange(1,100)] [int] $Rounds = 20
)
$ErrorActionPreference = 'Stop'
$exe = (Get-Item -LiteralPath $TestExe).FullName
$outputRoot = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$compilerNames = @('cargo','rustc','clang','clang++','ld.lld','lld','lld-link','cl','link','x86_64-w64-mingw32-clang')
$expected = (Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot cases.json) | ConvertFrom-Json).Count * 2
$fixtureTests = @(& $exe --list | ForEach-Object {
    if ($_ -cmatch '^(quiet_input_tests::[a-zA-Z0-9_]+): test$') { $Matches[1] }
})
if ($LASTEXITCODE -ne 0 -or 2 * $fixtureTests.Count -ne $expected) {
    throw 'The test executable does not contain the expected set of historical input tests.'
}
$receipt = [ordered]@{
    exe = $exe
    sha256 = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    windows = [Environment]::OSVersion.Version.ToString()
    start = [DateTimeOffset]::Now.ToString('o')
    rounds = @()
}
$rows = [System.Collections.Generic.List[object]]::new()
try {
    for ($i=0; $i -le $Rounds; $i++) {
        # Round zero warms the fixture and DLLs. Each measured round uses a fresh process.
        $seen = [System.Collections.Generic.HashSet[string]]::new()
        $observe = {
            foreach ($proc in (Get-Process -Name $compilerNames -ErrorAction SilentlyContinue)) {
                [void]$seen.Add("$($proc.ProcessName)/$($proc.Id)")
            }
        }
        & $observe
        if ($seen.Count) { throw "Compiler present before round $i. Keep this run as exploratory." }
        $err = Join-Path $outputRoot "round-$i.stderr"
        $out = Join-Path $outputRoot "round-$i.stdout"
        $started = [DateTimeOffset]::Now
        $child = Start-Process -FilePath $exe -ArgumentList (@('--exact','--test-threads=1','--nocapture') + $fixtureTests) -WindowStyle Hidden -PassThru -RedirectStandardError $err -RedirectStandardOutput $out
        do {
            & $observe
            if (([DateTimeOffset]::Now - $started).TotalSeconds -gt 60 -and !$child.HasExited) {
                $child.Kill()
                [void]$child.WaitForExit(5000)
                throw "Round $i exceeded 60 seconds"
            }
        } until ($child.WaitForExit(100))
        & $observe
        $receipt.rounds += @{ round=$i; pid=$child.Id; exitCode=$child.ExitCode; start=$started.ToString('o'); end=[DateTimeOffset]::Now.ToString('o'); overlapping=@($seen) }
        if ($child.ExitCode -ne 0 -or $seen.Count) { throw "Round $i failed or overlapped compilation, see receipt." }
        $events = @(Get-Content -LiteralPath $err | ForEach-Object {
            if ($_ -match '^QUIET_TIMING (.+)$') { $Matches[1] | ConvertFrom-Json }
        })
        if ($events.Count -ne $expected) { throw "Incomplete measurements in round $i" }
        if ($i -gt 0) { $rows.AddRange([object[]]$events) }
    }
    $summary = foreach ($group in ($rows | Group-Object id,eol)) {
        $n = $group.Count
        $dispatch = @($group.Group | ForEach-Object { [int]$_.dispatchUs[-1] } | Sort-Object)
        $commit = @($group.Group | ForEach-Object { [int]$_.throughCoreCommitUs[-1] } | Sort-Object)
        $p95 = [int][math]::Ceiling(.95*$n)-1
        $lo = [int][math]::Floor(($n-1)/2)
        $hi = [int][math]::Floor($n/2)
        [pscustomobject]@{ id=$group.Group[0].id; eol=$group.Group[0].eol; n=$n;
            dispatchMedianUs=($dispatch[$lo]+$dispatch[$hi])/2; dispatchP95Us=$dispatch[$p95];
            coreMedianUs=($commit[$lo]+$commit[$hi])/2; coreP95Us=$commit[$p95] }
    }
    $summary | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $outputRoot 'summary.json')
} finally {
    $receipt.end = [DateTimeOffset]::Now.ToString('o')
    $receipt | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $outputRoot 'run.json')
}
