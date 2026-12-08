param(
    [Parameter(Mandatory)][string] $Exe,
    [Parameter(Mandatory)][string] $Receipt,
    [Parameter(Mandatory)][switch] $HostedRunner
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$HostedRunner -or !$IsWindows -or $env:GITHUB_ACTIONS -cne 'true' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted') {
    throw 'This probe is restricted to a disposable GitHub-hosted Windows runner.'
}

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class TexziHttpsProbe {
    const uint ASSOCF_IS_PROTOCOL = 0x1000;

    [DllImport("shlwapi.dll", CharSet = CharSet.Unicode)]
    static extern int AssocQueryStringW(uint flags, uint str, string association,
        string extra, StringBuilder result, ref uint chars);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CommandLineToArgvW(string commandLine, out int count);

    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr memory);

    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);

    [DllImport("user32.dll")]
    static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    public static string HttpsAssociation(uint field) {
        uint chars = 4096;
        var result = new StringBuilder((int)chars);
        int status = AssocQueryStringW(ASSOCF_IS_PROTOCOL, field, "https", null, result, ref chars);
        if (status < 0) Marshal.ThrowExceptionForHR(status);
        if (status != 0 || result.Length == 0) throw new InvalidOperationException("No HTTPS association.");
        return result.ToString();
    }

    public static string[] Args(string commandLine) {
        IntPtr pointer = CommandLineToArgvW(commandLine, out int count);
        if (pointer == IntPtr.Zero) throw new Win32Exception();
        try {
            var args = new string[count];
            for (int index = 0; index < count; index++)
                args[index] = Marshal.PtrToStringUni(Marshal.ReadIntPtr(pointer, index * IntPtr.Size));
            return args;
        } finally {
            LocalFree(pointer);
        }
    }

    public static bool VisibleOwner(IntPtr window, uint pid) =>
        IsWindowVisible(window) && GetWindowThreadProcessId(window, out var actual) != 0 && actual == pid;

    public static bool CloseOwner(IntPtr window, uint pid) =>
        GetWindowThreadProcessId(window, out var actual) != 0 && actual == pid &&
        PostMessageW(window, 0x0010, IntPtr.Zero, IntPtr.Zero);
}
'@

function Wait-Probe([string] $Description, [scriptblock] $Observe, [int] $Seconds = 25) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
        if ($probeApp.HasExited) {
            throw "Texzi exited with code $($probeApp.ExitCode) during $Description."
        }
        try {
            $observation = & $Observe
            if ($observation) { return $observation }
        } catch [Windows.Automation.ElementNotAvailableException] {}
        Start-Sleep -Milliseconds 150
    }
    throw "Timed out waiting for $Description."
}

function Find-NamedProbe($Parent, [string] $Name, $ControlType = $null) {
    $nameCondition = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::NameProperty, $Name)
    $items = @($Parent.FindAll([Windows.Automation.TreeScope]::Descendants, $nameCondition) |
        Where-Object {
            !$_.Current.IsOffscreen -and ($null -eq $ControlType -or $_.Current.ControlType -eq $ControlType)
        })
    if ($items.Count -eq 1) { $items[0] }
}

function Invoke-Probe($Node, [string] $Description) {
    $invoke = $null
    if (!$Node.Current.IsEnabled -or
        !$Node.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref] $invoke)) {
        throw "$Description is not a uniquely enabled UIA Invoke target."
    }
    $invoke.Invoke()
}

function Get-ProbeBrowser {
    Get-CimInstance -ClassName Win32_Process -Filter "Name = '$handlerName'" -Property ProcessId,CreationDate,ExecutablePath,CommandLine |
        Where-Object { $_.ExecutablePath -and [string]::Equals($_.ExecutablePath, $handlerPath, 'OrdinalIgnoreCase') }
}

