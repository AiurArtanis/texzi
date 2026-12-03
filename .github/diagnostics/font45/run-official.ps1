param([Parameter(Mandatory)][string]$CandidateReceipt)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:GITHUB_REF -ne 'refs/heads/codex/v043-retina-system-ci') {
    throw 'The official workbench diagnostic is limited to the disposable Windows runner.'
}

function Invoke-PinnedDownload($Url, $Path, $Sha) {
    & curl.exe --silent --show-error --fail --location --retry 2 --max-time 90 --output $Path $Url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $Path).Hash -cne $Sha) { throw "Unexpected bytes for $Url." }
}

$scratch = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'texzi-font45-workbench')
$tool = New-Item -ItemType Directory -Path (Join-Path $scratch.FullName 'tool')
$desktopArchive = Join-Path $scratch.FullName 'desktop.tar.gz'
Invoke-PinnedDownload 'https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/agent-desktop-v1.3.1-x86_64-pc-windows-msvc.tar.gz' $desktopArchive '6EE4B1E078F4E78792E79F16E32E4A78B9919464AA3C55629B7E27ED53A08C13'
& tar.exe -xzf $desktopArchive -C $tool.FullName
if ($LASTEXITCODE -ne 0) { throw 'Agent Desktop archive extraction failed.' }
$desktop = @(Get-ChildItem -LiteralPath $tool.FullName -Recurse -File -Filter agent-desktop.exe)
if ($desktop.Count -ne 1 -or (Get-FileHash -LiteralPath $desktop[0].FullName).Hash -cne 'A7EF5E539FB97287A35EB9ED49D3803B4D6BD705BC4106EB28617229F9BE679E') {
    throw 'Unexpected Agent Desktop image.'
}

$releaseArchive = Join-Path $scratch.FullName 'texzi-4630780-win-x64.zip'
Invoke-PinnedDownload 'https://github.com/AiurArtanis/texzi/releases/download/v0.4.2/texzi-4630780-win-x64.zip' $releaseArchive 'E04E19F5BF6CE6B254F42B91DDB50509050DE42F5161BEA1F94C05C6ADB2452A'
$package = Join-Path $scratch.FullName 'package'
Expand-Archive -LiteralPath $releaseArchive -DestinationPath $package
$app = Join-Path $package 'texzi-app.exe'
$officialAppSha256 = '74B518686550584FA00D87EAA37FAC7AB08C701157910D2CC47E1EA3DA48C846'
if ((Get-FileHash -LiteralPath $app).Hash -cne $officialAppSha256) {
    throw 'Unexpected official Texzi image.'
}

$candidate = Get-Content -LiteralPath $CandidateReceipt -Raw | ConvertFrom-Json
$candidateApp = Join-Path $candidate.package 'texzi-app.exe'
$candidateCli = Join-Path $candidate.package 'texzi.exe'
if ((Get-FileHash -LiteralPath $candidateApp).Hash -ne $candidate.guiSha256 -or
    (Get-FileHash -LiteralPath $candidateCli).Hash -ne $candidate.cliSha256 -or
    $candidate.target -ne 'x86_64-pc-windows-msvc') {
    throw 'The candidate no longer matches its verified artifact receipt.'
}

$versionEvidence = foreach ($flag in @('--version', '-V')) {
    $stderr = Join-Path $scratch.FullName "cli-version-$($flag.TrimStart('-')).stderr.txt"
    $output = & $candidateCli $flag 2>$stderr
    if ($LASTEXITCODE -ne 0 -or @($output).Count -ne 1 -or $output -cne 'texzi 0.4.3' -or
        (Get-Item -LiteralPath $stderr).Length) {
        throw "Unexpected result for the verified candidate CLI $flag."
    }
    [ordered]@{ argument = $flag; stdout = $output; exitCode = 0; stderrBytes = 0 }
}
@($versionEvidence) | ConvertTo-Json -AsArray | Set-Content -LiteralPath 'font45-evidence/candidate-cli.json'

$images = (New-Item -ItemType Directory -Path 'font45-evidence/workbench').FullName
function Invoke-Workbench($Name, $AppPath, $AppHash) {
    $caseScratch = (New-Item -ItemType Directory -Path (Join-Path $scratch.FullName $Name)).FullName
    $caseEvidence = (New-Item -ItemType Directory -Path (Join-Path $images $Name)).FullName
    & python -X utf8 (Join-Path $PSScriptRoot 'observe-official.py') $desktop[0].FullName $AppPath $caseScratch $caseEvidence $AppHash
    if ($LASTEXITCODE -ne 0) { throw "The semantic workbench observation did not complete for $Name." }
}
Invoke-Workbench 'baseline' $app $officialAppSha256
Invoke-Workbench 'candidate' $candidateApp $candidate.guiSha256
& (Join-Path $PSScriptRoot 'compare-official.ps1') -Evidence $images `
    -BaselineGuiSha256 $officialAppSha256 -CandidateGuiSha256 $candidate.guiSha256
