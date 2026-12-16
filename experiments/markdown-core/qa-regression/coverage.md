# 语料和证据索引

在对应目录打开 `report/index.html`，按第一列 ID 前缀、动作、组或结论筛选。`catalog.json` 以 ¦ 为插入点、⟦ ⟧ 为选区，`seeds/` 保存原来的 UTF-8 输入。通用语法调查走富文真实挂载，普通文本位插入、向前删、退格、替换、左移再输、Enter、Shift+Enter、大写与组合提交。61 个定义中 ATX 展开 6 级、扩展标题展开 3 档，68 × 2 行尾 × 9 个动作。下表固定 **4f9db491 旧件**，新件每次由实际输出重算，绝不覆盖原拒绝和原失败。

## 语法层

“写入”只看末态与初稿字节是否不同，含旧字面拼接差异。不能由写入数推算语法通过数。后四栏分别为拒写、未映射、有明确防护、未见编辑。

| 编号 | 内容 | 写入 | 拒 | 缺 | 护 | 未改 | 另一路或原因 |
|---|---|---:|---:|---:|---:|---:|---|
| MD01 | 段落、分行、连续空白 | 54 | 0 | 0 | 0 | 0 | commands 段内 Ctrl+Enter 和 text-breaks |
| MD02 | ATX、Setext、空标题、七井号 | 184 | 14 | 0 | 0 | 0 | ATX 软换行拒绝。另验标题换级、行尾及 #160 |
| MD03 | 强调、粗体、删除线 | 90 | 0 | 0 | 0 | 0 | seams 双侧删空格，标记冲突的完整投影 |
| MD04 | 行内反引号 | 18 | 0 | 0 | 0 | 0 | 定界符扩展、接缝及混合行尾 |
| MD05 | 列表标记、嵌套、序号 | 126 | 0 | 0 | 0 | 0 | #85 和 #160 中项与跨层、作者格式 |
| MD06 | 任务 | 36 | 0 | 0 | 0 | 0 | 勾选、拆项、新空项缩进 |
| MD07 | 引用、分隔线 | 28 | 2 | 2 | 0 | 4 | 分隔线无法按普通文字精确反选。首键选对象，divider-history 查后续 |
| MD08 | 内联、引用、自动链接 | 40 | 14 | 0 | 0 | 0 | 尖括号链接标签与目标共用源，独验目的地址是否保持 |
| MD09 | 围栏、缩进代码、未闭合 | 68 | 4 | 0 | 0 | 0 | 缩进 Enter 与未闭合 Shift+Enter。独立 48 条 EOF 和退出命令 |
| MD10 | 表格、短行、嵌入对象 | 52 | 16 | 0 | 4 | 0 | 普通 Enter 与 Shift+Enter 未成单元格换行。配对标签单端 Delete 保 0/0 |
| MD11 / MD12 | 两类图片 | 0 | 0 | 36 | 0 | 0 | 每类 18 个普通文本位均不可达。图片地址、alt 与真实合成文件走资源入口 |
| MD13 | 原样 HTML | 4 | 32 | 0 | 0 | 0 | 两种块边界动作和内部修改分列，cross 另 9 个保护 |
| MD14 | 行内、块、同排公式和邻项 | 0 | 0 | 72 | 0 | 0 | 普通位置无法定位，另经公式草稿、确认与复制 |
| MD15 | Mermaid | 18 | 0 | 0 | 0 | 0 | 检查代码编辑与退出，不证图形渲染 |
| MD16 | 脚注、未知容器、元数据 | 20 | 16 | 18 | 0 | 0 | 容器原样、元数据普通定位不可达，脚注另验定义与跳转 |
| X01–05 | 跨标记、引文嵌套、HTML、实体、字素 | 82 | 8 | 0 | 0 | 0 | X02 两种换行及跨项替换分别取证，X03 跨原样边界 |
| Q01–06 | 提示块、Wiki、附件、标题、装饰、锚 | 146 | 16 | 0 | 0 | 0 | Q05 混合标签内编辑拒绝，其余写入只证实际种子 |
| 合计 | 1,224 | 966 | 122 | 128 | 4 | 4 | 普通调查不含以下专项 |

末态不同的 966 条中，752 符合字面期望、196 由编辑历史和重开核验、18 与字面拼接不同。后者连同 qa-literal 中 14 条合为原 32 条，详见报告中“原盘面差异”的逐笔原文、实得与原因。另有 h2 两条初稿无换行时写入 CRLF，单列。MD10 配对标签删除是表格单元格 0/0 纯文本事务。1/1 是跨段粘贴开放的两端，不适用配对 HTML 检查。完整块、空白缝和完整投影、原样保护另验。配对 HTML 的正负控见 `tag_pair`、`opening_tag`、`complete_pair` 及 `standalone_br`。不将模板保护推及所有 HTML。

## 29 个优先场景

各行省略 P0- 前缀。`qa-literal` 是 17 份文本替换对照，不能代替原动作。`parity-input` 有真实分步键命令，`priority` 复用原稿定位。`named` 和 `tables` 是真实组件或命令路径，用相邻场景时不宣称原样全流程。