$probeWork = Join-Path ([IO.Path]::GetTempPath()) ('texzi-https-probe-' + [guid]::NewGuid().ToString('N'))
$probeFixtureDir = Join-Path $probeWork 'workspace'
$probeLocal = Join-Path $probeWork 'local'
$probeRoaming = Join-Path $probeWork 'roaming'
$probeReceiptPath = [IO.Path]::GetFullPath($Receipt)
foreach ($dir in $probeFixtureDir, (Join-Path $probeLocal 'texzi'), $probeRoaming, ([IO.Path]::GetDirectoryName($probeReceiptPath))) {
    [IO.Directory]::CreateDirectory($dir) | Out-Null
}
$proof = [ordered]@{
    schemaVersion = 1
    status = 'failed'
    phase = 'setup'
    startedUtc = [DateTimeOffset]::UtcNow.ToString('o')
    runner = [ordered]@{ environment = $env:RUNNER_ENVIRONMENT; image = $env:ImageOS; imageVersion = $env:ImageVersion; run = $env:GITHUB_RUN_ID; attempt = $env:GITHUB_RUN_ATTEMPT }
    fixtureRoot = $probeWork
    fixture = $null
    app = $null
    handler = $null
    invocation = $null
    browser = $null
    liveAfterBrowser = $null
    teardown = $null
    error = $null
}
$probeApp = $null
$probeWindow = [IntPtr]::Zero
$probeFixture = $null
$probeSha = $null
$probeComplete = $false

