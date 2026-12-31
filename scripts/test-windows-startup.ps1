param([Parameter(Mandatory)][string]$Exe, [string]$Trace, [string]$Archive, [string]$Device, [switch]$MeasureIdle, [switch]$ManualWheel)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($MeasureIdle -and !$Trace) { throw 'Idle sampling requires a dedicated trace.' }
if ($ManualWheel -and (!$Trace -or $MeasureIdle -or $env:CI)) {
    throw 'Manual wheel measurement requires its own non-CI trace.'
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TexziStartup {
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int left, top, right, bottom; }
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int key, out int value, int size);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr window);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr window, IntPtr dc);
    [DllImport("gdi32.dll")] static extern int GetDeviceCaps(IntPtr dc, int index);
    public static int Refresh(IntPtr window) {
        var dc = GetDC(window);
        if (dc == IntPtr.Zero) return 0;
        try { return GetDeviceCaps(dc, 116); } finally { ReleaseDC(window, dc); }
    }
    public static bool Visible(IntPtr window) =>
        IsWindowVisible(window) && GetClientRect(window, out var r) && r.right > r.left && r.bottom > r.top &&
        DwmGetWindowAttribute(window, 14, out var cloaked, 4) == 0 && cloaked == 0;
    public static bool Close(IntPtr window) => PostMessageW(window, 0x0010, IntPtr.Zero, IntPtr.Zero);
}
'@

$temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetFullPath([IO.Path]::GetTempPath()))
$scratch = Join-Path $temp ("texzi-startup-" + [guid]::NewGuid())
$local = Join-Path $scratch 'local'
$roaming = Join-Path $scratch 'roaming'
$folder = Join-Path $scratch 'fixtures'
$recovery = Join-Path $local 'texzi/recovery'
foreach ($directory in $folder, $roaming, $recovery) { [IO.Directory]::CreateDirectory($directory) | Out-Null }
$settings = Join-Path $local 'texzi/settings.json'
[IO.File]::WriteAllText($settings, '{"version":1,"user":{"files.autoSave":"afterDelay"},"folders":{}}')
$markdown = Join-Path $folder 'body.md'
$markdownBody = "# TEXZI-STARTUP-HEADING`n`nTEXZI-STARTUP-BODY`n"
[IO.File]::WriteAllText($markdown, $markdownBody)
$large = Join-Path $folder 'large.txt'
$block = [Text.Encoding]::ASCII.GetBytes((("TEXZI-LARGE-BODY".PadRight(127, '.') + "`n") * 512))
$stream = [IO.File]::Open($large, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
try {
    # A short first row fits the viewport even with wrapping. Keep the full
    # 20 MiB and every subsequent 128-byte record unchanged.
    if ($Trace) { $block[20] = 10 }
    $stream.Write($block, 0, $block.Length)
    $block[20] = 46
    for ($i = 1; $i -lt 320; $i++) { $stream.Write($block, 0, $block.Length) }
} finally { $stream.Dispose() }
$original = (Get-FileHash -LiteralPath $large).Hash
$tab = @{ id=1; path=[int[]]$markdown.ToCharArray(); view=@{rich=$true}; draft=$null; blank=$null }
$session = @{version=1; folder=[int[]]$folder.ToCharArray(); sidebar=$true; sidebar_width=240; active=1; tabs=@($tab); split=$null}
[IO.File]::WriteAllText((Join-Path $recovery '900000001.json'), ($session | ConvertTo-Json -Depth 6 -Compress))

function Wait-For([string]$Description, [scriptblock]$Observe) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($watch.Elapsed.TotalSeconds -lt 30) {
        if ($proc.HasExited) { throw "texzi exited with $($proc.ExitCode) while waiting for $Description" }
        try { $result = & $Observe } catch [System.Windows.Automation.ElementNotAvailableException] { $result = $null }
        if ($result) { return $result }
        Start-Sleep -Milliseconds 100
    }
    throw "Timed out waiting for $Description"
}
function Find-Named([string]$Name) {
    $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $Name)
    $workbench.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}
