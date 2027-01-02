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
- 同一静置区间前后各读一次进程的 TotalProcessorTime，差值除以区间长度记为 idle_cpu，单位是单个逻辑处理器的百分比，含所有线程。读不到时留空，不填 0。大纲、字数等在停顿后才跟上的任务也会落在区间内，比较时须用同一份稿件。

## 解读

- window 是本进程首个可见窗，readable 是恢复正文的可见 UIA 观测，provider 是唯一可写控件。轮询间隔 100 ms，均为观察上界。body 是实际正文行绘制后的首次主窗提交。editable 从进程启动调用前到切源码后第一笔已验改动的提交，包含切模式和自动化调度，不能替代初始富文首次可编辑。自动保存完成只用于事后核对。
- change_source、change_large 是本合成场景的 UIA 修改延迟。单轮每文档仅一笔，按唯一标记关联，无通用 Store 版本探针。本轮未激发 IME 和滚轮，对应指标留空。额外 IME、wheel 或 scroll 事件使整轮失败，保留原始事件并从成功统计中排除。wheel 和 scroll 的起始字段必须为 0。离线慢帧反控只核同一滚轮序列中相邻提交的间隔和跨序列断开，不计入设备样本。所有 Present 都不能证明面板已扫描到该像素。
- samples.csv 保留失败和缺测。summary.json 按设备、OS、DPI、刷新率、ZIP、模式、样本及指标分组，只用成功样本作最近秩 p50、p95、p99、max。失败、超时及有原因排除使整次命令非零。不要混用 CI 镜像或以 UIA 当键入。固定硬件只在相同条件下比较不同候选各自的报表。
- 本轮只测进程重启。实际热启 p95 ≤800 ms、冷启每轮 ≤2,000 ms、1–10 MiB 实际键入 p95 ≤33 ms / p99 ≤50 ms、60 Hz 主动滚动 p95 ≤20 ms 仍需专场。未观测的指标不作通过判断。
- python scripts/windows_performance_fixtures.py <新目录> 可另生成空白、混合 Markdown 和等字节短段、长单段、表格、纯文，manifest.json 提供 SHA、字节及 UTF-8 锚。原 docs/design-v1/tools/bench/generate_fixtures.py 仍可复用。实机首中尾各组 ≥200 次，分屏、打字机、真实 IME 需另录，不能将额外样本套入固定冒烟报告。

## 固定设备鼠标滚轮专场

仅供单独获准的隔离设备和操作者使用。不要在用户桌面执行。沿用上面的候选核对、独立进程和全新输出目录，在每次启动命令增加 `-ManualWheel`。该选项要求 `-Trace`，不能和 `-MeasureIdle` 或 CI 共用。普通冒烟不等待人工输入。

- 在两稿写回并核验后，控制台给出 10 秒窗口。只在当前已写回的 20 MiB + 1 B 纯文正文内向下滚动鼠标滚轮，按接收端 QPC 计，必须在第 8 秒到达前停止投递。此后新到达的 wheel 或 notch 会让整场拒收；先前输入的 motion 和 Present 继续按原有 250 ms 段内期限核对。避免触控板、侧栏、切签、键盘、拖动和其它输入。没有自动滚动或按键注入。
- 仅在同一主窗绘制大稿首行标记并成功提交时绑定正文绘制层及垂直滚动控件。wheel 开始一段，间隔小于 250 ms 的连续齿记 notch。motion 开始一批待绘位移。按 QPC 同一时钟和单次取样划分各齿。实际画出较早的位移且仍有待绘值时记 scroll_more，最后一次有效提交记 scroll。同一位置重绘不计帧，未绘制的合并请求不补帧，无法匹配的位置拒收。检查依据是节点实例、实际位移和时间关系，不能识别物理输入来源或证明扫描到屏幕。一个齿可能产生多帧。
- 每段至少两次有效提交，只取段内相邻提交的间隔，最后一次后留足 250 ms。中断未提交的位移、错目标、过期、缺帧、重复事件和首尾核对发现的文件或活动签变化均不能作为成功轮。原始记录和失败原因保留，按 manual-wheel 场次与稿件 SHA 分组。无动画时单齿可能只有一帧，不能据此推断帧间隔。

