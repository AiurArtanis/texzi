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
if ((Get-FileHash -LiteralPath $app).Hash -cne '74B518686550584FA00D87EAA37FAC7AB08C701157910D2CC47E1EA3DA48C846') {
    throw 'Unexpected official Texzi image.'
}

$images = (New-Item -ItemType Directory -Path 'font45-evidence/workbench').FullName
& python -X utf8 (Join-Path $PSScriptRoot 'observe-official.py') $desktop[0].FullName $app $scratch.FullName $images
if ($LASTEXITCODE -ne 0) { throw 'The semantic workbench observation did not complete.' }
& pwsh -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot 'compare-official.ps1') -Evidence $images
if ($LASTEXITCODE -ne 0) { throw 'The alignment and first glyph comparison did not pass.' }
