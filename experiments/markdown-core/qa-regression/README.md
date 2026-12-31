# Markdown 独立回归

在 **同一源码树** 的干净检出上运行。只需 Python 3.11+ 标准库及已构建的 texzi-app 工作台 libtest。普通 Texzi GUI 程序不能替用。先确认输入来自受信的测试构建。全套会启动大量短命进程，串行运行。使用全新、空间充足的短路径，避免 Windows 长路径问题。

~~~powershell
python -I -B -X utf8 experiments/markdown-core/qa-regression/run.py --exe D:/qa/workbench-mounted.exe --out D:/qa/r01
$LASTEXITCODE
~~~

可加 `--sha` 固定输入 SHA-256，或用 `--scratch` 指向独立新目录。默认工作副本和隔离数据在输出目录下。测试时不读用户文库、不用系统剪贴板或实体输入。启动前先复制输入映像、复哈再列名，隔离临时目录与配置路径。完成后再次核对原件及副本。保留原始日志，严禁拿 `finished.json` 的 complete 当通过。

| 返回值 | 判读 |
|---|---|
| 0 | 所选组符合预期，包括明确要求不修改的选择与保护。 |
| 1 | 观察到真实测试失败、断言未满足或未经审核的基线偏差。先看 report/issues.json。 |
| 2 | 运行或核验不完整，如缺名、重复、缺阶段、超时、混入另一映像。 |
| 3 | 没有新增失败，仍有历史调查的非零退出。不能声明全过。 |

打开 `report/index.html` 离线筛选。先查“需复查”，再查“历史观察”。按“对照基线”下的“原盘面差异”查看旧 32 条。末端自动链接另保留通用探针非零及独立判据。summary.json 中 historical 扣除 accepted_literal_differences 后是表中“历史观察”行数 legacy_observations。未定位 not_mapped 不算已投操作。每条记录链接原日志，检查 `QUIET_PARITY` 和组件首断言。组件组链接同批输出与诊断，按全名定位。表格两条另核 `QA_TABLE` 五个阶段。命令动作指挂载工作台或组件分发。没有采集系统按键、冷启、屏幕、系统候选词或真实桌面拖拽。

## 另验 8 份原稿的源码原位与对象入口

旧调查中普通富文光标未到达 128 次。原 30 组及其退出码保留。用同一工作台测试件在两个全新、同级的输出目录先跑补验，再跑主表。主表在报告程序 SHA-256 一致时链接 [对象补验页](objects.py) 生成的 `objects/index.html`。另有 `objects/verified.json`，含逐阶段真实盘面、修订、范围与重开模型。两次退出码单独采集。

~~~powershell
$qa = 'experiments/markdown-core/qa-regression'
$exe = 'D:/qa/workbench-mounted.exe'
$root = 'D:/qa/r02'
python -I -B -X utf8 "$qa/objects.py" --exe $exe --out "$root/objects"
if ($LASTEXITCODE -ne 0) { throw "原稿补验失败，保留 $root/objects" }
python -I -B -X utf8 "$qa/run.py" --exe $exe --out "$root/matrix"
$LASTEXITCODE
~~~

补验退出 0 要求 8 个测试名全过、44 路每路 3 个实际保存与重开阶段完整、选区以外逐字不变。1 为测试失败或未选字节变化，2 为输入、范围或回执不完整。可选 `--sha` 固定受信映像，`--scratch` 指向另一个新建的隔离运行根。

- 同一 [catalog.json](catalog.json) 去标记。MD07-rule、MD11/12-image、MD14 四种公式、MD16-meta 各 LF 和 CRLF，切回源码在原 UTF-8 范围正选、反选替换 32 路，撤销恢复方向，重做恢复落点。选 z 用于区别相邻的 q 公式。
- 4 次图片对象先改 alt 草稿后取消，重开再提交。只比较属性和稿件，不请求链接或图片。8 次公式走点击处理器，未输入前关闭，再次打开并更新正文。公式输入即时提交，未宣称关闭能回滚已提交的修改。
- 覆盖编辑器、属性和文件层，不含系统真实按键、原生窗口或跨进程重启。替代入口能完成的操作与旧调查未投递的 Enter、组合输入等分开。

## 固定范围与增量

