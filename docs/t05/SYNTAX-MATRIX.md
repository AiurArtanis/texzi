# T05/T06 首版语法验收矩阵

快速打开/Zen 菜单接线的 `compile35/runtime28` 已实际149/149、exit0；新增3个只读目录fixture与4个真实NSH Keymap/状态断言。它们不执行Explorer、窗口焦点或真实菜单GUI；`compile34` 的 E0507 闭包编译失败保留。更多组仍未实现，菜单明确说明而不把改现有方向冒充新建组；T07保存和剪贴板限制仍是完整验收未闭项。

链接创建、P/H1–H6 样式及菜单后端增量在 `compile33/runtime27` 已实际 142/142、exit0。包含 U+2028 等非LF断点导致的 EOL 索引崩溃修复、原始字节/来源与一次 UndoRedo；新增标题字面 `#` 仅在派生导入修补 AST 和临时字符串，不改原 Source。`runtime23` 的137/139（一个真实panic、一个BOM测试预期错误）、`runtime24` 的141/142及定点诊断失败原样保留；定点修复后1/1及全142均过。这是组件结果，新增GUI仍须按最终同包原链实测，不能批量放行16行、嵌套/多行及全菜单。

依据 [PRD 第 8 节](../design-v1/docs/PRD.md#8-原生-markdown-所见即所得)，保留首版 16 行语法矩阵与 FR-MD-04–13 全部要求。原设计文件未修改。

固定组件基线 `125cd46e17476ffe07dde5dcc0c3461679754878` 的同包富文本测试 108/108、exit0，包含本清单16行、8组合的所列断言；整体仍 **PARTIAL**。原 `runtime03` 的52项是历史组件记录。JSON 中各项 GUI NOT_RUN 指其固定混合EOL原文尚未逐项运行，不表示其它语料的GUI从未执行；有限GUI证据按版本另列，不能批量升级整行或人工验收。

界面入口增量的 `runtime12` 已实际执行89/89、exit0（2026-11-18，本地未提交整合反馈，固定身份以随后包内 build-identity 与实际重跑为准）。新增真实 Owner/Store 断言包括：链接/图片属性与引用定义、原样块局部源码和明确整块删除、图片占位/地址解析策略、列表 Enter/空项退出/普通列表缩进、表格行列/对齐/表头与未编辑单元格字节、表内行内代码转义管道。它们是组件通过，不代表这些新界面入口已由 GUI 验收。runtime05–11的实际失败全部保留。

标题自动转换另捕获触发空格已提交、结构转换尚未发生的真实 Store 状态，比较 Undo/Redo 的完整字节、token、Profile、EOL、provenance、dirty 及历史深度；源码往返不清 redo。富文本字面标记允许在新增局部用 Markdown 转义/实体编码，例 `\###&#32;` 显示为 `### `，不是承诺把字面标记裸写源码后仍作为普通段落。

代码块/表格按键的下一增量已在 `compile20/runtime15` 实际编译及运行99/99、native和wrapper均exit0。新增8项覆盖围栏语言词和额外info保留、取消、退出优先复用后续正文/文末补段、真实Tab/Shift+Tab混合EOL及Source Undo、原样/缩进/未闭围栏/IME/过期拒绝和伪meta；新增2项覆盖installed Enter向表格下一行同列导航、末行提示、零正文/history/token/dirty增量及已有Source Undo。完整代码高亮/所有导航与GUI不由此关闭。`runtime14`的97项原native0但wrapper沿用先前rg的exit1，原回执保留，不冒wrapper0或产品FAIL。

f66真实GUI任务行尾Enter拒绝另见[空任务投影决策](../decisions/2026-11-18-empty-task-projection.md)。精确反例及字面保留回归补齐后，`1330df6` 同包101/101，并取得原Steamy三轮GUI自然exit0；原Rusty已在 `evidence/TX-next-portable-1330df6-stage-review.md` 有限关闭 TASK-ENTER-01。它不批量放行完整列表/任务矩阵；旧f66失败和fixture大小写准备错误均保留。

下一着色增量使用原生只读decorations，仅有限Rust/JSON词法，不增依赖或资源下载。6项组件核固定UTF16范围、两主题实际颜色类、缓存随内容/语言/块位移/Undo更新、取装饰不改Body/token/history/dirty；未知/无语言/原样/超限保持plain。性能计划正常块/长行阈值作为保护依据，2ms slice仅工程预算，不作性能达标声明。新增独立跨View历史回归核Source前插/编辑后在Rich Undo/Redo的最近可见位置与真实NativeView同步，0额外正文事务。运行与新GUI按候选证据分层，完整矩阵不批量通过。

机器可读固定语料与分层状态在 [SYNTAX-MATRIX.json](SYNTAX-MATRIX.json)，执行代码在 [syntax_matrix_tests.rs](../../crates/texzi-app/src/syntax_matrix_tests.rs)。JSON 的每一行分别保留 original_bytes、formatted_display、direct_edit、source_reachable、component、gui、manual 和证据引用。

目前的组件断言沿用 MD14 和 MD16 的原始混合行尾语料，验证行内、块公式的真实节点和定界符，以及脚注上标节点与可编辑定义。自定义容器和未知 HTML 邻块继续按原样检查。下表保留首版基线的历史验收范围。

| ID | PRD 原语法行 | 已编写的严格组件行为 | 仍须独立覆盖 |
|---|---|---|---|
| MD01 | 段落、空行、软/硬换行 | 可见叶输入，软/硬换行节点保留 | Enter 拆段、Shift+Enter、Backspace、真实输入 |
| MD02 | ATX 与 Setext 标题 | H1–H6/Setext 节点，ATX/两类 Setext 正文改字保原形式 | 改级别必要定界符、菜单及视觉 |
| MD03 | 粗体、斜体、删除线 | 三类 marks，编辑正文保星号/下划线选择 | 格式动作/后续样式、跨标记选择、交叉未知定界 |
| MD04 | 行内代码 | 正文编辑；内部新增反引号仅增长当前围栏 | 真实按键、更多空格/反引号边界 |
| MD05 | 无序/有序/嵌套列表 | bullet/ordered/nested 节点，文字编辑保符号/起始数 | Enter/空项退出、缩进/反缩进、降级/合并 |
| MD06 | 任务列表 | 文字编辑；单 checked 状态只改一个任务标记 | 原生框视觉、点击与文字命中、键盘焦点 |
| MD07 | 引用、分隔线 | 引用文字与分隔线语义节点 | 引用结构操作、分隔线整体选择/剪切/删除 |
| MD08 | 普通/自动/引用链接 | 显示文字与 href mark；文字编辑保持引用式及原定义 | 地址浮层、引用目标只改对应定义、悬停 |
| MD09 | 围栏与缩进代码块 | 两种 codeBlock 文字编辑保原文、语言和围栏 | Enter/Tab、退出/方向键、高亮、语言及闭合围栏边界 |
| MD10 | GFM 管道表格 | 表头/正文节点、单元格改字保对齐/间距 | 增删行列、对齐、全部导航/表头升级/末行列删除 |
| MD11 | 本地/相对路径图片 | image 节点；src/alt 局部修改与共享历史 | 浮层、路径行为、无资产搬移/上传 |
| MD12 | 远程图片 | image 节点；src/alt 局部修改与共享历史 | ask/占位/取消/失败重试、网络与浮层 |
| MD13 | 原始 HTML | 完整惰性原样文本块；返回源码真实输入并撤销 | 局部编辑源码动作、整块选择；运行层脚本不执行 |
| MD14 | 数学 | 行内/块公式含定界符的完整原样块；源码可达 | 局部源码动作及展示；不承诺数学排版 |
| MD15 | Mermaid 围栏 | 代码块展示、代码文本改字 | 原生键盘编辑；不承诺图形渲染 |
| MD16 | 脚注/自定义容器/未知方言 | 三种原样块完整内容、顺序与源码可达 | 局部源码动作、整块选择删除/剪切 |

以上固定字节断言已取得组件运行证据，但各行完整行为仍为 **PARTIAL**；固定JSON语料GUI及人工仍 **NOT_RUN**。MD13、MD14、MD16 按 PRD 走源码编辑，不以原样块显示或源码可达宣称结构直接编辑完成。其它语料的链接/图片浮层、原样块、表格结构和代码控件有限GUI分别见 `evidence/steamy/independent-f66a7a0/REPORT.md` 与 `independent-1330df6/REPORT.md`，不套用到未测候选或完整组合。

每项固定原文都同时包含 CRLF、LF、CR 与独立未知 HTML 邻块。单个改字的预期由人工指定的 before/after 范围生成完整原始字节预期，未使用 serializer/parser 的输出作为期望值。断言还核对范围外原始 provenance，不仅比对渲染文本。

组件路径为 public RichOwner::new → EditorSession.dispatch → NativeView → 唯一 Store。每次选择均要求正文 revision/token/history/dirty 不变；每次已实现直接动作要求一次 Store 历史、完整字节预期、RichEditor 已安装的 Ctrl-Z/Ctrl-Y，以及源码适配器 Undo/Redo。

ModeGate 测试对 16 项及 8 种组合分别执行 100 次真实组件 source→rich→source 调用并挂载源码；核对原始字节、revision、token、EOL、provenance、history 和 dirty 不变。另对全部 16 项预置 redo 后往返 100 次，验证 redo 未被切换清空。它是有真实 Store 的组件测试，**不是 100 次 GUI 切换**。

组合语料独立列在 JSON：

- COMBO01：引用 → 有序列表 → 粗体，含续行。
- COMBO02：嵌套任务列表/普通列表/链接。
- COMBO03：表格单元格内格式、链接、代码及转义管道。
- COMBO04：同文重复于粗体、普通字、斜体与行内代码，逐一修改四个节点。
- COMBO05：反斜杠转义、命名实体、emoji 数字实体及版权数字实体；逐项替换。
- COMBO06：Setext 标题内实体与重复可见文字。
- COMBO07：围栏语言、代码首行与后行同文，定位正文而非语言。
- COMBO08：BOM 与中英/emoji 组合、混合换行和未知邻块。

FR-MD-04–13 在 JSON rules 中逐条保留。完整块结构、IME、所有表格动作、代码导航、并排与同步滚动、多光标、剪贴板、拖放及后台预算尚未批量关闭。有限已测GUI与JSON固定语料/未覆盖行为分开，不以整条 NOT_RUN 抹掉历史运行，也不把子项PASS冒充整条通过。剪贴板验证持续暂停；保存仍受T07审批边界阻塞。

下一命令接线增量复用当前逻辑视图常驻的属性表单；格式/任务/表格/退出命令执行后核Owner状态，不把dispatch函数返回代替实际提交。多选区仅在纯模式往返且revision及两逻辑视图位置代次未变时恢复；导航/正文变化优先当前位置并提示，原样块精确源码入口不恢复旧多选。新增14组件在 `compile29/runtime22` 实际122/122、exit0，默认表格插行/列遵守原命令表的after；最终以新固定包复跑和GUI记录为准。JSON不嵌入自身未来commit，当前包身份取 `build-identity.txt` 和 `SHA256SUMS.txt`，历史组件基线另记，避免套用旧exe hash。

运行本候选后才可补证据：

~~~powershell
cargo test --locked -p texzi-app syntax_matrix_tests -- --nocapture
~~~

候选 commit、二进制 SHA-256、测试日志/退出码、各项组件结果和后续 GUI/人工记录须分别填入 JSON。遇到拒绝或不满足的原样/格式语义，保留失败及精确行为；不能改为较弱的“不丢原文”断言后填直接编辑 PASS。

