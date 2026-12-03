param([Parameter(Mandatory)][string]$Spec)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repository = 'AiurArtanis/texzi'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:GITHUB_REF -ne 'refs/heads/codex/v043-retina-system-ci' -or $env:GITHUB_REPOSITORY -ne $repository) {
    throw 'Candidate verification is limited to the disposable Windows diagnostic job.'
}

. (Join-Path $PSScriptRoot '../../../scripts/windows-package.ps1')
$expected = Get-Content -LiteralPath $Spec -Raw | ConvertFrom-Json
foreach ($field in @('runId', 'runAttempt', 'artifactId')) {
    if ([string]$expected.$field -notmatch '^[1-9][0-9]*$') { throw "Invalid candidate $field." }
}
foreach ($field in @('baseSha', 'headSha', 'mergeSha', 'treeSha')) {
    if ([string]$expected.$field -cnotmatch '^[0-9a-f]{40}$') { throw "Invalid candidate $field." }
}
foreach ($field in @('artifactSha256', 'zipSha256', 'guiSha256', 'cliSha256')) {
    if ([string]$expected.$field -notmatch '^[0-9a-f]{64}$') { throw "Invalid candidate $field." }
}

$runId, $attempt, $artifactId = $expected.runId, $expected.runAttempt, $expected.artifactId
$evidence = New-Item -ItemType Directory -Force -Path 'font45-evidence'
$run = gh api "repos/$repository/actions/runs/$runId/attempts/$attempt" | ConvertFrom-Json
$pr = gh api "repos/$repository/pulls/58" | ConvertFrom-Json
[ordered]@{
    runId = $run.id
    runAttempt = $run.run_attempt
    workflowPath = $run.path
    event = $run.event
    conclusion = $run.conclusion
    headSha = $run.head_sha
    repository = $run.repository.full_name
    pullRequest = $pr.number
    pullRequestHead = $pr.head.sha
    pullRequestBase = $pr.base.ref
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence.FullName 'run-selection.json')
if ($run.path -ne '.github/workflows/windows-ci.yml' -or $run.event -ne 'pull_request' -or
    $run.conclusion -ne 'success' -or $run.repository.full_name -ne $repository -or
    $run.head_sha -ne $expected.headSha -or $run.run_attempt -ne $attempt -or
    $pr.number -ne 58 -or $pr.head.sha -ne $expected.headSha -or $pr.base.ref -ne 'main') {
    throw 'Expected the successful Windows CI attempt for PR #58 and the pinned head.'
}

$merge = gh api "repos/$repository/commits/$($expected.mergeSha)" | ConvertFrom-Json
if ($merge.sha -ne $expected.mergeSha -or $merge.commit.tree.sha -ne $expected.treeSha -or @($merge.parents).Count -ne 2 -or
    $merge.parents[0].sha -ne $expected.baseSha -or $merge.parents[1].sha -ne $expected.headSha) {
    throw 'The pinned test merge does not have the expected GitHub parents.'
}

$artifactName = "texzi-win-x64-$($expected.mergeSha)-attempt-$attempt"
$artifacts = gh api "repos/$repository/actions/runs/$runId/artifacts?per_page=100" | ConvertFrom-Json
$matching = @($artifacts.artifacts | Where-Object { $_.name -ceq $artifactName })
if ($matching.Count -ne 1 -or $matching[0].id -ne $artifactId -or $matching[0].expired -or
    $matching[0].digest -ne "sha256:$($expected.artifactSha256)") {
    throw 'Expected one unexpired artifact with the pinned Actions ID, name and container digest.'
}

$scratch = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'texzi-font45-candidate')
$download = Join-Path $scratch.FullName 'original'
gh run download $runId --repo $repository --name $artifactName --dir $download
$candidate = Confirm-WindowsCandidate -Directory $download -Commit $expected.mergeSha `
    -RunId $runId -RunAttempt $attempt -ApprovedZipHash $expected.zipSha256
if ($candidate.ExeSha256 -ne $expected.guiSha256 -or $candidate.CliExeSha256 -ne $expected.cliSha256) {
    throw 'A candidate EXE SHA-256 does not match the pinned value.'
}
$package = Join-Path $scratch.FullName 'package'
Expand-Archive -LiteralPath $candidate.ZipPath -DestinationPath $package
if ((Get-FileHash -LiteralPath (Join-Path $package 'texzi-app.exe')).Hash -ne $expected.guiSha256 -or
    (Get-FileHash -LiteralPath (Join-Path $package 'texzi.exe')).Hash -ne $expected.cliSha256) {
    throw 'The extracted candidate executables do not match the verified ZIP members.'
}

[ordered]@{
    runId = $runId
    runAttempt = $attempt
    artifactId = $artifactId
    artifactName = $artifactName
    artifactDigest = $matching[0].digest
    mergeSha = $merge.sha
    baseSha = $merge.parents[0].sha
    headSha = $merge.parents[1].sha
    treeSha = $merge.commit.tree.sha
    target = $candidate.Target
    zipSha256 = $candidate.ZipSha256
    guiSha256 = $candidate.ExeSha256
    cliSha256 = $candidate.CliExeSha256
    package = $package
} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence.FullName 'candidate.json')