* [覆盖清单](coverage.md) 给出 MD01–16、方言、原 29 个优先和 20 个专项动作如何落到对应路径。历史输入来自 12-04-editor-parity-design-dna 任务的 parity-cases.json 和历次独验归档，已随本目录固定。`catalog.json` 保留 68 展开语法与 29 优先原本。`seeds/syntax-actions.json` 采用当时 27 优先的调查版本，只对两种表格标签 Delete 多标了保护。原生 pointer-edit 无法凭文本入口投递，单列组件证据。
* 16 组历史 1,601 条由 `baseline.json` 与 `reference.json` 锁定。前者锁输入、数量及原始记录摘要，后者按样本、展开级、行尾与动作锁每一结果及其落盘点。主调查 1,479 条和 #85/#160 增补 122 条共 5,101 个旧保存检查点。保留历史非零退出与差异，不自动刷新基线。
* `cross` 26 类上下文 × 9 个变体，共 234 条。定位使用实际 UTF-8 字节。正反选、预编辑和提交、粘贴各跑 LF 与 CRLF。剩余一条为随机种子 149160854 的四步混合换行连续写入，逐次保存和逐级撤重。初稿含 BOM、组合字、家庭类 ZWJ 字素及作者原有拼写。MD13 的 9 条只证原样保护。
* `units` 124 条。对重音、家庭、旗帜、肤色、变体选择符与补充平面字分别验证整笔替换、插入、反选、输入框、组字、粘贴、退格、向前删、同笔含下一字及分笔输入。另设两普通可见字的同笔与分笔对照。独验按已知完整字素断言每个中间盘面，绝不靠 Python 字符串长度决定是否完整。
* `eof-probe` 48 条含未闭合围栏末端无换行、尾换行、换行后追加正文和行内尾空白。`seams` 32 条验证删除强调定界符旁一格。`priority` 36 条含 12 条方向与端点独验。`commands` 14 条段落和代码操作。
* `links` 单独复放 16 个链接编辑，`bindings` 读取其中 6 次真实 save-final，给其合成副本只替换一条定义目的，重开检查仅两处跟随且四处未变。`--groups links bindings` 需顺序传入。绑定检查采用原物理字节，mixed 是协议名，实际行尾在 ID 中。改定义由测试脚本造新输入，应用内定义提交另看组件测试。
* `named` 701 个旧组件测试，`added`、`tables`、`routes`、`link-owner` 分别补新建 Rust 组件。structural 单列 32 个旧清单外的专项结构操作。新名与旧名分组，旧映像可指定 `--groups named`。针对性复放可传 `--groups cross units` 等，指定组的成功只对这些组有效。组件内多条子情形不膨胀为独立测试。
* 每条独立运行沿用相邻目录的 [采集器](../../quiet-input/run-matrix.py)。采集器记录原始退出，`audit.py` 重读 stdout、stderr、真实保存与重新解析结果、组顺序和历史，不依赖单行汇总。旧 50 条 cases 是早期四阶段协议，只有盘面，没有每步模型。遇到保护、首键拒绝和定位失败要看抵达范围。指定旧件回看时可用 `python -I -B -X utf8 experiments/markdown-core/qa-regression/audit.py D:/qa/r01 --out D:/qa/read01`，子集需同时指定 `--expect` 与完整组名。复核不再执行映像。

增加用例先定初稿、字节边界与方向，定义每步可见文本、未选前后文、保存与撤重预期。新增具名先核 `--list` 与独立性，明确更新组和数量。不要覆盖首败，不要把测试缺陷、保护拒写或未实现的路径计为编辑成功。

## 0.8.0 与锁定基线的预期差异

结构键改由原文规则执行后，下列结果与 `reference.json` 不同，均为有意改变。基线不刷新，报告仍会把它们列为“需复查”。

| 组 | 条数 | 差异 |
| --- | ---: | --- |
| 85-exact | 16 | 回车不再在两项之间另插空行（#256）。缩进再退回后序号复原，不再变成 1（#312） |
| lineEnd | 2 | 标题后的第二次回车起每次只写一个换行（#256） |
| qa-literal | 2 | 由不一致变为一致 |
| syntax-actions | 10 | 原来拒写，现在可以编辑：缩进代码、未知容器与引用内列表的回车，引用内列表跨项替换 |

`h2`、`five`、`parity-input`、`hierarchy-table` 的结论不变，中途保存的字节按同样两条规则变化。其余各组逐条相同。