- scroll 的分组摘要取 wheelFixture，即在原 20 MiB 输入前加一个 ASCII `~` 的 SHA-256。脚本在滚动前复核首字节和原始后缀，结束后复核全稿；汇总器独立重算期望值。change_large 仍使用编辑前输入的摘要。
- Windows 将向下滚轮转为正 dy。只接受垂直向下的齿和递增偏移。已绑定控件的命令、按键滚动、触控拖动、捏合、滑块抓取、非滚轮直接位移、反向或超期运动会拒收。平台动画帧共用调度，不能排除未经过这些入口的同向动画。两端文件与选中签的检查无法证明期间从未切出又切回、改动又还原。未接入键盘或系统监听，以上归因仍未知；操作期间若有其它干扰应弃用该轮。

主动场使用 TEXZI_PERF2 连续序号和退出尾记录，按每行 LF 复算 FNV-1a 32 位校验值。仅用于发现记录丢失、意外损坏或截尾，无身份认证含义。记录器写失败、缺尾、错序、绑定未紧随同一次大稿提交、缩放变化均拒收。NSH 分别对齐父子边缘，按实际设备像素核对绘制值，不能唯一匹配时拒收。若尾请求恰等于先前已绘位置，不再等多余一帧。普通场仍用 TEXZI_PERF1。

### 隔离启动器可选的文件输出

启动器无法继承 stderr 时，在上述隔离环境额外设置 `TEXZI_SYNTHETIC_TRACE_FILE=1`。仅首个主窗在本地盘全新合成根下创建固定的 `events.txt`。遇到已有同名文件或重解析点即拒绝创建。可取得 stderr 时仍保留原始记录。

每轮须使用新目录，进程正常退出后再读取完整文件。PERF2 沿用原序号及终行检查。PERF1 文件最后增加 `TEXZI_PERF1 end COUNT CHECKSUM`。COUNT 为终行前的记录数，CHECKSUM 为此前所有行的 UTF-8 字节（含每行 LF）按 FNV-1a-32 算出的无符号十进制值，初值 2166136261，乘数 16777619。失败、缺行、截断、多余或乱序均拒收。报告中注明同步写文件的开销，与 CI 原场分开统计。

中文首笔对照单独设置 `TEXZI_SYNTHETIC_CJK=1`，关闭滚轮场，只开 `body.md`。原文为 UTF-8 无 BOM 的 `TEXZI-CJK-BODY` 加一个 LF。在 1:1 仅提交一次单字「中」。依次要求 `cjk_body 0 B`、`cjk_change S S`、`cjk_present S E`，且 0 < B <= S <= E。IME 提交另计 `cjk_ime` 和 `cjk_ime_present` 配对。另行核验保存字节。主窗 Present 成功时，同一编辑区须已绘出完整的 `中TEXZI-CJK-BODY`。此记录不能证明屏幕实际扫描输出或物理输入法预编辑，禁止混入原 `~` 场统计。

### 单次现场诊断（不计入性能样本）

仅在上述文件模式另设 `TEXZI_SYNTHETIC_DIAGNOSTICS=1`，中文和滚轮只开一项，移除 `TEXZI_SYNTHETIC_EDITS`。启动前核对固定合成稿，诊断轮有额外读盘，禁止用于性能分位统计。使用单一正文，每轮只做一次输入或向下滚轮，另核窗口、活动稿、动作和文件摘要。主窗成功绘出指定正文并绑定后，进程正常退出才在隔离根新文件 `diagnostics.txt` 留一行。缺行、截断、未绑定均按未知处理。原 `events.txt` 的校验、失败及呈交判据独立保留。

