# Executed only on the dedicated hosted job, before any desktop tool starts.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or
    $env:GITHUB_REF -cne 'refs/heads/codex/v061-native-qualification' -or
    $env:GITHUB_REPOSITORY -ine 'AiurArtanis/texzi' -or $env:QA_RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows') { throw 'hosted ownership gate' }
$base = Join-Path $env:RUNNER_TEMP 'qa061-outline'
$evidence = Join-Path $base 'evidence'
$receipt = [ordered]@{ok=$false;stage='host';rootProtected=$false;leaves=@();run=$env:GITHUB_RUN_ID}
try {
    $prep = Get-Content -LiteralPath (Join-Path $evidence 'prepare.json') -Raw | ConvertFrom-Json
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $sidHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($sid.Value)))
    if ($prep.status -ne 'passed' -or $prep.runner.principalSHA256 -ine $sidHash -or
        $prep.runner.session -lt 1 -or $prep.workflowCommit -ne $env:GITHUB_SHA) {throw 'principal or prepare mismatch'}
    $receipt.stage='new-root'
    $dir = [IO.DirectoryInfo](Join-Path $base 'private-observer')
    for ($d=$dir.Parent; $null -ne $d; $d=$d.Parent) {
        if (-not $d.Exists -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw 'redirected ancestor'}
    }
    if (Test-Path -LiteralPath $dir.FullName) {throw 'root in use'}
    $sys = [Security.Principal.SecurityIdentifier]'S-1-5-18'
    $allowed=@($sid.Value,$sys.Value)
    $security=[Security.AccessControl.DirectorySecurity]::new()
    $security.SetAccessRuleProtection($true,$false)
    $security.SetOwner($sid)
    foreach($id in @($sid,$sys)) {
        $rule=[Security.AccessControl.FileSystemAccessRule]::new($id,'FullControl','ContainerInherit, ObjectInherit','None','Allow')
        $security.AddAccessRule($rule)
    }
    [IO.FileSystemAclExtensions]::Create($dir,$security)
    function Test-OwnedAcl([string]$path,[bool]$rootCheck) {
        $info=Get-Item -LiteralPath $path -Force
        if ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'redirected leaf'}
        $acl=Get-Acl -LiteralPath $path
        $rules=@($acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier]))
        if ($rules.Count -ne 2 -or $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin @($sid.Value,'S-1-5-32-544')) {throw 'owner or rule count'}
        foreach($id in $allowed) {
            $matching=@($rules|Where-Object { $_.IdentityReference.Value -eq $id -and $_.AccessControlType -eq 'Allow' -and $_.FileSystemRights -eq 'FullControl' })
            if ($matching.Count -ne 1) {throw 'unexpected ACL'}
            if ($info.PSIsContainer -and [int]$matching[0].InheritanceFlags -ne 3) {throw 'missing child inheritance'}
        }
        if ($rootCheck -and (-not $acl.AreAccessRulesProtected -or $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $sid.Value)) {throw 'root ACL not protected'}
    }
    Test-OwnedAcl $dir.FullName $true
    $receipt.rootProtected=$true
    foreach($leaf in @('userprofile','temp','appdata','localappdata','xdg_config_home','agent_desktop_home')) {
        $receipt.stage='child-'+$leaf
        $child=$dir.CreateSubdirectory($leaf)
        Test-OwnedAcl $child.FullName $false
        $sentinel=Join-Path $child.FullName 'inheritance-probe.tmp'
        [IO.File]::Open($sentinel,[IO.FileMode]::CreateNew).Dispose()
        Test-OwnedAcl $sentinel $false
        Remove-Item -LiteralPath $sentinel
        $receipt.leaves += $leaf
    }
    $receipt.stage='verified'
    $receipt.ok=$true
} catch {
    $receipt.failureType=$_.Exception.GetType().Name
} finally {
    $receipt | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $evidence 'acl.json') -Encoding utf8NoBOM
}
if (-not $receipt.ok) { throw ("private scratch preflight stopped at "+$receipt.stage) }