function Invoke-Control([string]$Description, [scriptblock]$Find) {
    $invoke = Wait-For $Description {
        $node = & $Find
        if (!$node -or !$node.Current.IsEnabled) { return }
        $pattern = $null
        if ($node.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern) -and $null -ne $pattern) {
            $pattern
        }
    }
    $invoke.Invoke()
}
function Invoke-Named([string]$Name) {
    Invoke-Control $Name { Find-Named $Name }
}
function Find-SelectedItemPattern([string]$Name, [Windows.Automation.ControlType]$Type, [bool]$Selected) {
    $condition = [Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, $Type),
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $Name))
    $items = $workbench.FindAll([Windows.Automation.TreeScope]::Descendants, $condition)
    if ($items.Count -ne 1) { return }
    $item = $items[0]
    $rect = $item.Current.BoundingRectangle
    if (!$item.Current.IsEnabled -or $item.Current.IsOffscreen -or $rect.IsEmpty -or $rect.Width -le 0 -or $rect.Height -le 0) { return }
    $pattern = $null
    if ($item.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern) -and
        $null -ne $pattern -and $pattern.Current.IsSelected -eq $Selected) { $pattern }
}
function Select-EditorMode([string]$Name, [string]$SelectedName) {
    $choice = Wait-For $Name {
        Find-SelectedItemPattern $Name ([Windows.Automation.ControlType]::RadioButton) $false
    }
    $choice.Select()
    Wait-For $SelectedName {
        Find-SelectedItemPattern $SelectedName ([Windows.Automation.ControlType]::RadioButton) $true
    } | Out-Null
}
function Has-Text([string]$Text, [switch]$Visible) {
    $nodes = $workbench.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    foreach ($node in $nodes) {
        $name = $node.Current.Name
        if ($name -and $name.Contains($Text)) {
            if (!$Visible) { return $true }
            $bounds = $node.Current.BoundingRectangle
            if (!$node.Current.IsOffscreen -and !$bounds.IsEmpty -and $bounds.Width -gt 0 -and $bounds.Height -gt 0) { return $true }
        }
    }
    return $false
}
function Find-OnlyEditor {
    $edits = $workbench.FindAll([Windows.Automation.TreeScope]::Descendants, $editCondition)
    $found = $null
    foreach ($edit in $edits) {
        $value = $null
        if (!$edit.Current.IsEnabled -or !$edit.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$value) -or
            $null -eq $value -or $value.Current.IsReadOnly) {
            continue
        }
        if ($null -ne $found) { return $null }
        $found = $value
    }
    return $found
}
function Edit-AndWaitForSave([string]$Path) {
    # The editor's input sink can have an empty UIA Value beside the rendered text.
    # A write in the isolated fixture verifies which document the sink actually edits.
    $length = (Get-Item -LiteralPath $Path).Length
    $editor = Wait-For "the editable body of $Path" { Find-OnlyEditor }
    if ($Trace) {
        $key = if ($Path -eq $markdown) { 'source' } else { 'plain' }
        $capture[$key] = [Diagnostics.Stopwatch]::GetTimestamp()
    }
    $editor.SetValue('~')
    Wait-For "the edit saved to $Path" {
        try {
            $item = Get-Item -LiteralPath $Path -ErrorAction Stop
        } catch [System.Management.Automation.ItemNotFoundException] {
            # The destination can be briefly absent while the save is in progress.
            return $false
        }
        $item.Length -eq ($length + 1) -and (Has-Text '已保存')
    } | Out-Null
}

function Assert-NoWorkbenchPanic([string]$OutputText, [string]$ErrorText) {
    $diagnostics = @($OutputText, $ErrorText) -join "`n"
    $panicLine = '^(?:thread .+ panicked at |\[ERROR js\] a binding failed:)'
    if ($diagnostics -match "(?m)$panicLine") {
        throw "The workbench reported a panic or a failed binding during startup or shutdown: $($Matches[0])"
    }
    if ($diagnostics.Contains('a signal read or written after its owner was disposed')) {
        throw 'The workbench used a disposed editor signal during the startup or shutdown probe.'
    }
}

