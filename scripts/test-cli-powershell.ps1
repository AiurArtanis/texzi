param([Parameter(Mandatory)] [string] $PackageDir)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

. "$PSScriptRoot/windows-package.ps1"
$package = (Resolve-Path -LiteralPath $PackageDir).Path
$cli = Join-Path $package 'texzi.exe'
$gui = Join-Path $package 'texzi-app.exe'
$manifest = foreach ($name in $windowsPackageExecutables) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $package $name) -Algorithm SHA256).Hash
    "$hash  $name"
}
if (((Get-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt')) -join [char]10) -cne ($manifest -join [char]10)) {
    throw 'The unpacked EXEs do not match the inner SHA256SUMS.txt.'
}

$temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath([IO.Path]::GetTempPath()))
$scratch = Join-Path $temp ('texzi-cli-' + [guid]::NewGuid())
$fixtures = Join-Path $scratch '中文 空格 工作区'
$otherCwd = Join-Path $scratch '调用方 目录'
$local = Join-Path $scratch 'local'
$roaming = Join-Path $scratch 'roaming'
foreach ($directory in $fixtures, $otherCwd, $local, $roaming) {
    [IO.Directory]::CreateDirectory($directory) | Out-Null
}
$utf8 = [Text.UTF8Encoding]::new($false, $true)

function Assert-Case([bool] $Condition, [string] $Message) {
    if (!$Condition) { throw $Message }
}

function Assert-Bytes([byte[]] $Actual, [byte[]] $Expected, [string] $Description) {
    Assert-Case ([Convert]::ToHexString($Actual) -ceq [Convert]::ToHexString($Expected)) $Description
}

function Invoke-Cli([string[]] $Arguments, [string] $Executable = $cli) {
    $start = [Diagnostics.ProcessStartInfo]::new($Executable)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $otherCwd
    $start.Environment['LOCALAPPDATA'] = $local
    $start.Environment['APPDATA'] = $roaming
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    $stdout = [IO.MemoryStream]::new()
    $stderr = [IO.MemoryStream]::new()
    try {
        $copyOut = $process.StandardOutput.BaseStream.CopyToAsync($stdout)
        $copyErr = $process.StandardError.BaseStream.CopyToAsync($stderr)
        if (!$process.WaitForExit(30000) -or !$copyOut.Wait(3000) -or !$copyErr.Wait(3000)) {
            throw "CLI did not finish or close its streams: $($Arguments -join ' ')"
        }
        [pscustomobject]@{ ExitCode = $process.ExitCode; Stdout = $stdout.ToArray(); Stderr = $stderr.ToArray() }
    } finally {
        if (!$process.HasExited) {
            $process.Kill($true)
            $process.WaitForExit(5000) | Out-Null
        }
        $process.Dispose()
        $stdout.Dispose()
        $stderr.Dispose()
    }
}

function Assert-Exit($Result, [int] $Expected) {
    if ($Result.ExitCode -ne $Expected) {
        $output = [Text.Encoding]::UTF8.GetString($Result.Stdout)
        $diagnostic = [Text.Encoding]::UTF8.GetString($Result.Stderr)
        throw "Expected exit $Expected, got $($Result.ExitCode). Standard output was [$output]. Diagnostic output was [$diagnostic]."
    }
}

function Read-CliJson($Result, [int] $Expected) {
    Assert-Exit $Result $Expected
    $receipt = ConvertFrom-Json -AsHashtable -InputObject ($utf8.GetString($Result.Stdout))
    Assert-Case ($receipt['schemaVersion'] -eq 1 -and $receipt['exitCode'] -eq $Expected) 'JSON envelope disagrees with the process result.'
    $receipt
}

function Test-PowerShellPipeline([string] $Path) {
    $previousEncoding = [Console]::OutputEncoding
    $previousLocal = $env:LOCALAPPDATA
    $previousRoaming = $env:APPDATA
    Push-Location -LiteralPath $otherCwd
    try {
        $env:LOCALAPPDATA = $local
        $env:APPDATA = $roaming
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        $receipt = & $cli search '尾' $Path --json | ConvertFrom-Json -AsHashtable
        Assert-Case ($LASTEXITCODE -eq 0 -and $receipt['hits'].Count -eq 1 -and
            $receipt['hits'][0]['matchText'] -ceq '尾') 'PowerShell did not pipe the Chinese search result as valid JSON.'
    } finally {
        [Console]::OutputEncoding = $previousEncoding
        $env:LOCALAPPDATA = $previousLocal
        $env:APPDATA = $previousRoaming
        Pop-Location
    }
}

function Test-Search {
    $east = Join-Path $fixtures 'east'
    $west = Join-Path $fixtures 'west'
    $empty = Join-Path $scratch 'empty'
    foreach ($directory in $east, $west, $empty) { [IO.Directory]::CreateDirectory($directory) | Out-Null }
    $target = Join-Path $west '坐标 验收.md'
    $sentinel = "a$([char]0x2028)b$([char]10)尾"
    [IO.File]::WriteAllText($target, $sentinel)
    $repeated = Join-Path $east '坐标 验收.md'
    [IO.File]::WriteAllText($repeated, 'ZZZ ZZZ')
    [IO.File]::WriteAllBytes((Join-Path $east 'binary.dat'), [byte[]](0xff, 0, 0xff))

    $result = Invoke-Cli @('search', '(?<=a\x{2028})b', $fixtures, '--regex', '--json')
    $search = Read-CliJson $result 0
    Assert-Case ($result.Stderr.Length -eq 0) 'Successful PCRE2 search wrote to stderr.'
    Assert-Case ($search['complete'] -and $search['stats']['skippedByPolicy'] -ge 1 -and $search['hits'].Count -eq 1) 'Expected one PCRE2 hit, a policy skip and a complete scan.'
    $hit = $search['hits'][0]
    Assert-Case ([IO.Path]::IsPathFullyQualified($hit['path'])) 'Search did not return an absolute target path.'
    Assert-Case ([IO.File]::ReadAllText($hit['path']) -ceq $sentinel -and $hit['line'] -eq 1 -and $hit['column'] -eq 3) 'Search hit does not identify b at logical 1:3.'

    $invalid = Invoke-Cli @('search', '(', $empty, '--regex', '--json')
    Assert-Exit $invalid 2
    Assert-Case ($invalid.Stdout.Length -eq 0 -and $invalid.Stderr.Length -gt 0) 'Invalid regex must use stderr only, including for an empty directory.'

    $none = Invoke-Cli @('search', 'NEVER_EXISTS_TOKEN', $fixtures, '--format', 'ndjson')
    Assert-Exit $none 1
    $records = @($utf8.GetString($none.Stdout).Split([char]10, [StringSplitOptions]::RemoveEmptyEntries))
    Assert-Case ($records.Count -eq 1) 'An empty complete NDJSON search must emit a single summary.'
    $summary = ConvertFrom-Json -AsHashtable -InputObject $records[0]
    Assert-Case ($summary['type'] -ceq 'summary' -and $summary['complete'] -and $summary['exitCode'] -eq 1 -and $summary['stats']['hitCount'] -eq 0) 'Wrong zero-hit NDJSON summary.'

    $zero = Read-CliJson (Invoke-Cli @('search', 'NEVER_EXISTS_TOKEN', $fixtures, '--max-entries', '1', '--json')) 5
    Assert-Case (!$zero['complete'] -and $zero['stopReason'] -ceq 'max_entries' -and $zero['stats']['hitCount'] -eq 0) 'A budget-limited search reported a complete zero-hit result.'
    $one = Read-CliJson (Invoke-Cli @('search', 'ZZZ', $repeated, '--max-hits', '1', '--json')) 5
    Assert-Case (!$one['complete'] -and $one['stopReason'] -ceq 'max_hits' -and $one['hits'].Count -eq 1) 'A budget-limited search lost its known hit.'
    $files = Read-CliJson (Invoke-Cli @('files', $fixtures, '--max-files', '1', '--json')) 5
    Assert-Case (!$files['complete'] -and $files['stopReason'] -ceq 'max_files' -and $files['files'].Count -eq 1) 'File enumeration at its budget reported a complete result.'

    $lockedPath = Join-Path $east 'locked.txt'
    [IO.File]::WriteAllText($lockedPath, 'ZZZ')
    $lock = [IO.File]::Open($lockedPath, 'Open', 'ReadWrite', 'None')
    try {
        $unreadable = Read-CliJson (Invoke-Cli @('search', 'ZZZ', $east, '--json')) 3
        Assert-Case ($unreadable['hits'].Count -eq 2 -and $unreadable['stats']['ioErrorCount'] -gt 0 -and !$unreadable['complete']) 'An unreadable member did not retain the found hits and I/O diagnostic.'
    } finally {
        $lock.Dispose()
    }
    $sameNamePath = $one['hits'][0]['path']
    Assert-Case ([IO.Path]::GetFileName($sameNamePath) -ceq [IO.Path]::GetFileName($hit['path']) -and
        [IO.File]::ReadAllText($sameNamePath) -ceq 'ZZZ ZZZ') 'The negative control must be the other file with the same name.'
    @{ Hit = $hit; SameNamePath = $sameNamePath }
}

function Assert-ModelLimit([string] $Path, [bool] $Bom) {
    $original = (Get-FileHash -LiteralPath $Path).Hash
    $report = Read-CliJson (Invoke-Cli @('inspect', $Path, '--json')) 0
    $file = $report['files'][0]
    Assert-Case ($file['bytes'] -eq (Get-Item -LiteralPath $Path).Length -and !$file['completeScan'] -and
        $file['bom'] -is [bool] -and $file['bom'] -eq $Bom -and
        $file.Contains('logicalLines') -and $null -eq $file['logicalLines'] -and
        $file['eol'] -ceq 'unknown' -and $file.Contains('eolCounts') -and $null -eq $file['eolCounts'] -and
        $file['incompleteReason'] -ceq 'exceeds_complete_model_limit') 'inspect invented or omitted a full-model statistic at its limit.'
    Assert-Exit (Invoke-Cli @('eol', 'lf', $Path, '-i', '--json')) 3
    Assert-Case ((Get-FileHash -LiteralPath $Path).Hash -ceq $original) 'A rejected EOL conversion changed the source.'
}

function Test-Eol {
    $large = Join-Path $scratch 'large.txt'
    $file = [IO.File]::Open($large, 'CreateNew', 'Write')
    try {
        $file.Write([byte[]](0xef, 0xbb, 0xbf))
        $file.SetLength(256MB + 1)
    } finally {
        $file.Dispose()
    }
    Assert-ModelLimit $large $true
    $manyLines = Join-Path $scratch 'many-lines.txt'
    [IO.File]::WriteAllText($manyLines, (("x" + [char]10) * 2000000 + 'z'))
    Assert-ModelLimit $manyLines $false

    $legacy = Join-Path $scratch 'GB18030 别名.txt'
    $legacyBytes = [byte[]](0x80, 0x0d, 0x0a, 0xa2, 0xe3)
    [IO.File]::WriteAllBytes($legacy, $legacyBytes)
    Assert-Exit (Invoke-Cli @('eol', 'lf', $legacy, '-i', '--json')) 3
    Assert-Bytes ([IO.File]::ReadAllBytes($legacy)) $legacyBytes 'Ambiguous non-UTF-8 input was changed.'
    $converted = Read-CliJson (Invoke-Cli @('eol', 'lf', $legacy, '-i', '--encoding', 'gb18030', '--json')) 0
    Assert-Case ($converted['files'][0]['status'] -ceq 'converted') 'Explicit legacy encoding did not report conversion.'
    Assert-Bytes ([IO.File]::ReadAllBytes($legacy)) ([byte[]](0x80, 0x0a, 0xa2, 0xe3)) 'GB18030 conversion normalized the original alias bytes.'

    $a = Join-Path $scratch 'a.txt'
    $b = Join-Path $scratch 'b.txt'
    $c = Join-Path $scratch 'c.txt'
    $crlf = [byte[]](0x7a, 0x0d, 0x0a)
    $lf = [byte[]](0x7a, 0x0a)
    [IO.File]::WriteAllBytes($a, $crlf)
    [IO.File]::WriteAllBytes($b, $legacyBytes)
    [IO.File]::WriteAllBytes($c, $crlf)
    Assert-Exit (Invoke-Cli @('eol', 'lf', $a, '--check', '--json')) 1
    $batch = Read-CliJson (Invoke-Cli @('eol', 'lf', $a, $b, $c, '-i', '--json')) 3
    Assert-Case (($batch['files'].status -join ',') -ceq 'converted,failed,converted' -and
        ($batch['files'].bytesWritten -join ',') -ceq '2,0,2') 'EOL batch did not report the independent per-file outcomes.'
    Assert-Bytes ([IO.File]::ReadAllBytes($a)) $lf 'The first successful batch member was changed incorrectly.'
    Assert-Bytes ([IO.File]::ReadAllBytes($b)) $legacyBytes 'The failed batch member did not retain its original bytes.'
    Assert-Bytes ([IO.File]::ReadAllBytes($c)) $lf 'The final successful batch member was changed incorrectly.'
    Assert-Exit (Invoke-Cli @('eol', 'lf', $a, '--check', '--json')) 0

    $alias = Join-Path $scratch 'same-file.txt'
    New-Item -ItemType HardLink -Path $alias -Target $a | Out-Null
    Assert-Exit (Invoke-Cli @('eol', 'crlf', $a, '-o', $alias, '--force', '--json')) 3
    Assert-Exit (Invoke-Cli @('eol', 'crlf', $a, '-o', $c, '--json')) 3
    Assert-Bytes ([IO.File]::ReadAllBytes($a)) $lf 'A same-file output conflict changed the source.'
    Assert-Bytes ([IO.File]::ReadAllBytes($c)) $lf 'An output conflict changed the existing destination.'

    $utf16Path = Join-Path $scratch '带 BOM.txt'
    $utf16Bytes = [byte[]](0xff, 0xfe, 0x61, 0, 0x0d, 0, 0x0a, 0, 0x62, 0)
    [IO.File]::WriteAllBytes($utf16Path, $utf16Bytes)
    $raw = Invoke-Cli @('eol', 'lf', $utf16Path, '--stdout')
    Assert-Exit $raw 0
    Assert-Case ($raw.Stderr.Length -eq 0) 'Pure byte conversion wrote a diagnostic on success.'
    Assert-Bytes $raw.Stdout ([byte[]](0xff, 0xfe, 0x61, 0, 0x0a, 0, 0x62, 0)) 'Raw stdout contains something other than the original encoding, BOM and normalized content.'
    $failed = Invoke-Cli @('eol', 'lf', $b, '--stdout')
    Assert-Exit $failed 3
    Assert-Case ($failed.Stdout.Length -eq 0 -and $failed.Stderr.Length -gt 0) 'Failed raw conversion emitted bytes or omitted its diagnostic.'
    Assert-Exit (Invoke-Cli @('eol', 'lf', $utf16Path, '--stdout', '--json')) 2
    Assert-Bytes ([IO.File]::ReadAllBytes($utf16Path)) $utf16Bytes 'Raw stdout conversion changed the source.'
}

function Assert-NoPackagedCli {
    $deadline = [DateTime]::UtcNow.AddSeconds(3)
    do {
        $remaining = @(Get-Process -Name 'texzi' -ErrorAction SilentlyContinue | Where-Object Path -EQ $cli)
        if (!$remaining.Count) { return }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "The packaged CLI left processes running: $($remaining.Id -join ', ')."
}

function New-SavedDocumentCondition([string] $DocumentPath) {
    # save_status::primary exposes the active document's entire display path on its UIA group.
    $verbatim = '\\?\'
    $verbatimUnc = '\\?\UNC\'
    if ($DocumentPath.StartsWith($verbatimUnc, [StringComparison]::Ordinal)) {
        $DocumentPath = '\\' + $DocumentPath.Substring($verbatimUnc.Length)
    } elseif ($DocumentPath.StartsWith($verbatim, [StringComparison]::Ordinal)) {
        $DocumentPath = $DocumentPath.Substring($verbatim.Length)
    }
    $automation = [Windows.Automation.AutomationElement]
    [Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new($automation::NameProperty, "$DocumentPath · 已保存"),
        [Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [Windows.Automation.ControlType]::Group),
        [Windows.Automation.PropertyCondition]::new($automation::IsOffscreenProperty, $false))
}

function Test-Goto($Hit, [string] $OtherPath) {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TexziGotoWindow {
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", SetLastError = true)] static extern bool PostMessageW(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);

    public static bool IsVisibleRootOf(IntPtr hwnd, uint pid) =>
        IsWindow(hwnd) && IsWindowVisible(hwnd) && GetAncestor(hwnd, 2 /* GA_ROOT */) == hwnd &&
        GetWindowThreadProcessId(hwnd, out uint owner) != 0 && owner == pid;

    public static bool RequestClose(IntPtr hwnd, out int error) {
        bool posted = PostMessageW(hwnd, 0x0010 /* WM_CLOSE */, IntPtr.Zero, IntPtr.Zero);
        error = posted ? 0 : Marshal.GetLastWin32Error();
        return posted;
    }
}
'@
    $location = "$($Hit['path']):$($Hit['line']):$($Hit['column'])"
    $opened = Read-CliJson (Invoke-Cli @('--goto', $location, '--json')) 0
    $workbench = Get-Process -Id $opened['pid'] -ErrorAction Stop
    Assert-Case ($workbench.Path -eq $gui) 'The CLI did not launch the texzi-app.exe from its own package.'
    try {
        # Keep a handle to the CLI-launched process so its exit code remains available after WM_CLOSE.
        $null = $workbench.Handle
        $automation = [Windows.Automation.AutomationElement]
        $byPid = [Windows.Automation.PropertyCondition]::new($automation::ProcessIdProperty, $workbench.Id)
        $caretName = "转到行与列，当前第 $($Hit['line']) 行第 $($Hit['column']) 列，快捷键 Ctrl+G"
        $byCaret = [Windows.Automation.AndCondition]::new(
            [Windows.Automation.PropertyCondition]::new($automation::NameProperty, $caretName),
            [Windows.Automation.PropertyCondition]::new($automation::ControlTypeProperty, [Windows.Automation.ControlType]::Button))
        $bySourceMode = [Windows.Automation.PropertyCondition]::new($automation::NameProperty, '切换到富文本')
        $byDocument = New-SavedDocumentCondition $Hit['path']
        $byOtherDocument = New-SavedDocumentCondition $OtherPath
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        do {
            if ($workbench.HasExited) { throw "The workbench exited with $($workbench.ExitCode) before positioning the caret." }
            try {
                $windows = $automation::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $byPid)
                foreach ($window in $windows) {
                    $caret = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $byCaret)
                    if (!$window.Current.IsOffscreen -and $window.Current.Name.Contains([IO.Path]::GetFileName($Hit['path'])) -and
                        $null -ne $caret -and !$caret.Current.IsOffscreen -and
                        $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $bySourceMode)) {
                        $status = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $byDocument)
                        if ($null -eq $status) { continue }
                        if ($window.FindFirst([Windows.Automation.TreeScope]::Descendants, $byOtherDocument)) {
                            throw "The workbench also reported the other same-name document as active: $OtherPath"
                        }
                        $hwnd = [IntPtr]$window.Current.NativeWindowHandle
                        $target = 'PID {0}, HWND 0x{1:X}' -f $workbench.Id, $hwnd.ToInt64()
                        if (![TexziGotoWindow]::IsVisibleRootOf($hwnd, $workbench.Id)) {
                            throw "The matched GoTo window ($target) is not a visible top-level window owned by the packaged workbench."
                        }
                        Write-Host "Matched $location in source mode ($target, image $gui). Active status '$($status.Current.Name)', excluded '$OtherPath'."
                        $win32Error = 0
                        if (![TexziGotoWindow]::RequestClose($hwnd, [ref]$win32Error)) {
                            throw "Posting WM_CLOSE to the matched workbench ($target) failed with Win32 error $win32Error."
                        }
                        if (!$workbench.WaitForExit(10000)) {
                            throw "The workbench ($target) was still running 10000 ms after WM_CLOSE was posted."
                        }
                        $exitCode = $workbench.ExitCode
                        if ($null -eq $exitCode) { throw "The workbench ($target) exited without an available exit code." }
                        if ($exitCode -ne 0) {
                            throw "The workbench ($target) exited with code $exitCode after WM_CLOSE."
                        }
                        Write-Host "The workbench ($target) closed normally with exit code 0."
                        return
                    }
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] {}
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        throw "The workbench did not show the active document '$($Hit['path']) in source mode at logical 1:3."
    } finally {
        if (!$workbench.HasExited) {
            $workbench.Kill()
            $workbench.WaitForExit(5000) | Out-Null
        }
        $workbench.Dispose()
    }
}