- 中文场只认原始 `fixtures/body.md` 的 15 字节。若先切模式，须在首次输入前重新绘出同一完整标记。`TEXZI_DIAG1 cjk 语言 开关 本地转换 组合 提交` 取首次合成正文组合或变更时接收线程 HKL 的 `zh-Hans`（0804 或 1004）、`other`、`unknown`，以及本窗 IMM 开关和 native 标志（1、0 或 unknown）。最后两位分别表示有无观察到组合开始或预编辑、首次变更是否由组合结束提交。布局语言不证明启用了某个具体输入法，未观察到也不能排除其它输入通道。
- 滚轮场仅认启动时 20 MiB 的 `fixtures/large.txt`，仍须原 `change_large` 和 `bound`。`TEXZI_DIAG1 wheel 到达 处理 位移` 依次表示主窗收到 WM_MOUSEWHEEL、已绑定纵向滚动节点进入滚轮处理、该节点报告正向滚轮或动画位移。三位均为 0 或 1。它们只证明同一轮内顺序观察到对应阶段，不能证明某一手势的因果、呈交或可见像素。不要把分流、未命中、非正文和未送达混为同一种失败。

### 单锚点顺序编辑（PERF3，仅合成稿）

沿用隔离目录和文件门，不设置 `TEXZI_SYNTHETIC_WHEEL`、`TEXZI_SYNTHETIC_CJK`。每进程再单独设置 `TEXZI_SYNTHETIC_EDITS=short-first-rich-10`，四段依次从下表选择。只开 `fixtures` 内与形状同名的 .md 文件，使用 `windows_performance_fixtures.py` 的原始 UTF-8 字节。工作台只绑定匹配路径、长度和 SHA-256 的单组编辑视图。

|形状（编号）|first|mid|last|
|---|---:|---:|---:|
|short (0–2)|34|589997|1179997|
|single (3–5)|34|589997|1179997|
|table (6–8)|63|590004|1179997|

数值为从 0 开始的源码字节偏移。第三段为 rich 或 source，第四段先用 10 验证，另起进程用 200。每轮由已授权操作者独立核包、语言模式、正文焦点及可见折叠光标。每周期依次输入 X、退格、A、B、C、D、四次退格。每步等对应记录，不能批量插入。首周期第 6 步和每 50 步保存，按原稿与操作核对精确字节。退出前复核目标和邻稿。打字机开关、模式与锚点分轮，不比较驱动往返时间。200 笔包含 20 次单字、80 次顺序输入、100 次删除，不能视作高速打字或真实 IME。

- 文件首行 `TEXZI_PERF3 0 run 频率 编号 笔数 锚点 富文标记` 仅证探针创建。每笔成功后写 `TEXZI_PERF3 序号 edit 输入QPC 提交QPC 呈交QPC 前修订 后修订 替换起点 替换终点 新光标 新字节数`。输入起点取正文 ChangeText 或退格事件，提交点取应用收到单笔 Store 回执，呈交点取主窗提交成功。记录文件同步写入发生在本笔终点之后。
- 必须在原正文、同一修订提交后挂载文本，且目标字形与可绘区和本帧损伤区相交。源码按显示行的绝对字节区间核对实际切片，富文按选区所在块、表格行列及块内 UTF-16 光标核对。新挂载行也可核对。视图换代、重复段落错位、缺步、连发覆盖均不计。冷开仅预置选区、尚未滚到目标的首次导航与预热后已可见的同锚输入分开记录。终行按 PERF1 文件规则核计数和校验和，计数含首行。`incomplete` 仅诊断是否绑定、输入与提交时点及失败位，整轮拒收。成功 Present 不代表显示器扫描输出。
- 在正常退出后执行 `python scripts/windows_edit_trace.py short-first-rich-10 <events.txt路径>`。按实际场次替换标识。工具检查记录链并分组计算最近秩分位，仅证事件完整性。提交统计前仍须外部核验包身份、进程、稿件及保存结果。无实采则缺样，禁止以离线控制数据计分。

### 单独诊断提交后的工作量