$start = [Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $Exe).Path)
$start.UseShellExecute = $false
$start.WorkingDirectory = $folder
$start.Environment['LOCALAPPDATA'] = $local
$start.Environment['APPDATA'] = $roaming
$start.Environment['RUST_BACKTRACE'] = '1'
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
if ($Trace) {
    if (!$Archive -or $Device -notmatch '^[a-z0-9][a-z0-9._-]{0,95}$' -or (Test-Path -LiteralPath $Trace)) { throw 'Pass a ZIP, device alias and unused trace path.' }
    $start.Environment['TEXZI_SYNTHETIC_TRACE'] = $scratch
    $start.Environment['TEXZI_SYNTHETIC_WHEEL'] = if ($ManualWheel) { '1' } else { '0' }
    $capture = [ordered]@{
        schema = 3
        measureIdle = [bool]$MeasureIdle
        manualWheel = [bool]$ManualWheel
        id = [guid]::NewGuid().ToString()
        os = [Environment]::OSVersion.Version.ToString()
        device = $Device
        cpu = $env:PROCESSOR_IDENTIFIER
        processors = [Environment]::ProcessorCount
        zip = (Get-FileHash -LiteralPath $Archive).Hash
        exe = (Get-FileHash -LiteralPath $Exe).Hash
        markdown = (Get-FileHash -LiteralPath $markdown).Hash
        large = $original
        frequency = [Diagnostics.Stopwatch]::Frequency
        result = 'failed'
        reason = 'launch'
        phase = 'launch'
        mode = 'unknown'
        events = @()
    }
    $capture.launch = [Diagnostics.Stopwatch]::GetTimestamp()
}
try {
    $proc = [Diagnostics.Process]::Start($start)
} catch {
    if ($Trace) {
        $capture | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Trace -Encoding utf8NoBOM
    }
    throw
}
$stdout = $proc.StandardOutput.ReadToEndAsync()
$stderr = $proc.StandardError.ReadToEndAsync()
$phase = 'visible workbench'
try {
    $mine = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty, $proc.Id)
    $editCondition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Edit)
    $commandPanelButton = [Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, '命令面板'),
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Button))
    $workbench = Wait-For 'a visible workbench' {
        $roots = [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $mine)
        if ($Trace -and !$capture.Contains('window')) {
            foreach ($root in $roots) {
                if ([TexziStartup]::Visible($root.Current.NativeWindowHandle)) {
                    $capture.window = [Diagnostics.Stopwatch]::GetTimestamp()
                    break
                }
            }
        }
        $visible = @($roots | Where-Object {
            [TexziStartup]::Visible($_.Current.NativeWindowHandle) -and
            $_.FindFirst([Windows.Automation.TreeScope]::Descendants, $commandPanelButton)
        })
        if ($visible.Count -eq 1) { $visible[0] }
    }
    $handle = [IntPtr]$workbench.Current.NativeWindowHandle
    Wait-For 'the workbench command panel button' {
        $workbench.FindFirst([Windows.Automation.TreeScope]::Descendants, $commandPanelButton)
    } | Out-Null
    if ($Trace) {
        $phase = 'restored rich document'
        Wait-For 'the restored rich body' {
            (Find-SelectedItemPattern '富文本模式' ([Windows.Automation.ControlType]::RadioButton) $true) -and
                (Has-Text 'TEXZI-STARTUP-BODY' -Visible)
        } | Out-Null
        $capture.mode = 'rich'
        $capture.readable = [Diagnostics.Stopwatch]::GetTimestamp()
        # Some rich providers expose only a keyboard sink. Never infer a
        # writable provider from the later source-mode SetValue or autosave.
        if (Find-OnlyEditor) { $capture.provider = [Diagnostics.Stopwatch]::GetTimestamp() }
        $capture.dpi = [TexziStartup]::GetDpiForWindow($handle)
        $capture.hz = [TexziStartup]::Refresh($handle)
        try {
            $proc.Refresh()
            $capture.startupPeak = $proc.PeakWorkingSet64
            $capture.startupSample = [Diagnostics.Stopwatch]::GetTimestamp()
        } catch { } # Unavailable memory counters are not zero.
        if ($MeasureIdle) {
            $processor = $null
            try { $processor = $proc.TotalProcessorTime.Ticks } catch { }
            $capture.idleStart = [Diagnostics.Stopwatch]::GetTimestamp()
            Start-Sleep -Milliseconds 2000
            try {
                $proc.Refresh()
                $capture.idleWorkingSet = $proc.WorkingSet64
                $capture.idleSample = [Diagnostics.Stopwatch]::GetTimestamp()
                if ($null -ne $processor) {
                    $capture.idleProcessor = $proc.TotalProcessorTime.Ticks - $processor
                }
            } catch { }
        }
    }
    $phase = 'Markdown source and autosave'
    if ($Trace) { $capture.switchRequest = [Diagnostics.Stopwatch]::GetTimestamp() }
    Select-EditorMode '切换到纯文本' '纯文本模式'
    Wait-For 'Markdown source' { (Find-Named '切换到富文本') -and (Has-Text 'TEXZI-STARTUP-HEADING') } | Out-Null
    Edit-AndWaitForSave $markdown
    $saved = [IO.File]::ReadAllText($markdown)
    if ($saved.Length -ne $markdownBody.Length + 1 -or $saved.Replace('~', '') -cne $markdownBody) {
        throw 'The Markdown source edit did not preserve the rest of the document.'
    }
    if ($Trace) {
        $bytes = [IO.File]::ReadAllBytes($markdown)
        $marker = [Array]::IndexOf($bytes, [byte][char]'~')
        if ($marker -lt 0 -or $bytes.Length -ne $markdownBody.Length + 1) { throw 'Unexpected Markdown marker or BOM.' }
        if ($marker -notin @(0, 2)) { throw 'Unexpected synthetic heading insertion point.' }
        $capture.sourceAnchor = if ($marker -eq 0) { 'start' } else { 'heading' }
        $capture.sourceSaved = [Diagnostics.Stopwatch]::GetTimestamp()
    }
    $phase = 'formatted Markdown'
    Select-EditorMode '切换到富文本' '富文本模式'
    Wait-For 'formatted Markdown body and icon toolbar' {
        if (!(Has-Text 'TEXZI-STARTUP-BODY')) { return }
        # Inspect only this restored workbench. The complete formatting menu
        # remains invokable even when the selection disables an inline action.
        $right = [double]::NegativeInfinity
        foreach ($label in '粗体', '斜体', '删除线', '行内代码', '格式命令') {
            $button = Find-Named $label
            if (!$button -or $button.Current.ControlType -ne [Windows.Automation.ControlType]::Button -or $button.Current.IsOffscreen) { return }
            $rect = $button.Current.BoundingRectangle
            if ($rect.IsEmpty -or $rect.Width -le 0 -or $rect.Height -le 0 -or $rect.Left -lt $right) { return }
            $right = $rect.Right
        }
        $pattern = $null
        $button.Current.IsEnabled -and $button.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern) -and $null -ne $pattern
    } | Out-Null
    $phase = '20 MiB import and autosave'
    # Relative milliseconds and flags only. Never print the UIA tree or text.
    $importWatch = [Diagnostics.Stopwatch]::StartNew()
    $importProbe = [ordered]@{
        invokeReturnedMs = $null
        firstStatusMs = $null
        firstBodyMs = $null
        polls = 0
        stale = 0
        paired = $false
    }
    try {
        Invoke-Control 'the large.txt file tree item' {
            $matches = @($workbench.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) |
                Where-Object { $_.Current.Name -match '^large\.txt(?:$|[（\s])' })
            if ($matches.Count -eq 1) { $matches[0] }
        }
        $importProbe.invokeReturnedMs = $importWatch.ElapsedMilliseconds
        Wait-For 'large-file import to finish' {
            $importProbe.polls++
            try {
                $statusNow = Has-Text '大文件加载完成'
                if ($statusNow -and $null -eq $importProbe.firstStatusMs) {
                    $importProbe.firstStatusMs = $importWatch.ElapsedMilliseconds
                }
                $bodyNow = Has-Text 'TEXZI-LARGE-BODY'
                if ($bodyNow -and $null -eq $importProbe.firstBodyMs) {
                    $importProbe.firstBodyMs = $importWatch.ElapsedMilliseconds
                }
                # Never combine markers observed on different polls.
                $importProbe.paired = $statusNow -and $bodyNow
                $importProbe.paired
            } catch [System.Windows.Automation.ElementNotAvailableException] {
                $importProbe.stale++
                throw
            }
        } | Out-Null
    } finally {
        Write-Host ('Large import UIA: ' + ($importProbe | ConvertTo-Json -Compress))
    }
    Edit-AndWaitForSave $large
    $stream = [IO.File]::OpenRead($large)
    try {
        if ($stream.ReadByte() -ne [int][char]'~' -or [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) -ne $original) {
            throw 'The 20 MiB edit did not add the expected byte and preserve the complete original text.'
        }
    } finally { $stream.Dispose() }
    if ($Trace) { $capture.plainSaved = [Diagnostics.Stopwatch]::GetTimestamp() }
    Wait-For 'the saved large file tab to be visible and selected' {
        Find-SelectedItemPattern 'large.txt（已保存）' ([Windows.Automation.ControlType]::Button) $true
    } | Out-Null
    if ($ManualWheel) {
        $phase = 'manual vertical wheel'
        $before = (Get-FileHash -LiteralPath $large).Hash
        $check = [IO.File]::OpenRead($large)
        try {
            if ($check.ReadByte() -ne 126 -or [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($check)) -ne $original) {
                throw 'Large fixture changed before wheel interval.'
            }
        } finally { $check.Dispose() }
        $sourceBefore = (Get-FileHash -LiteralPath $markdown).Hash
        if ($sourceBefore -ne [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))) {
            throw 'Source fixture changed before wheel interval.'
        }
        $capture.wheelFixture = $before
        $capture.wheelStart = [Diagnostics.Stopwatch]::GetTimestamp()
        Write-Host 'Wheel down over the large document now. Stop within 8 seconds.'
        Start-Sleep -Seconds 10
        $capture.wheelEnd = [Diagnostics.Stopwatch]::GetTimestamp()
        if ($proc.HasExited -or $workbench.Current.NativeWindowHandle -ne $handle.ToInt64() -or
            $workbench.Current.ProcessId -ne $proc.Id -or ![TexziStartup]::Visible($handle) -or
            !(Find-SelectedItemPattern 'large.txt（已保存）' ([Windows.Automation.ControlType]::Button) $true) -or
            (Get-FileHash -LiteralPath $large).Hash -ne $before -or
            (Get-FileHash -LiteralPath $markdown).Hash -ne $sourceBefore) {
            throw 'Trial window, tab or files changed during wheel interval.'
        }
        $capture.wheelVerified = $true
    }
    $phase = 'clean process exit'
    if ($Trace) {
        try {
            $proc.Refresh()
            $capture.peakWorkingSet = $proc.PeakWorkingSet64
        } catch { }
    }
    if (![TexziStartup]::Close($handle)) { throw 'Failed to request close on the workbench.' }
    if (!$proc.WaitForExit(15000) -or $proc.ExitCode -ne 0) { throw 'The workbench did not exit cleanly.' }
    if (!$stdout.Wait(5000) -or !$stderr.Wait(5000)) { throw 'Workbench diagnostics did not finish after exit.' }
    Assert-NoWorkbenchPanic $stdout.Result $stderr.Result
    if ($Trace) { $capture.result = 'passed'; $capture.reason = $null }
    Write-Host "Verified Windows workbench PID $($proc.Id), Markdown modes, on-disk edits to both fixtures and clean exit."
} catch {
    if ($Trace -and $_.Exception.Message.StartsWith('Timed out waiting')) { $capture.result = 'timeout' }
    Write-Host "Startup check failed during $phase."
    Write-Host $_.ScriptStackTrace
    throw
} finally {
    if (!$proc.HasExited) {
        $proc.Kill()
        if (!$proc.WaitForExit(5000)) { throw "The isolated process $($proc.Id) did not stop." }
    }
    if ($stdout.IsCompletedSuccessfully) { Write-Host $stdout.Result }
    if ($stderr.IsCompletedSuccessfully) { Write-Host $stderr.Result }
    if ($Trace) {
        $capture.phase = $phase
        if ($capture.result -ne 'passed') { $capture.reason = $phase }
        if (!$stderr.IsCompletedSuccessfully) { [void]$stderr.Wait(2000) }
        if ($stderr.IsCompletedSuccessfully) {
            if ($ManualWheel) {
                # Keep probe records, including malformed ones. Never copy arbitrary stderr.
                $capture.events = @($stderr.Result -split '\r?\n' | ForEach-Object {
                    if ($_ -cmatch 'TEXZI_PERF') {
                        if ($_ -cmatch '^TEXZI_PERF2 [a-z0-9_ ]{1,120}$') { $_ }
                        else { 'malformed' }
                    }
                })
                if ($stderr.Result -cmatch 'TEXZI_PERF[^\n]*\z') { $capture.events += 'truncated' }
            } else {
                $capture.events = @($stderr.Result -split '\r?\n' | Where-Object { $_ -cmatch '^TEXZI_PERF1 [a-z_]+ \d+ \d+$' })
            }
        }
        $capture | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Trace -Encoding utf8NoBOM
    }
    $proc.Dispose()
}
$owned = Get-Item -LiteralPath $scratch
if ($owned.Parent.FullName -ne $temp -or $owned.FullName -ne $scratch) { throw "Unexpected fixture directory $scratch" }
Remove-Item -LiteralPath $owned.FullName -Recurse -Force
