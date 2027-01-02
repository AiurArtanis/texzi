# 依赖复核记录

按 Texzi 版本倒序。每条记录保留日期、变更前后身份、选择原因、影响面、核验和回退。每次筹备版本先按[复核流程](README.md)检查上游，再决定是否改锁。

## 0.8.0 开发 · 2026-12-30

- [#149](https://github.com/AiurArtanis/texzi/issues/149)、[#330](https://github.com/AiurArtanis/texzi/issues/330) 仍用 NSH 0.7.1 的同一修订，锁文件和包版本不变。本地补丁新增输入守卫、复制 HTML 钩子、直接导入已解析的 Markdown，以及光标处原文标记的绘制，登记在 [NSH 补丁说明](../vendor/nsh-base/TEXZI-PATCH.md)。守卫未注册时，富文本视图的行为与此前相同。升级 NSH 时按补丁说明逐项核对。回退时一并撤回 `rich_owner/live.rs`、`structure.rs`、`paste.rs` 的接线。
- [#338](https://github.com/AiurArtanis/texzi/issues/338) 同一 NSH 补丁让 Markdown 源码标题带上 1–6 级，颜色取 `editor-syntax-heading-{级}`，主题未给时沿用关键字色。七个井号、缺空格、转义井号和代码不算标题。锁文件不变。回退时撤回 `syntax.rs`、`markdown_headings.rs` 与 `origami.rs` 的对应改动。
- [#318](https://github.com/AiurArtanis/texzi/issues/318) markdown 1.0.0 的本地补丁修正八处容器状态，其中两处会让解析器直接崩溃（列表项里未闭合的围栏后接另一种列表；连续两个下划线标题）。其余六处让列表和引用里外的段落、表格、分隔线与缩进代码按 CommonMark 归属。版本和锁文件不变，逐条登记在[补丁说明](../vendor/markdown/TEXZI-PATCH.md)，用例在 `crates/texzi-markdown/tests/containers.rs`。回退时撤回这六个文件即可。
- [#250](https://github.com/AiurArtanis/texzi/issues/250) 移除 `vendor/quiet-core`（fdl_core 0.2.1）及 `quiet_core` 别名。随之离开锁文件的有 anyhow 1.0.104、quick-xml 0.37.5 和 web-time 1.1.0。html5ever 0.27.0 与 markup5ever_rcdom 0.3.0 版本不变，改由 `texzi-markdown` 直接使用。
  - 键入、标记、列表、块移动、Wiki 目标、中西文间距、脚注名与公式边界的规则在 [`texzi-markdown`](../crates/texzi-markdown/src/lib.rs) 重写，剪贴板 HTML 由 [`html.rs`](../crates/texzi-markdown/src/html.rs) 读取并写成 Markdown。应用层只保留剪贴板、输入法、焦点和视图事件。
  - 斜杠菜单的检索词仍取自 Quiet.md 0.2.1，MIT 文本移到[补充许可](../docs/tx00/licenses/SOURCES.md)并随包分发。表情表与 Emoji Mart 许可不再需要，提示块的表情改按 Unicode 属性判断。
  - 核验：`cargo tree --locked -p texzi-app --target x86_64-pc-windows-msvc -e normal` 与 `cargo tree --locked -p texzi-markdown -e normal` 均无 `fdl_core`，再跑应用与核心的全部用例。
  - 回退：还原本条对应的提交即可取回目录、清单与调用。源码在移除前的[最后一个修订](https://github.com/AiurArtanis/texzi/blob/f86f3c4f4424605f0b4b6c658f1adab6429cbac8/vendor/quiet-core/NOTICE)仍可查阅。

## 0.7.5 开发 · 2026-12-29

- [#316](https://github.com/AiurArtanis/texzi/issues/316) 沿用 0.7.4 的 limu、limu-scene 0.2.2，修订 `62dec0109df66aa43c5c6ff23c31d83bb3fa8166`。可选 `mermaid-offline` 为六类图增加解析、布局预算与静态 SVG 校验，正式预览仍限流程、时序和思维导图。锁文件和生产依赖图不变。
- 分别执行 `cargo test --locked -p texzi-markdown` 和同命令加 `--all-features`，再执行 `python dependencies/generate.py --check`。仅需停止离线检查时省去该特性。源码回退时一并撤回可选特性、离线入口及其用例，重算清单，可保留独立的语句预算修正。

- 第二批按 [#317](https://github.com/AiurArtanis/texzi/issues/317) 的 A、B 组决定，将上述六类加入正式预览。仍使用同一 limu 修订，未开启其默认特性。可选特性仅增加离线报告，生产和报告共用预算和静态检查。两种构建均按上节命令验证。回退第二批时还原首批的 Cargo 特性、源码及清单，同步还原查看器的九类适配。

- [#344](https://github.com/AiurArtanis/texzi/issues/344) 补登记正式版 `v050-palettes.json` 的 SHA-256，从 `58ad21fa09d421b819deb56ef5176c61ca791b916c3caae1889e2a60487ca4bd` 更新为 `6f1912d551f65b8173062bbc78e244508188f1a515a4ccdfe0145a2412f4dcd7`。保留 #267 五套明暗主题的 H6 端色，H1–H5 和兼容 H7 不变。离线执行 `--write` 仅变更这一项，再用 `--check` 核验两次。仅回退登记会恢复摘要失配，色板如需回退应另行核准并重新生成清单。

## 0.7.4 · 2026-12-27

- 从 0.7.3 的 `abc8f8bb` 到 `bba2537a`，仅工作区应用包更新版本。Windows 仍用 windows-sys 0.61.2 和 windows 0.62.2，前者为移签启用 Win32_System_Pipes，后者为跳转列表声明 Shell_Common、Shell_PropertiesSystem 和 Com_StructuredStorage。复核目标窗口身份、旧窗口退出、系统策略和已移除项目。
- [Quiet 表情数据](https://github.com/AiurArtanis/texzi/blob/f86f3c4f4424605f0b4b6c658f1adab6429cbac8/vendor/quiet-core/TEXZI-PATCH.md)改用共享静态引用，TSV、许可与上游修订不变。Windows 平台补丁同步登记跨窗移签入口。回退任一功能时还原相应清单特性及补丁说明，再复查实际依赖图。
- 按锁生成和复查，374 包中普通 255、构建 50、测试 2、其他 67，与上一版相同。打包时仍须另核许可与资源。

## 0.7.3 · 2026-12-26

[PR #281](https://github.com/AiurArtanis/texzi/pull/281) 开发期输入 `ee9aaee8e9f6b8900107dc8566e6303596e6917c`。对照为 0.7.2-build2 的 `1e60c10cf960a0ffad6015d28cf55f4d1b61e320`。以下均说明本次盘点范围，发布验收另看正式 CI。

| 事项与选择 | 变化及影响 | 验证和回退 |
|---|---|---|
| [#217](https://github.com/AiurArtanis/texzi/issues/217) 离线图表 | 原图未含 limu。引入 [limu-rs](https://github.com/firede/limu-rs/tree/62dec0109df66aa43c5c6ff23c31d83bb3fa8166) 的 limu、limu-scene 0.2.2，只开三图种。Markdown 层新增直接使用已锁的 roxmltree 0.21.2 | 核围栏、布局失败、修订归属和静态 SVG 输入边界。升级须复核 Git 修订和根 MIT 文本摘要。撤回时一起撤预览调用、Markdown 入口、声明及打包许可规则 |
| [#217](https://github.com/AiurArtanis/texzi/issues/217) 中文标签与图片 | 上游 nsh-core 0.7.1 的 0.48.1 约束不能选到所需的 0.49。改用同一 NSH 修订的本地 core，resvg 和 usvg 均由 0.48.1 升为 0.49.0。image 0.25.10 从传递使用改为也由应用直连，Windows 合并特性新增 jpeg | 核单一渲染链、中文多倍率、静态安全限制、图片和原有图标。回退时连同查看器引用、Git 覆盖、`PlusLighter` 适配和对应锁一起退回，避免双版本 |
| [#256](https://github.com/AiurArtanis/texzi/issues/256)、[#265](https://github.com/AiurArtanis/texzi/issues/265) 列表 | markdown 1.0.0 版本未变，新增显式选项。原通用 GFM 预设不变 | 按[补丁条件](../vendor/markdown/TEXZI-PATCH.md)核空子项、已有兄弟、标题、原文和历史。回退解析选项与调用方须同步 |
| [#266](https://github.com/AiurArtanis/texzi/issues/266) 行内代码 | Windows 适配器仍是 NSH 0.7.1。[补丁](../vendor/nsh-platform-windows/TEXZI-PATCH.md)和应用同步维护 | 复核明暗主题、连续及折行背景。回退本地绘制和应用注册时保留既有其他补丁 |
| 闪写热键与首显 | 同一 Windows 适配器新增焦点与原接收者检查，诊断按需启用 | 在同一版本的两次集成之间，清单只检出该补丁说明摘要变化。核原窗口身份、首次聚焦与拒绝路径。回退同步撤销应用接线和相应平台差异 |
| [#248](https://github.com/AiurArtanis/texzi/issues/248) 框架 | 保留 [NSH 0.7.1](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6)。[0.10.1](https://github.com/longbridge/nsh/tree/v0.10.1) 仅为单独评估的候选，跨版本生命周期、输入、渲染和三份本地补丁都需复验 | 对照 `--explain nsh-core` 与 `--explain nsh-updater`。升级须同批迁移 Git 与本地包，确认上游 SVG 能力后再撤 core 补丁。回退保留本版整套修订 |
| [#250](https://github.com/AiurArtanis/texzi/issues/250) Quiet.md | 保留 [fdl_core 0.2.1](https://github.com/AiurArtanis/texzi/blob/f86f3c4f4424605f0b4b6c658f1adab6429cbac8/vendor/quiet-core/NOTICE) 及 quiet_core 别名。GPUI、同步和存储未接入。输入、粘贴、格式与 Wiki 仍依赖此核心，暂未移除 | 先按[真实入口](inventory.md#editing)逐项验收替代方案，复核保真与撤销后再删依赖。回退到相同调用和本地修订，保留数据许可 |
| [#251](https://github.com/AiurArtanis/texzi/issues/251) 建立基线 | 新增模块索引、按目标的反查图和版本检查 | 清单变动可单独撤销。若依赖本身回退，用回退后的输入重新生成并复核，避免覆盖无关的升级 |

### 可复核证据

- [核心图表测试](../crates/texzi-markdown/src/mermaid/tests.rs)覆盖三图种、原文位置、修订归属、超限与主动内容拒绝。[应用测试](../crates/texzi-app/src/static_svg.rs)覆盖真实中文标签及静态图片。专项 GNU 自测中 Markdown 包 42 项、静态渲染 2 项通过。Windows 可用 `cargo test --locked -p texzi-markdown mermaid::` 和 `cargo test --locked -p texzi-app --bin texzi-app static_svg::` 定向复核。另核许可证、查看器实窗和 MSVC 原包。
- 在两个独立的 0.7.3 干净源目录生成相同的 `resolved.json`。同一脚本解析原版及本次输入，`Cargo.lock` 均未改写。将旧清单留在新版输入目录执行 `--check` 得到退出码 1，报告新增 limu 两包、旧 resvg/usvg 消失、新版本出现及 nsh-core 来源变化。按 `--write` 再 `--check` 通过。
- Windows MSVC 生产树中 `usvg@0.49.0 ← resvg@0.49.0 ← nsh-core@0.7.1 ← texzi-app@0.7.3` 单链可追。`roxmltree@0.20.0` 只在其余条件可达，`syn` 则须区分普通依赖 2.0.119 和构建依赖 3.0.10。传递依赖及此前未改版本的声明变化同样按图复查。

| 输入 | 全平台锁包 | Windows 普通 | 另计构建或宏 | 工作区仅测试 | 其余 |
|---|---:|---:|---:|---:|---:|
| 0.7.2-build2 | 372 | 253 | 50 | 2 | 67 |
| 0.7.3 | 374 | 255 | 50 | 2 | 67 |

计数包含工作区包。0.7.3 的 `cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc` 得 313 包，是[打包脚本](../scripts/package-windows.ps1)的输入口径。按应用的普通与构建边可达 305 包。不同统计口径须分别核对。