仅给上述 10 笔合成进程额外设置 `TEXZI_SYNTHETIC_EDIT_STAGES=1`。同一 events.txt 在每条 edit 前（或退出时未完成的提交前）另写 `TEXZI_COST1 序号 后修订` 和七组整数，每组为调用次数、累计工作量、累计纳秒。顺序为富文 sync_tree（原块数）、DirectWrite prepare（UTF-8 字节）、measure、first_baseline、layout（均为 UTF-16 单元）、record（录制次数）、paint（字形运行段数）。仅统计同进程在该次 Store 回执后进入并在结算前完成的调用，包含同期其它控件。阶段会嵌套或并行，不能相加或归为某一行的独占耗时。无记录不推断为零。该场带额外开销，普通校验器按多余记录拒收，不进入正常分位数。首窗出现前的等待另查，未发起输入不能据此推断瓶颈。

### 富文十笔分段（FLOW1）

只在上述 COST1 已启用、单组富文且十笔的进程生效。启动方式、原稿与锚点验证不变。每笔成功的文件顺序为 FLOW1、COST1、PERF3 edit。三条记录共享序号和后修订，校验覆盖首行和十笔共 31 行，另有末尾 `TEXZI_PERF3 end 31 <checksum>` 一行，完整文件共 32 行。缺行、错代、截尾或失败结尾均不准入。源模式 COST1 和普通 PERF3 不加此行。用 `python scripts/windows_edit_trace.py short-first-rich-10 events.txt --flow` 单独判读，另核同包身份、屏幕和存盘。只输出诊断，禁止纳入分位数。

`TEXZI_FLOW1 序号 后修订` 之后依次为下列十六个数字。除三个计数或序号外，均为原始 QPC，与 PERF3 同频。时间差换算成毫秒时乘 1000 再除首行频率。时间 0 表示缺点，不能补零耗时。无法绑定正文批或成功帧时保留原件，解析器拒收；可选点缺失时输出 null。

| 字段 | 观测边界 |
| --- | --- |
| session、published | 同一正文的 session.commit 返回后进入 publish_rich_change、发出变更通知后。Store 至 session 包含会话前处理和同步回调。published 不代表订阅方已处理完。 |
| marksCalls、marksFirst、marksLast | 工作台原有富文行号派生次数、首次进入和最后返回。关闭行号时应缺点，多次时是外包区间。 |
| batch、submit、apply、applied | 本笔提交后挂载批的局部序号、引擎发送前、平台应用起止。只选最后写入本次成功画出字形的那个正文节点的 Text 批，不把相邻批当作同批。平台重入绘制时可能尚无应用终点。 |
| attempts、firstAttempt | 提交后原主窗进入 window_frame 的次数和首个入口，含未就绪或无关重绘，不能归为丢帧。 |
| request、ready、draw、drawn、present | 最终成功帧进入 window_frame、交换链可用、draw_into 起止、调用交换链 present 前。末点沿用 PERF3 成功返回的 QPC，不声称屏幕已扫描显示。 |

同一成功帧的 request→ready→draw→drawn→present→呈交按相邻点分段。引擎 submit→apply 为渠道等待，apply→applied 为平台应用。批应用可能与绘制重入，行号派生与 COST1 子项也会交叠，均不可直接加总。published→submit 包括未单独标记的响应式工作、引擎布局和调度，applied→request 仅在顺序成立时报告排队间隙。不要把任一区间全归为单个函数或操作系统等待。

## #226 同包校准（只用于隔离合成稿）

这是两场独立的负控。使用同一已核验 ZIP 和同一 GUI SHA，各起全新进程、全新目录。保留实际包和环境身份、原始回执、UIA 和图像。校准场不进入启动、输入或滚动分位数。不要把旧包、改包和新包合算。

