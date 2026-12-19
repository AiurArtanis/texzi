# Windows 同包性能观测

## 复跑

在已经批准的隔离 Windows 测试会话中，用 PowerShell 7、Python 3.11+ 和已核验的 MSVC 便携 ZIP。ZIP 必须对应本次 checkout、run 和 attempt，GUI EXE 必须与包内文件同 SHA-256。只使用临时合成稿。工作台测试会启动应用、切换现有模式、调用 UIA、等自动保存和关闭，不能对用户桌面执行。原测试不传 Trace 时不启用探针。

```powershell
# $zip、$exe 分别指向 ZIP 和其中解出的 texzi-app.exe。$sha 来自可信 SHA256SUMS。
# $out 是新的私有目录，$device 是固定设备别名，不写机器名或账号。
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$identity = @($zip, $exe, $sha, '--commit', $commit, '--run', $run, '--attempt', $attempt)
python scripts/windows_performance.py @identity
New-Item -ItemType Directory -Path $out | Out-Null
$traces = @()
foreach ($trial in 1..10) {
    $trace = Join-Path $out "trial-$trial.json"
    try {
        ./scripts/test-windows-startup.ps1 -Exe $exe -Archive $zip -Trace $trace -Device $device
    } catch {
        if (!(Test-Path -LiteralPath $trace)) { throw }
        Write-Warning "Trial $trial failed. Retaining the trace."
    }
    $traces += @('--trace', $trace)
}
python scripts/windows_performance.py @identity @traces --out $out
```

每轮都恢复同一小型富文稿，切到源码写入唯一标记，回富文，再打开 20 MiB 纯文并写入一次。脚本保留两个文件的原字节校验。输入起点为正式 ChangeText，结束为主交换链成功 Present。每个 Surface 独立记录，帧只接收该次主窗绘制的行，正文及大稿分别核标记、输入代次、时间段与盘面。无样本、过期、重复或错包均不能作为成功轮。原始事件只含种类及 QPC，不含文字、路径、句柄或坐标。启用时有同步写入 stderr 的观测成本。

## 时段与工作集

schema 3 在看到富文选态和可见正文后、请求切换前记录 switchRequest，正文提交必须严格早于该值。源码行只接受标题行首或标题标记后的插入，实际绘制锚必须匹配落盘锚。为避免把软折行前缀当整行，开探针时将 20 MiB 合成稿第 21 字节由点换成 LF，首行恰为 TEXZI-LARGE-BODY 加四个点。只接受行首插入并完整绘制该行，另核磁盘首字节和其余全部原字节。裁剪、缺帧或未知锚均不能填成功样本。不要与旧版大稿哈希混用。

- startup_peak 是恢复后首次确认富文正文可见并查询控件、显示信息后，切模式前读取的进程累计峰值工作集。peak 是两稿均核完、关闭前读取的进程累计峰值工作集，含编改大稿。两者都以字节计，缺测留空。
- 空闲另起进程，在上述启动命令追加 -MeasureIdle，使用独立输出目录。restore-idle-and-edit 在切换前停止自动化操作至少 2 秒，再读一次当前 WorkingSet64，记为 idle。这是固定静置时点，后台任务可能仍在运行。该场 editable 留空，常规 restore-and-edit 的 idle 留空。两种场次分别统计。

## 解读

- window 是本进程首个可见窗，readable 是恢复正文的可见 UIA 观测，provider 是唯一可写控件。轮询间隔 100 ms，均为观察上界。body 是实际正文行绘制后的首次主窗提交。editable 从进程启动调用前到切源码后第一笔已验改动的提交，包含切模式和自动化调度，不能替代初始富文首次可编辑。自动保存完成只用于事后核对。
- change_source、change_large 是本合成场景的 UIA 修改延迟。单轮每文档仅一笔，按唯一标记关联，无通用 Store 版本探针。本轮未激发 IME 和滚轮，对应指标留空。额外 IME、wheel 或 scroll 事件使整轮失败，保留原始事件并从成功统计中排除。wheel 和 scroll 的起始字段必须为 0。离线慢帧反控只核同一滚轮序列中相邻提交的间隔和跨序列断开，不计入设备样本。所有 Present 都不能证明面板已扫描到该像素。
- samples.csv 保留失败和缺测。summary.json 按设备、OS、DPI、刷新率、ZIP、模式、样本及指标分组，只用成功样本作最近秩 p50、p95、p99、max。失败、超时及有原因排除使整次命令非零。不要混用 CI 镜像或以 UIA 当键入。固定硬件只在相同条件下比较不同候选各自的报表。
- 本轮只测进程重启。实际热启 p95 ≤800 ms、冷启每轮 ≤2,000 ms、1–10 MiB 实际键入 p95 ≤33 ms / p99 ≤50 ms、60 Hz 主动滚动 p95 ≤20 ms 仍需专场。未观测的指标不作通过判断。
- python scripts/windows_performance_fixtures.py <新目录> 可另生成空白、混合 Markdown 和等字节短段、长单段、表格、纯文，manifest.json 提供 SHA、字节及 UTF-8 锚。原 docs/design-v1/tools/bench/generate_fixtures.py 仍可复用。实机首中尾各组 ≥200 次，分屏、打字机、真实 IME 需另录，不能将额外样本套入固定冒烟报告。

