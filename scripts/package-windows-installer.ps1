[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $CandidateDirectory,
    [Parameter(Mandatory)] [string] $Work,
    [Parameter(Mandatory)] [string] $OutputDirectory
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest
. "$PSScriptRoot/windows-package.ps1"

$commit = (git rev-parse HEAD).Trim()
if ($commit -cne $env:GITHUB_SHA) { throw 'CI checkout mismatch.' }
$candidate = Confirm-WindowsCandidate -Directory $CandidateDirectory -Commit $commit -RunId $env:GITHUB_RUN_ID -RunAttempt $env:GITHUB_RUN_ATTEMPT
$zip = [IO.Compression.ZipFile]::OpenRead($candidate.ZipPath)
try {
    $identity = ConvertFrom-StringData (Read-CandidateEntry $zip 'build-identity.txt')
} finally { $zip.Dispose() }
$version = $identity.version
if ($version -ceq '0.7.2-build2') {
    $numeric = '0.7.2.2'
} elseif ($version -cmatch '^\d+\.\d+\.\d+(?:-dev\.\d+)?$') {
    $numeric = $version.Split('-')[0] + '.0'
} else { throw 'Unexpected package version.' }
$parameters = @('--archive', $candidate.ZipPath, '--sha', $candidate.ZipSha256,
                '--tag', "v$version", '--work', $Work, '--out', $OutputDirectory)
python -B "$PSScriptRoot/windows_installer.py" prepare @parameters
$root = (Resolve-Path -LiteralPath (Join-Path $Work 'App')).Path
$destination = (Resolve-Path -LiteralPath $OutputDirectory).Path
$compiler = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Inno Setup 6\ISCC.exe'
if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) {
    $compiler = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Inno Setup 6\ISCC.exe'
}
if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) { throw 'Inno Setup 6 is missing.' }
Write-Host "Inno Setup $((Get-Item -LiteralPath $compiler).VersionInfo.FileVersion) SHA-256=$((Get-FileHash -LiteralPath $compiler).Hash)"
& $compiler "/DTexziVersion=$version" "/DTexziNumeric=$numeric" "/DPayload=$root" "/O$destination" "$PSScriptRoot/windows-installer.iss"
python -B "$PSScriptRoot/windows_installer.py" inspect @parameters