| 原 ID | 可复查入口及边界 |
|---|---|
| FENCE-LIVE-BACKSPACE、FENCE-KEYS、FENCE-EMPTY-BACKSPACE、FENCE-EMPTY-ENTER、FENCE-TILDE-CASE | parity-input，逐键建围栏、退回或输入，含另存阶段 |
| FENCE-MULTILINE-BACKSPACE | priority，回车、两退格、q，核每步节点类型 |
| UL-PREFIX-BACKSPACE、UL-EMPTY-BACKSPACE、UL-LIVE-BACKSPACE | parity-input 的 UL-TYPED、UL-EMPTY、UL-LIVE，各自核录入和预存后历史 |
| OL-DOT-SPACE、OL-DOT-SPACE-MID | parity-input，序号与中段各自输入 |
| EMPTY-PARAGRAPH-CONTROL、CROSS-LINK-BACKSPACE、LITERAL-URL-SPACE、OL-ADJACENT-SPACE | priority，真实按键命令、反选、URL 后空格、相邻有序项 |
| MODE-SILENT | ordinary_mode_switch_is_silent、syntax_matrix_100_real_modegate 两种历史，各 100 次组件切换 |
| BITMAP-ASSET、BITMAP-NO-CLOBBER、BITMAP-CREATE-FAILURE、BITMAP-UNTITLED | mounted_qa_shared_seed、mounted_qa_preexisting，合成位图、实际相邻文件、路径失败与未命名稿。无系统剪贴板 |
| SLASH-NO-MATCH | priority，空结果、回车、后续文字。用 ChangeText 送大写而非实体 Shift |
| INPUT-CJK-SPACING | priority，配置开关两臂只测新录入。未点击真实设置控件 |
| SLASH-TABLE-DEFAULT、SLASH-TABLE-SIZE | priority 仅分发请求后由助手插入 3×2。tables 独验 Shell 真实 Enter 3×3 和 Right 先拒 0 再 2×4，消费触发词和插表分两笔。此处未逐验 10、空值、小数、初焦、取消重开 |
| MARKUP-NEIGHBORS | qa-literal 原稿单改，另有 footnote-reference、资源和公式组件。无屏幕邻项证据 |
| FOOTNOTE-LITERAL、CALLOUT-LITERAL | priority 逐字录入，定义与已存在提示块另测。缺定义的字面量、即时模型和重新导入须分开 |
| DOC-BOUNDARY-SELECTION | priority，折叠、正反选各 Home/End，两行尾共 12 个独立初态，检查实际终点、原字及零历史 |
| WIKI-LOCAL-DESTINATION | reported_wiki_alias、mounted_alias_edits、mounted_ctrl_release，独立目录、现有目标与过期请求。无外部应用访问 |

## 原 20 个专项动作

只认对应测试实际断言。structural 另收现存 32 名，包括标题样式、原样块删除、表格键权、实体与图片选择、链接真目标、查找替换、跨视图历史和长稿滚位。组件名在增量清单和 names.txt 中可按下列片段定位。通用 pointer-edit 每种语法的命中框未重放。真实挂载指针路径另有 pointer_contract 的段落拖选及编辑、click_shift_and_drag 的行列选区、alt_click、多组 Wiki 标签与脚注的目标命中。

| 专项 | 对应动作和缺口 |
|---|---|
| hard-break-command | commands 两条 Ctrl+Enter 段落及双行尾 |
| heading-level-change | heading_level_change_preserves、all_headings_toggle_back 和 block_styles 的 H1–6、Setext、ATX 转换，未逐份重放四级菜单 |
| format-selection | mixed_selection_first_sets_all、real_rich_ctrl_b、跨标记选区，未逐个点击字形 |
| list-indent | 85-exact、list_indent、quiet_task_indent 及组合命令 |
| task-check | task_checkbox_changes_only_marker、syntax_matrix_task_checkbox，非每个像素点击 |
| select-structural-delete | divider-history、block_menu、raw_block_delete 的首中尾、单块、局部拒绝与配对原子负控，未对每个原样对象授权删除 |
| attribute-cancel-and-edit | resource_draft_cancel、resource_link_dialog、resource_image_dialog |
| code-exit-and-key-context | commands 五份代码 Tab→Shift+Tab→Ctrl+Enter，未闭合明确拒绝退出 |
| fence-language | fence_language，保围栏和邻文；无围栏的缩进代码无语言头 |
| table-row | table_rows_columns_and_headers、table_group_move、table_navigation_tests 的末项 Tab 与回车同列 |
| table-column-and-header | 同上和 forward_and_reverse_rectangle，对齐与批量偏移 |
| explicit-source-edit | syntax_matrix_source_entry、source_definition_edit，未逐个对原样位置投 q |
| formula-object-edit | equation_draft、live_field_updates、editing_an_equation，非物理界面逐个输入 y+1 |
| footnote-jump-and-definition | primary_gesture_places、editing_a_later_definition、footnote-reference |
| reference-destination | resource_link、md08_selected_plain、mounted_alias_edits；不发起外部导航 |
| callout-title-and-body | existing_callout_title 和 existing_callout_body，保持符号、大小写和子项 |
| format-specific-control | callout、wiki、resource、HTML 拒绝分列，部分方言只验证原样 |
| block-navigation | outline_fold、move_command、physical_goto，非单独验证每个锚的实窗滚动 |
| markdown-slash-capability | slash_rows、tables，未比较外部 DocxXML 菜单 |
| payload-insertion | matrixPaste、pasted_images 和 Markdown 粘贴，未接触共享剪贴板 |

## 核心边界

A01 富纯切换。A02 写入范围与选区。A03 原样、未知结构和 BOM/行尾。A04 同文双视图和交错撤重。A05 组字提交、取消和虚拟滚动。A06 失效权限与无部分提交。A07 当前 owner、异步结果和跨组返回。A08 逐步全模型比较，含定义和混合操作。A09 大文计费和耗时、A10 依赖方向、A11 构建与真实环境由独立证据验证，不在本脚本内重复运行。A12 工作台邻控只计清单覆盖。#160 见 middle、five、h2 与 close_choices_and_durable_reopen，#85 见 85-exact、hierarchy-table、text-breaks，#154 见 multi_input 的正反选、多插入点、重叠、越界和原子拒绝。系统 IME、物理输入、Win32 焦点、冷重启与实际屏幕不由无窗挂载代签。