## 固定设备鼠标滚轮专场

仅供单独获准的隔离设备和操作者使用。不要在用户桌面执行。沿用上面的候选核对、独立进程和全新输出目录，在每次启动命令增加 `-ManualWheel`。该选项要求 `-Trace`，不能和 `-MeasureIdle` 或 CI 共用。普通冒烟不等待人工输入。

- 在两稿写回并核验后，控制台给出 10 秒窗口。只在当前已写回的 20 MiB + 1 B 纯文正文内向下滚动鼠标滚轮，8 秒内停止，留出收尾。避免触控板、侧栏、切签、键盘、拖动和其它输入。没有自动滚动或按键注入。
- 仅在同一主窗绘制大稿首行标记并成功提交时绑定正文绘制层及垂直滚动控件。wheel 开始一段，间隔小于 250 ms 的连续齿记 notch。motion 开始一批待绘位移。按 QPC 同一时钟和单次取样划分各齿。实际画出较早的位移且仍有待绘值时记 scroll_more，最后一次有效提交记 scroll。同一位置重绘不计帧，未绘制的合并请求不补帧，无法匹配的位置拒收。检查依据是节点实例、实际位移和时间关系，不能识别物理输入来源或证明扫描到屏幕。一个齿可能产生多帧。
- 每段至少两次有效提交，只取段内相邻提交的间隔，最后一次后留足 250 ms。中断未提交的位移、错目标、过期、缺帧、重复事件和首尾核对发现的文件或活动签变化均不能作为成功轮。原始记录和失败原因保留，按 manual-wheel 场次与稿件 SHA 分组。无动画时单齿可能只有一帧，不能据此推断帧间隔。

- scroll 的分组摘要取 wheelFixture，即在原 20 MiB 输入前加一个 ASCII `~` 的 SHA-256。脚本在滚动前复核首字节和原始后缀，结束后复核全稿；汇总器独立重算期望值。change_large 仍使用编辑前输入的摘要。
- Windows 将向下滚轮转为正 dy。只接受垂直向下的齿和递增偏移。已绑定控件的命令、按键滚动、触控拖动、捏合、滑块抓取、非滚轮直接位移、反向或超期运动会拒收。平台动画帧共用调度，不能排除未经过这些入口的同向动画。两端文件与选中签的检查无法证明期间从未切出又切回、改动又还原。未接入键盘或系统监听，以上归因仍未知；操作期间若有其它干扰应弃用该轮。

主动场使用 TEXZI_PERF2 连续序号和退出尾记录，按每行 LF 复算 FNV-1a 32 位校验值。仅用于发现记录丢失、意外损坏或截尾，无身份认证含义。记录器写失败、缺尾、错序、绑定未紧随同一次大稿提交、缩放变化均拒收。NSH 分别对齐父子边缘，按实际设备像素核对绘制值，不能唯一匹配时拒收。若尾请求恰等于先前已绘位置，不再等多余一帧。普通场仍用 TEXZI_PERF1。

### Optional file transport for an isolated launcher

If the driver cannot inherit stderr, set `TEXZI_SYNTHETIC_TRACE_FILE=1`
in the same fully isolated environment. Only the first main window creates
`events.txt` directly inside the new trace root on a local drive. Existing
leaves and reparse points are refused. Keep stderr capture where available.
Require a fresh directory, normal process exit, and the complete file.
For PERF2 check the existing sequence and trailer. For PERF1 the file adds
`TEXZI_PERF1 end COUNT CHECKSUM` on shutdown. Count all preceding records
and calculate unsigned decimal FNV-1a-32 (seed 2166136261, multiplier
16777619) over their UTF-8 bytes including LF. Reject failed, missing,
truncated, extra or out-of-order records. Include synchronous I/O overhead
in the run description and keep these observations separate from CI.

For a separate first-character control, also set `TEXZI_SYNTHETIC_CJK=1`,
leave wheel mode off and open only `body.md` (UTF-8 without BOM,
`TEXZI-CJK-BODY` and one LF). At 1:1 commit just 中 once. Require
`cjk_body 0 B`, `cjk_change S S`, `cjk_present S E` with 0 < B <= S <= E,
or the separate `cjk_ime` and `cjk_ime_present` pair. Check saved bytes
independently. The new row must exactly match 中TEXZI-CJK-BODY in the same
editor scope at successful main-window Present. This proves neither scan-out
nor physical IME pre-edit. Never mix these records into the tilde scenario.