try {
    $proof.phase = 'read-effective-https-association'
    $handlerPath = [IO.Path]::GetFullPath([TexziHttpsProbe]::HttpsAssociation(2))
    $handlerId = [TexziHttpsProbe]::HttpsAssociation(20)
    $handlerName = [IO.Path]::GetFileName($handlerPath)
    if ($handlerName -notmatch '^(msedge|chrome|firefox|brave|opera|vivaldi|iexplore)\.exe$' -or
        !(Test-Path -LiteralPath $handlerPath -PathType Leaf)) {
        throw "Effective HTTPS handler is not a recognized browser executable: $handlerPath"
    }
    $handlerFile = Get-Item -LiteralPath $handlerPath
    $proof.handler = [ordered]@{
        progId = $handlerId
        executable = $handlerPath
        fileVersion = $handlerFile.VersionInfo.FileVersion
        preexistingPids = @()
    }

    $proof.phase = 'prepare-synthetic-https-link'
    $occupiedPorts = @([Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners().Port)
    $port = 49152..49251 | Where-Object { $_ -notin $occupiedPorts } | Select-Object -First 1
    if (!$port) { throw 'No free local port found for the loopback-only URL.' }
    $probeNonce = [guid]::NewGuid().ToString('N')
    $exactUrl = "https://127.0.0.1:$port/texzi-$($probeNonce)?q=a%20b&x=%23#frag"
    $probeFixture = Join-Path $probeFixtureDir 'https-handoff.md'
    $fixtureText = [string]::Join([char] 10, @('# HTTPS handoff probe', '', "[Open this browser link]($exactUrl)", ''))
    [IO.File]::WriteAllText($probeFixture, $fixtureText)
    [IO.File]::WriteAllText((Join-Path $probeLocal 'texzi/settings.json'), '{"version":1,"user":{},"folders":{}}')
    $probeSha = (Get-FileHash -LiteralPath $probeFixture -Algorithm SHA256).Hash
    $proof.fixture = [ordered]@{ path = $probeFixture; beforeSha256 = $probeSha; afterSha256 = $null; url = $exactUrl; coordinate = '3:7' }

    $proof.phase = 'launch-exact-texzi'
    $appPath = (Resolve-Path -LiteralPath $Exe).Path
    $appHash = (Get-FileHash -LiteralPath $appPath -Algorithm SHA256).Hash
    $start = [Diagnostics.ProcessStartInfo]::new($appPath)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $probeFixtureDir
    $start.Environment['LOCALAPPDATA'] = $probeLocal
    $start.Environment['APPDATA'] = $probeRoaming
    foreach ($argument in @('--workspace', $probeFixtureDir, '--goto', "$($probeFixture):3:7")) {
        $start.ArgumentList.Add($argument)
    }
    $probeApp = [Diagnostics.Process]::Start($start)
    $proof.app = [ordered]@{ executable = $appPath; sha256 = $appHash; pid = $probeApp.Id; hwnd = $null; position = $null; mode = $null }
    $pidCondition = [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::ProcessIdProperty, [int] $probeApp.Id)
    $searchName = '搜索文件、命令或设置'
    $buttonType = [Windows.Automation.ControlType]::Button
    $proof.phase = 'wait-for-exact-workbench'
    $workbench = Wait-Probe 'the tab in the exact visible Texzi workbench' {
        $matches = @([Windows.Automation.AutomationElement]::RootElement.FindAll(
            [Windows.Automation.TreeScope]::Children, $pidCondition) | Where-Object {
            $_.Current.Name -like '*https-handoff.md*' -and
            [TexziHttpsProbe]::VisibleOwner([IntPtr] $_.Current.NativeWindowHandle, $probeApp.Id) -and
            (Find-NamedProbe $_ $searchName $buttonType)
        })
        if ($matches.Count -eq 1) { $matches[0] }
    }
    $probeWindow = [IntPtr] $workbench.Current.NativeWindowHandle
    $proof.app.hwnd = $probeWindow.ToInt64()
    $positionName = '转到行/列（当前：行 3，列 7）'
    $richName = '选择语言模式（当前：Markdown · 富文本）'
    $sourceName = '选择语言模式（当前：Markdown · 纯文本）'
    $proof.phase = 'confirm-rich-link-position'
    $readyMode = Wait-Probe 'the requested 3:7 editor position and known Markdown mode' {
        if (Find-NamedProbe $workbench $positionName) {
            if (Find-NamedProbe $workbench $richName) { 'rich' }
            elseif ((Find-NamedProbe $workbench $sourceName) -or (Find-NamedProbe $workbench '切换到富文本' $buttonType)) { 'source' }
        }
    }
    if ($readyMode -ceq 'source') {
        $richButton = Wait-Probe 'the switch-to-rich button' { Find-NamedProbe $workbench '切换到富文本' $buttonType }
        Invoke-Probe $richButton 'Switch to rich text'
    }
    Wait-Probe 'the rich Markdown caret still at 3:7' {
        (Find-NamedProbe $workbench $positionName) -and (Find-NamedProbe $workbench $richName)
    } | Out-Null
    $proof.app.position = $positionName
    $proof.app.mode = $richName

    $proof.phase = 'open-spotlight-and-query-command-id'
    $searchButton = Wait-Probe 'the Spotlight title button' { Find-NamedProbe $workbench $searchName $buttonType }
    Invoke-Probe $searchButton 'Open Spotlight'
    $editType = [Windows.Automation.ControlType]::Edit
    $searchInput = Wait-Probe 'the Spotlight search input' { Find-NamedProbe $workbench $searchName $editType }
    $value = $null
    if (!$searchInput.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref] $value) -or $value.Current.IsReadOnly) {
        throw 'Spotlight does not expose a writable UIA search value.'
    }
    $commandId = 'texzi.markdown.openCurrentLink'
    $value.SetValue('>' + $commandId)
    $proof.phase = 'verify-unique-enabled-spotlight-result'
    $resultListName = '文件、命令或设置搜索结果'
    $commandName = '打开当前链接'
    $optionType = [Windows.Automation.ControlType]::ListItem
    $commandRow = Wait-Probe 'the unique enabled Open Current Link result for the exact command ID' {
        $queryInput = Find-NamedProbe $workbench $searchName $editType
        $queryPattern = $null
        if (!$queryInput -or
            !$queryInput.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref] $queryPattern) -or
            $queryPattern.Current.Value -cne $commandId) { return }
        $list = Find-NamedProbe $workbench $resultListName
        if (!$list) { return }
        $row = Find-NamedProbe $list $commandName $optionType
        if ($row -and $row.Current.IsEnabled) { $row }
    }
    $proof.phase = 'activate-real-spotlight-result'
    $existing = @(Get-ProbeBrowser)
    $existingPids = @($existing | ForEach-Object { [uint32] $_.ProcessId })
    $proof.handler.preexistingPids = $existingPids
    $invokeUtc = [DateTimeOffset]::UtcNow
    $proof.invocation = [ordered]@{ commandId = $commandId; name = $commandRow.Current.Name; controlType = $commandRow.Current.ControlType.ProgrammaticName; enabled = $commandRow.Current.IsEnabled; utc = $invokeUtc.ToString('o'); pattern = 'UIA InvokePattern'; dispatched = $false }
    Invoke-Probe $commandRow 'Open Current Link result'
    $proof.invocation.dispatched = $true

    $proof.phase = 'observe-complete-url-in-new-handler-process'
    $observed = @{}
    $browserResult = Wait-Probe 'a new default browser process with the entire original URL as an argument' {
        foreach ($candidate in Get-ProbeBrowser) {
            $identity = [uint32] $candidate.ProcessId
            if ($identity -in $existingPids -or !$candidate.CommandLine -or !$candidate.CreationDate) { continue }
            $birth = [DateTimeOffset] ([datetime] $candidate.CreationDate)
            if ($birth -lt $invokeUtc.AddSeconds(-1)) { continue }
            $arguments = @([TexziHttpsProbe]::Args($candidate.CommandLine))
            $uriArgs = @($arguments | Where-Object { $_.Contains($probeNonce, [StringComparison]::Ordinal) })
            $observed["$identity"] = $uriArgs
            if (@($arguments | Where-Object { $_ -ceq $exactUrl }).Count -eq 1) {
                [pscustomobject]@{
                    pid = $identity
                    executable = $candidate.ExecutablePath
                    createdUtc = $birth.ToUniversalTime().ToString('o')
                    matchedArgument = $exactUrl
                    capturedUtc = [DateTimeOffset]::UtcNow.ToString('o')
                    source = 'Win32_Process.CommandLine parsed by CommandLineToArgvW'
                }
                break
            }
        }
    } 40
    $proof.browser = $browserResult
    $proof.phase = 'confirm-workbench-still-operates-after-browser-launch'
    $reopenButton = Wait-Probe 'the original workbench ready for a second Spotlight open' {
        if ((Find-NamedProbe $workbench $positionName) -and !(Find-NamedProbe $workbench $searchName $editType)) {
            Find-NamedProbe $workbench $searchName $buttonType
        }
    }
    Invoke-Probe $reopenButton 'Reopen Spotlight after the browser received the URL'
    $reopenedInput = Wait-Probe 'the same Texzi window reopening Spotlight' {
        Find-NamedProbe $workbench $searchName $editType
    }
    $proof.liveAfterBrowser = [ordered]@{
        hwnd = $probeWindow.ToInt64()
        pid = $probeApp.Id
        searchName = $reopenedInput.Current.Name
        verifiedUtc = [DateTimeOffset]::UtcNow.ToString('o')
    }
    $proof.phase = 'close-owned-texzi'
    $probeComplete = $true
} catch {
    $failurePhase = $proof.phase
    $proof.error = [ordered]@{ message = $_.Exception.Message; stack = $_.ScriptStackTrace }
    $observedVar = Get-Variable -Name observed -ErrorAction SilentlyContinue
    if ($null -ne $observedVar) { $proof.error.browserCandidates = $observedVar.Value }
} finally {
    if ($null -ne $probeApp) {
        try {
            $closeRequested = $false
            if (!$probeApp.HasExited) {
                if ($probeWindow -ne [IntPtr]::Zero) {
                    $closeRequested = [TexziHttpsProbe]::CloseOwner($probeWindow, $probeApp.Id)
                } else {
                    $closeRequested = $probeApp.CloseMainWindow()
                }
                if ($closeRequested) { $probeApp.WaitForExit(10000) | Out-Null }
            }
            $exitCode = if ($probeApp.HasExited) { $probeApp.ExitCode } else { $null }
            $proof.teardown = [ordered]@{ ownedPid = $probeApp.Id; closeRequested = $closeRequested; exited = $probeApp.HasExited; exitCode = $exitCode; browserKilled = $false }
        } catch {
            $proof.teardown = [ordered]@{ ownedPid = $probeApp.Id; error = $_.Exception.Message; browserKilled = $false }
        } finally {
            $probeApp.Dispose()
        }
    }
    if ($probeFixture -and (Test-Path -LiteralPath $probeFixture -PathType Leaf) -and $proof.fixture) {
        $proof.fixture.afterSha256 = (Get-FileHash -LiteralPath $probeFixture -Algorithm SHA256).Hash
    }
    if ($probeComplete -and $proof.teardown -and $proof.teardown.Contains('exited') -and
        $proof.teardown.exited -and $proof.teardown.exitCode -eq 0 -and
        $proof.fixture.afterSha256 -ceq $probeSha) {
        $proof.status = 'passed'
        $proof.phase = 'complete'
    } elseif (!$proof.error) {
        $proof.error = [ordered]@{ message = 'The exact Texzi process did not close cleanly or the fixture bytes changed.' }
    }
    $proof.finishedUtc = [DateTimeOffset]::UtcNow.ToString('o')
    [IO.File]::WriteAllText($probeReceiptPath, ($proof | ConvertTo-Json -Depth 10) + [Environment]::NewLine)
    Write-Host "HTTPS browser handoff probe: $($proof.status); receipt: $probeReceiptPath"
}
if ($proof.status -cne 'passed') {
    throw "HTTPS browser handoff probe failed during $($proof.phase): $($proof.error.message)"
}