Assert-NoPackagedCli
try {
    $help = Invoke-Cli @('--help')
    Assert-Exit $help 0
    $helpText = $utf8.GetString($help.Stdout)
    foreach ($command in 'open', 'search', 'files', 'inspect', 'eol', 'context-menu') {
        Assert-Case ($helpText.Contains($command)) "CLI --help is missing $command."
    }
    $searchCase = Test-Search
    $hit = $searchCase.Hit
    Test-PowerShellPipeline $hit['path']
    Assert-NoPackagedCli
    Test-Eol

    # The exact packaged CLI with its sibling absent must produce exit 4.
    $cliOnly = Join-Path $scratch 'missing-gui'
    [IO.Directory]::CreateDirectory($cliOnly) | Out-Null
    Copy-Item -LiteralPath $cli -Destination $cliOnly
    $internal = Read-CliJson (Invoke-Cli @('open', $hit['path'], '--json') (Join-Path $cliOnly 'texzi.exe')) 4
    Assert-Case ($internal['errors'].Count -gt 0) 'Missing GUI binary came back without a machine-readable error.'

    Test-Goto $hit $searchCase.SameNamePath
    $sameNameHit = @{ path = $searchCase.SameNamePath; line = $hit['line']; column = $hit['column'] }
    Test-Goto $sameNameHit $hit['path']
    Assert-NoPackagedCli
    Write-Host 'Verified the unpacked CLI/GUI pair, search and file budgets, pure EOL bytes, encoding guards, and the actual cross-directory caret at 1:3.'
} finally {
    $owned = Get-Item -LiteralPath $scratch
    if ($owned.Parent.FullName -ne $temp -or $owned.FullName -ne $scratch -or
        ($owned.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected fixture directory $scratch"
    }
    Remove-Item -LiteralPath $owned.FullName -Recurse -Force
}