1. 沿用上文独立环境。进程的 TEMP、TMP 指向同一私有本地目录，直接子目录 `texzi-startup-<唯一值>` 的绝对路径记为根。设置 `TEXZI_SYNTHETIC_TRACE` 为根、`TEXZI_SYNTHETIC_TRACE_FILE=1`，LOCALAPPDATA、APPDATA、cwd 分别为根下 local、roaming、fixtures。仅用合成配置，关闭闪写全局键、启动更新和会话恢复，保留 20 MiB 自动完整导入。移除 TEXZI_SYNTHETIC_EDITS、TEXZI_SYNTHETIC_CJK 和 TEXZI_SYNTHETIC_DIAGNOSTICS。
2. 只放原启动脚本的 `fixtures\large.txt`。每行 ASCII 的 TEXZI-LARGE-BODY 补点到 127 字节，再加 LF，重复 163840 次，并将全稿从零起第 20 字节替换为 LF。仅限已授权 QA 从上述环境的 Cua Driver 使用 launch_app，additional_arguments 严格为 `--texzi-new-window` 和该文件的完整绝对路径（原生反斜杠）。单窗、单签，不复用其他实例。
3. 加载场设置 `TEXZI_SYNTHETIC_CALIBRATION=load-v1`，移除 TEXZI_SYNTHETIC_WHEEL。不要输入。检查同一窗口先有预览检查器、无正文，再有正文和完整加载状态。后台先核文件身份和全部合成字节，主窗成功呈交预览占位后才额外等待一次 1600 ms，等待总预算 6 秒。首读指应用进入原预览读取路径，预核本身会读盘，因此不证明冷盘耗时。记录顺序为 load_case、main、placeholder、read、page、body、imported。main 为首次主窗呈交，可与 placeholder 同帧。其后分别为首读开始、首页已装入、预览的完整首行已呈交、具名完整稿替换就位。保留读取前和导入后图像与 UIA，核原稿字节不变。若原调度先装完全文才画出正文，拒收，不推迟导入。
4. 滚动场另设 `TEXZI_SYNTHETIC_CALIBRATION=wheel-v1` 和 `TEXZI_SYNTHETIC_WHEEL=1`。等自动完整导入后按原场在首位输入一次 ASCII `~`，等 change、change_large、bound，保存并核全稿。仅一次实际向下滚动，同段首个真实位移呈交后，第二个可匹配位移帧在提交前等待一次 60 ms。hold 紧接成功的 scroll 或 scroll_more，取同段前一位移到该帧的实际 QPC 间隔。有效期仍为 250 ms，不补帧。等待滚动结束至少 250 ms，复核活动稿和写盘结果。未送达、只有一帧、续成新段、错位、超时、未完动作一律拒收。
5. 正常退出后核根下独占新建的 `calibration.txt`。只认 `TEXZI_CAL1 序号 事件 a b` 加 LF，序号从 1 连续递增。首条 load_case 或 wheel_case 的 a 为 QPC 频率，b 为主窗绑定时点。hold 的 a、b 为等待两端，其他事件 b 为对应真实时点。按 `1000 × QPC差 / 频率` 换算，检查等待下界和先后顺序。正常尾为 `TEXZI_CAL1 end 条数 校验和`，FNV-1a 32 位从 2166136261 起，逐条含 LF、排除尾行。任何缺行、错序、短等待、重复、failed、校验错误或缺失外部证据只保留原件。成功 Present 不代表扫描输出。普通复跑移除校准变量，按原协议独立执行。

### 滚轮投递前的独立诊断

仅限已授权的手动向下滚动合成场。在原有 20 MiB 稿、隔离根和 TRACE_FILE、WHEEL、DIAGNOSTICS 三项均显式开启的前提下，另设 `TEXZI_SYNTHETIC_POINTER=1`，不与校准或正式分位场混用。绑定正文后仅新建根下 `pointer.txt`。每行 `TEXZI_POINTER1 序号 QPC 频率 命中`，从 1 起，最多 512 次，主窗收到第一条滚轮消息后停止。主窗绘制、获焦、鼠标移动时只读检查系统实际指针、前台归属与向下滚动目标；离开或失焦记 0。没有轮询或主动重绘，静止时可能没有新记录。

