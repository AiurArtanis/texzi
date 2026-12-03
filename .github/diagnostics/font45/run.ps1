$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:GITHUB_REF -ne 'refs/heads/codex/v043-retina-system-ci') {
    throw 'This font install is scoped to the disposable GitHub-hosted diagnostic job.'
}

$evidence = New-Item -ItemType Directory -Force -Path 'font45-evidence'
$platform = Get-CimInstance Win32_OperatingSystem
[ordered]@{
    commit = $env:GITHUB_SHA
    image = $env:ImageOS
    imageVersion = $env:ImageVersion
    caption = $platform.Caption
    version = $platform.Version
    build = $platform.BuildNumber
    releaseCommit = '4630780c7b2b9e8d35eb9dfc4f5a24726a600140'
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence.FullName 'environment.json')

$fixture = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'texzi-font45')
$archive = Join-Path $fixture.FullName 'Fira_Code_v6.2.zip'
$url = 'https://github.com/tonsky/FiraCode/releases/download/6.2/Fira_Code_v6.2.zip'
& curl.exe --silent --show-error --fail --location --retry 2 --max-time 60 --output $archive $url
if ($LASTEXITCODE -ne 0) { throw 'Fira Code download failed.' }
$sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash
if ($sha -cne '0949915BA8EB24D89FD93D10A7FF623F42830D7C5FFC3ECBF960E4ECAD3E3E79') {
    throw 'Unexpected Fira Code archive hash.'
}

Expand-Archive -LiteralPath $archive -DestinationPath $fixture.FullName
Add-Type @'
using System.Runtime.InteropServices;
public static class Font45Gdi {
    [DllImport("gdi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern int AddFontResourceEx(string path, uint flags, System.IntPtr reserved);
}
'@
$fontKey = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts'
$fontReceipts = foreach ($face in @('Regular', 'Bold', 'Retina')) {
    $name = "FiraCode-$face.ttf"
    $source = Join-Path $fixture.FullName "ttf/$name"
    $systemFile = Join-Path $env:WINDIR "Fonts/$name"
    if (Test-Path -LiteralPath $systemFile) { throw "Font probe source already present for $face." }
    Copy-Item -LiteralPath $source -Destination $systemFile
    New-ItemProperty -LiteralPath $fontKey -Name "Fira Code $face (TrueType)" -PropertyType String -Value $name | Out-Null
    $count = [Font45Gdi]::AddFontResourceEx($systemFile, 0, [IntPtr]::Zero)
    if ($count -lt 1) { throw "AddFontResourceEx failed for $face." }
    [ordered]@{ face = $face; file = $name; sha256 = (Get-FileHash -LiteralPath $systemFile).Hash; installedFaces = $count }
}
[ordered]@{ archiveSha256 = $sha; fonts = @($fontReceipts) } |
    ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence.FullName 'fixture.json')

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$installation) { throw 'Missing x64 compiler.' }
& (Join-Path $installation 'Common7/Tools/Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
$exe = Join-Path $fixture.FullName 'font-runs.exe'
& cl.exe /nologo /std:c++17 /EHsc /utf-8 "/Fo$($fixture.FullName)/font-runs.obj" "/Fe$exe" (Join-Path $PSScriptRoot 'font-runs.cpp') dwrite.lib gdi32.lib user32.lib ole32.lib
if ($LASTEXITCODE -ne 0) { throw 'The native probe did not compile.' }

$rasters = New-Item -ItemType Directory -Path (Join-Path $evidence.FullName 'rasters')
$raw = Join-Path $evidence.FullName 'font-runs.tsv'
$probe = Start-Process -FilePath $exe -ArgumentList @('"' + $rasters.FullName + '"') -WindowStyle Hidden -Wait -PassThru -RedirectStandardOutput $raw -RedirectStandardError (Join-Path $evidence.FullName 'font-runs.stderr.txt')
Get-Content -LiteralPath $raw -Encoding utf8 | Write-Host
if ($probe.ExitCode -eq 10) { throw 'Environment inconclusive. DirectWrite is missing Fira Code Retina, Fira Code, or a required Microsoft YaHei alias.' }
if ($probe.ExitCode -ne 0) { throw "The native font probe exited with code $($probe.ExitCode)." }

& python (Join-Path $PSScriptRoot 'verify.py') $raw (Join-Path $evidence.FullName 'result.json')
if ($LASTEXITCODE -ne 0) { throw 'Native glyph comparison did not pass.' }