投递前核对同一进程、同机 QPC 与频率、连续序号、完整行及最后一行命中 1，建议距当前不超过 100 ms。缺失、过期、达到上限、已换焦、输入场景变化或其他不确定情形均跳过。该回执只证明采样当时的状态，不能保证后续路由，更不能证明已收到滚轮、已位移或成功呈交。诊断场单列，不计入正常样本。

### 合成场的显示器信息

在全新合成根和原采集条件下，同时设 `TEXZI_SYNTHETIC_TRACE_FILE=1`、`TEXZI_SYNTHETIC_DISPLAY=1`。正常退出后另读根下独占新建的 `display.txt`，只接受本轮唯一完整 LF 行 `TEXZI_DISPLAY1 状态 物理宽 物理高 DPI scale Hz`。原事件序列和校验仍须独立通过。缺件、退出中断、原目录已有同名文件或未知字段不能用于刷新率分组。原 wheelHz 是 QPC 计数频率。

首次主窗显示后与关闭前读取对应屏幕。仅 stable 且全部数值有效时按显示模式分组，unknown 保留已知值。跨屏、DPI 或拓扑变化标 changed，返回原屏也不恢复。未收到的瞬时变化无法排除。Hz 为系统报告的显示模式整数频率，不能据此断言实际扫描时刻或可变刷新率。开启此项的启动样本单列。

### 主动滚轮拒收原因（可选）

仅在已开启 `TEXZI_SYNTHETIC_TRACE_FILE=1`、`TEXZI_SYNTHETIC_WHEEL=1` 和
`TEXZI_SYNTHETIC_DIAGNOSTICS=1` 的普通主动场，另设
`TEXZI_SYNTHETIC_WHEEL_VERDICTS=1`。沿用合成根、20 MiB 原件校验和实际正文
绑定。校准场及中文、编辑计时场不启用。固定新建 `wheel-verdicts.txt`，
绑定后的判定存在内存中，退出时一次写出，不含位置、正文、窗口或设备标识。

每条为 `TEXZI_WHEEL1 原序号 原事件 原因`，按序号关联 `events.txt`。
`wheel/notch` 表示接收，`motion` 打开待核队列，`scroll/scroll_more`
区分 `exact` 精确请求与 `pixel` 唯一像素匹配。重绘不增记帧。
若本批原始偏移已证实向前呈交，且仅剩一个处于该偏移与已显示像素之间的
同像素请求，暂存本次判定。下一次观察若恰为同层、同倍率、同手势内的
精确末点请求，仍按原呈交时间记一次 `scroll/pixel`。若先出现其他动作、
新图层提交、重绘或结束，保留 `scroll_more` 和未结请求。
`unmatched` 的 `scale/binding/frame/request` 分别表示比例变化、绑定失效、
绘制位置变化、帧内请求变化；`expired/invalid/reverse/no_candidate/ambiguous`
分别表示超过手势区间、非有限值、逆向、无候选、多个候选。
`foreign` 和 `interrupted` 同样保留拒收。尾行为
`TEXZI_WHEEL1 end或failed 原账总数 原账校验和 侧录条数`。任一序号、事件、
尾行或计数不符即弃用侧录。正式取数仍只按原账判定，任何拒收均不得由侧录抵消。

### 连续滚轮诊断复核（只读，不进分位数）

沿用开头的 ZIP、EXE、commit、run 和 attempt 核验。每场新建合成根，
分别做首读校准、慢帧校准、连续滚轮诊断和普通主动滚轮。各场独立归档。
连续诊断沿用普通场两稿及写盘顺序，在 TRACE_FILE、WHEEL、DIAGNOSTICS
之外，同时设 `TEXZI_SYNTHETIC_DISPLAY=1`、`TEXZI_SYNTHETIC_WHEEL_VERDICTS=1`，
关闭校准和其它输入场。单次诊断可检查到达、处理、位移；要查跨手势失配，
需保持同窗同稿，在至少 10 秒的区间内向下连续滚动，末次提交后留足 250 ms。
退出后把该场原始 QPC 频率及起止读数传给脚本。以下示例的 `$h` 是当次
启动器回执，`$root` 是当次合成根。

```powershell
python scripts/windows_wheel_audit.py $root --qpc-frequency $h.wheelHz --wheel-start $h.wheelStart --wheel-end $h.wheelEnd
```

脚本核对 `events.txt` 原账、`wheel-verdicts.txt` 逐笔序号和原因、
`diagnostics.txt` 三阶段与 `display.txt`。输出 JSON 分列 `qpcFrequency` 和
`display.displayRefreshHz`，按原序号、当时已开启的段数和 QPC 列出每次拒收。
侧录损坏、原账拒收、阶段缺失、显示模式不稳定等均非零退出，保留全部原件。
无侧录的旧场不能倒推原因。退出 0 只说明诊断记录内部一致，显示器及到达
回执本身不含原账校验和，仍须外部核对同次进程、同包、活动稿和首尾文件摘要。
不得以诊断场或未拒收的局部段落替代普通场。普通场去掉 DIAGNOSTICS、POINTER
和 WHEEL_VERDICTS；仅在实际显示模式确为 60 Hz 时对照 60 Hz 预算。

## 每次按键的工作量（无窗口，可在本机和 CI 复跑）

`scripts/markdown_editing_work.py` 在完整工作台里逐字键入，用 DirectWrite 真实排版，不建窗口、不写盘、不碰用户桌面。它回答“改动前后，同一次按键多做或少做了什么”，不回答用户看到的延迟。后者仍用上面的同包测量。

```powershell
# 先编译优化版测试程序，再从 cargo 输出取得它的路径。
cargo test --release -p texzi-app --bin texzi-app --no-run --locked
python scripts/markdown_editing_work.py run --exe $exe --out $new --label after --commit $commit
python scripts/markdown_editing_work.py compare $old $new
```

每组一个新进程，在稿件首、中、末三处之一连续键入，默认 200 次。视图有 rich（富文本，光标处为源码）、typewriter（同上并开打字机）、source（纯文本）与 outline（在标题里键入，另等大纲条目跟上）。样本是上面生成器的 short、table、mixed、single 四份，另加 480 个标题的 headings（大纲只读 256 KiB、512 条以内）。

| 字段 | 含义 |
| --- | --- |
| handled_us、committed_us、settled_us | 从事件送达起，到文稿和显示已含该字、改动的视图已排好、没有剩余工作 |
| outlined_us | 大纲条目显示该标题的新文字。应用在停顿 90 ms 后才重读大纲，其中含这段等待 |
| complete_reads、partial_reads、partial_bytes | 整篇重读的次数（含为查找链接而读的）、局部重读的次数，以及局部重读交给解析器的字节数 |
| prepared、laid_out 及其 _bytes | 重新整形、重新排版的文本段数与字节数。没有计入的段落沿用原来的排版 |
| items | 会送往窗口的改动数 |
| idle_items、idle_prepared | 200 ms 内没有任何输入时的改动数和整形数。光标闪烁约半秒一次，算 1 项 |

`run.json` 记录程序与样本的 SHA-256、系统、处理器、每组峰值工作集和处理器时间，`raw` 保留每一次按键。少一轮、乱序、超时或进程失败的组照样保留，但整次命令返回非零。`compare` 重算原始轮次，样本、位置或次数不同就拒绝比较，一组都没有时也拒绝。两边每一组都必须没有失败、标为完整，并且重算出的轮数等于请求的次数。否则该组只列 `unfinished` 和原因，不列数值，命令返回 1。完整的组里，任一组 settled_us 的 p95 超过改动前的 1.25 倍时返回 1，可用 `--limit` 调整。

时间只能在同一台空闲机器上比较。次数和字节数与机器无关，`a_key_in_a_long_text_reads_and_shapes_only_its_neighbourhood` 随普通测试守住它们的上限。小于 60,000 字节的稿件在测试程序里会额外核对每次局部重读，时间偏大，不要用来计时。采集格式和回退检出由 `python scripts/test_markdown_editing_work.py -v` 自检，其中人为放慢一次按键和一整版程序，两者都必须能看出来。
