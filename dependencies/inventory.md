# 0.7.4 依赖登记

本页按功能列出维护责任和复核点。精确版本、来源、许可和功能开关以同版 [resolved.json](resolved.json) 的 `packages` 为准。查 `名称@版本` 可见 `repository`、`license` 和 `source`，`used_by` 给出逐条声明约束及平台。工作区五个包见[根清单](../Cargo.toml)，均为本地 Apache-2.0 代码。下表中的外部 Rust 直依赖除明列的 Git 和本地源外均来自 crates.io，工作区成员使用 `=` 锁定下列版本。普通依赖在 Windows 生产构建中可达。构建工具、纯测试及候选另列。发行包的实际文件和授权文本以打包输出复核。

<a id="app"></a>
## 工作台与 Windows

[texzi-app](../crates/texzi-app/Cargo.toml) 同时声明 GUI 与 CLI。基础编辑依赖 `texzi-markdown`、`texzi-document` 和 `texzi-search` 0.0.1。表中标 Windows 的声明仅适用于 `cfg(windows)`。

| 直接依赖及锁定版本 | 入口和用途 | 升级时检查 |
|---|---|---|
| log 0.4.29 | 日志门面 | 日志级别、原生失败路径 |
| imara-diff 0.2.0 | `app_shell/compare_docs/model.rs`、`rich_projection.rs` 的差异计算 | 相同文本、行尾、局部补丁边界 |
| toml_edit 0.22.27、roxmltree 0.21.2 | `text_transforms/formatter.rs` 的格式化，XML 还用于 SVG、图标及 MSIX 元数据 | 注释、编码、命名空间和外部资源拒绝 |
| serde_json 1.0.154、serde 1.0.229（Windows，derive、rc） | 设置、会话及消息序列化 | 旧记录缺字段、读取失败、恢复草稿 |
| unicode-segmentation 1.13.3 | 光标与选区的字素边界 | 组合字、ZWJ、非 BMP 和 CRLF |
| icu_normalizer 2.4.0（compiled_data） | `text_transforms/compose.rs` 的 Unicode 规范化 | 组合字、兼容字符及内置数据的 Unicode 版本 |
| globset 0.4.21（Windows） | `quick_open/discovery.rs` 的路径过滤 | 目录、大小写、排除规则 |
| unicode-properties 0.1.5、unicode-script 0.5.9（Windows） | 字符分类、标签与字数统计 | 混合脚本、标点及空白 |
| proc-macro2 1.0.107、syn 2.0.119（Windows） | 应用普通声明启用 span-locations、full、parsing、visit。未找到应用直接调用，保留待核 | 单独验证移除及特性合并。构建图另有 syn 3.0.10 |
| tokio 1.54.1（Windows） | 同步通道用 sync，开发依赖另开 rt | 异步完成、取消和退出 |
| windows 0.62.2、windows-sys 0.61.2（Windows） | WinRT、COM、DWrite、原生控件、辅助功能、文件和包身份。跨窗口移签使用命名管道，任务栏使用 Shell 属性和结构化存储 | SDK 能力、窗口焦点、无包身份和系统降级 |
| url 2.5.8、ureq 3.5.2（Windows） | URL 解析、网络请求与更新下载 | 本地路径、协议限制、超时、代理与证书链 |
| semver 1.0.28、sha2 0.10.9、zip 9.6.0（Windows） | 版本、摘要及压缩包处理。zip 只声明 deflate | 版本排序、篡改拒绝、解包范围和失败恢复 |

图表、图片、Markdown 解析与 Quiet.md 见[编辑与图表](#editing)。平台框架及下列关键传递包按同一提交联动维护。

### NSH 与传递组件

[longbridge/nsh 0.7.1](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6) 固定 `f78eace7af23a9c1c72605c7ee46204f57f3e8e6`。根 Git 补丁表将三个包统一解析到仓内。各自的 `UPSTREAM-MANIFEST.json` 保存未经 Texzi 改动的原件身份，`TEXZI-PATCH.md` 说明本地差异。复核时检查版本、许可证、原文件与补丁内容。

| 0.7.1 包及来源 | 生产用途 | 核对点 |
|---|---|---|
| [nsh-base](../vendor/nsh-base/TEXZI-PATCH.md) 直接 path，Apache-2.0 AND MIT | editor、highlight、rich-editor | 原文与富文的选择和撤销、输入法、闪写接收者身份 |
| [nsh-core](../vendor/nsh-core/TEXZI-PATCH.md) Git 声明、本地覆盖，Apache-2.0 | animation、loader、svg | 统一 SVG 解码链、混合模式和字体 |
| [nsh-platform-windows](../vendor/nsh-platform-windows/TEXZI-PATCH.md) Git 声明、本地覆盖，Apache-2.0 | editor、rich-editor、net、svg | DPI、窗口生命周期、焦点、文本绘制与 UIA |
| nsh-updater 直接 Git，Apache-2.0 | 应用更新协议 | 公钥、清单和签名材料随发布流程核对 |
| nsh-engine、nsh-macros 传递 Git，Apache-2.0 | 引擎 net，宏只在构建时运行 | 同修订取源码与根许可，检查生成绑定 |

- [富文编辑器](../vendor/nsh-base/src/rich_editor/mod.rs)移植了 ProseMirror 与 Tiptap 的部分模型、事务、命令、表格与输入规则。二者的 MIT 文本及许可文件 blob 见[来源清单](../docs/t05/LICENSE-SOURCES.json)，对应的原始代码修订上游未标明。运行时使用 NSH 的 Rust 实现。
- 排版、语言与字体依赖 taffy 0.16.0、rust-i18n 4.2.4 系列及 wuff 0.2.10。上游缺失的许可文本按[补充来源](../docs/tx00/licenses/SOURCES.md)维护。历史记录中的组件未必属于当前生产树。
- 高亮依赖 syntect 5.3.0、two-face 0.4.5、onig 6.5.3 和 onig_sys 69.9.3。连同 [bat 及语法声明](../vendor/nsh-base/NOTICE-two-face-syntaxes.md)、two-face README 和 Oniguruma COPYING 一起复核。涉及原生编译，验证长行与不识别语言。
- 网络依赖中跟踪 rustls 0.23.46、ring 0.17.14、webpki-roots 1.0.12，检查锁、原生库、信任根与更新拒绝路径。变更前用 `--explain` 确认受影响的调用方。

<a id="editing"></a>
## 编辑与图表

[texzi-markdown](../crates/texzi-markdown/Cargo.toml) 使用 ropey 1.6.1（关闭默认特性）、markdown 1.0.0、roxmltree 0.21.2 和 limu 0.2.2。应用还直接依赖 markdown、quiet_core、roxmltree 和 Windows 的 image。

| 组件 | 采用范围及来源 | 变更必须核对 |
|---|---|---|
| markdown 1.0.0 | [markdown-rs](https://github.com/wooorm/markdown-rs) 发布包的[本地补丁](../vendor/markdown/TEXZI-PATCH.md)，MIT。根 `patch.crates-io` 统一替换 | 源位置与编辑映射、#256 的空子项仅按选项启用、默认 GFM 与 Setext 邻例 |
| quiet_core → fdl_core 0.2.1 | [Quiet.md 固定修订](https://github.com/s1dashu/quiet-md/tree/a3a866c4aa0c1e43437369b64827ec8c6ae1c52e/crates/core) 的[仓内子集](../vendor/quiet-core/NOTICE)，MIT。[清单](../vendor/quiet-core/Cargo.toml) 记录别名对应的原包 | [输入](../crates/texzi-app/src/rich_owner/quiet_edit.rs)、[粘贴](../crates/texzi-app/src/rich_owner/quiet_clipboard.rs)、[标记](../crates/texzi-app/src/rich_commands/marks.rs)、[Wiki 目标](../crates/texzi-app/src/markdown_wiki.rs) 都仍有调用。HTML 路径含 html5ever 0.27.0 与 markup5ever_rcdom 0.3.0，XML 用 quick-xml 0.37.5。核嵌套、原样块、整笔写回和历史 |
| limu、limu-scene 0.2.2 | [firede/limu-rs](https://github.com/firede/limu-rs/tree/62dec0109df66aa43c5c6ff23c31d83bb3fa8166) 同一 Git 修订、MIT。前者直接引入，后者经前者。正式预览启用 flowchart、sequence、mindmap、gantt、class、state、pie、journey、c4。可选 `texzi-markdown/mermaid-offline` 提供后六类的[计数报告](../crates/texzi-markdown/src/mermaid/offline.rs)，不改变准入范围 | [围栏识别、诊断、修订及静态 SVG](../crates/texzi-markdown/src/mermaid.rs)。版本或目录变化需同步修改[打包时的许可核对](../scripts/package-licenses.ps1) |
| resvg、usvg 0.49.0 | nsh-core 本地补丁固定 resvg，传递到 usvg。[应用静态入口](../crates/texzi-app/src/static_svg.rs) 先验证，再在后台栅格化 | 复核 text、system-fonts、memmap-fonts、raster-images 和 `PlusLighter` 合成，验证中文标签、图层与尺寸上限、主动内容和外部引用拒绝 |
| tiny-skia 0.12.0、fontdb 0.24.0、harfrust 0.12.0、skrifa 0.44.0 | 渲染链中的绘制、字体发现、整形与字形读取 | 系统字体可用性、中英混排、多倍率像素与回退 |
| image 0.25.10 | 应用关闭默认特性，主动选择 PNG 和 JPEG。Windows 树合并后含 gif、jpeg、png、webp，JPEG 到 zune-jpeg 0.5.15 | 按查看器允许的格式测试，检查解码限额和损坏输入。图中启用特性不等于所有入口开放该格式 |

[富文插件注册](../crates/texzi-app/src/rich_owner.rs) 使用仓内 Rust 和 NSH 的同一编辑状态。内建插件包含链接、键位、斜杠及反引号、公式、多选区、脚注、Wiki、标签、Quiet 输入和粘贴、语法高亮与外部历史桥。升级时核注册顺序、事件归属以及单次撤销。这里没有独立下载的用户插件版本。Quiet 的 GPUI 窗口、存储、同步客户端未引入，移除核心调用仍待单项迁移。

<a id="text"></a>
## 文档和搜索

| 模块和声明 | 直接依赖 | 用途与复核 |
|---|---|---|
| [texzi-document](../crates/texzi-document/Cargo.toml) | encoding_rs 0.8.44、memchr 2.8.3、memmap2 0.9.12、ropey 1.6.1、same-file 1.0.6、unicode-segmentation 1.13.3 | 解码、扫描、映射、正文存储、文件身份和位置。复核 BOM、混合行尾、分页、字素与原地保存 |
| 同包 Windows 与开发入口 | getrandom 0.3.4、windows-sys 0.61.2。serde_json 1.0.154 仅在本包 probe 特性启用 | 临时文件及系统文件 API。`document-probe` 为按需验证程序 |
| [texzi-search](../crates/texzi-search/Cargo.toml) | memchr 2.8.3、pcre2-sys 0.2.10、regex-syntax 0.8.11、ropey 1.6.1、serde 1.0.229、serde_json 1.0.154、texzi-word 0.0.1、unicode-segmentation 1.13.3 | 匹配、范围、字词与工作进程消息。验证 Unicode、反向查找、限时、取消及错误隔离 |
| 同包 Windows 与测试 | windows-sys 0.61.2 管理进程和 Job。tempfile 3.27.0 仅开发依赖，带入 fastrand 2.5.0 | 测试目录隔离、超时后子进程退出 |
| [texzi-word](../crates/texzi-word/Cargo.toml) | regex-syntax 0.8.11 | std 与 unicode-gencat，搜索另开 unicode-case。核词边界和大小写 |

[Cargo 配置](../.cargo/config.toml) 强制 `PCRE2_SYS_STATIC=1`。pcre2-sys 附带 [PCRE2 10.46](../crates/texzi-search/PCRE2-LICENCE.md)（Unicode 16.0.0，BSD-3-Clause WITH PCRE2-exception）和 [SLJIT](../crates/texzi-search/SLJIT-LICENSE)（`e51eabbfb8eabc6526f56e4e88b29fb10d1ee048`，BSD-2-Clause）。核对原生源、实际编译选项和 SBOM，不能从封装版本推断底层版本。

<a id="assets"></a>
## 数据与资源

| 名称与来源 | 使用与分发 | 身份及复核 |
|---|---|---|
| [Origami Icon](../crates/texzi-app/assets/origami-icons/README.md) | Windows 内建图标，MIT | 保留原批次 `50e3bf0` 和后续 `4327162e94d995c12ae09b992193f1c7a65dc408` 的适用范围。按[导入脚本](../scripts/import-origami-icons.mjs)检查 Git、许可、线型、动效及映射 |
| [Satin Z 1.0](../crates/texzi-app/assets/README.md)、主题与徽标 | 应用 ICO、origami-tokens.json、v050-palettes.json、主题 RGBA 内建 | 交付图源及 ICO 摘要见资源说明。项目设计素材，独立再分发授权待核。图标和主题数据摘要见 `inputs` |
| [Emoji Mart v5](../vendor/quiet-core/LICENSE-Emoji-Mart) | Quiet 输入、HTML 粘贴与表情检索共用 `vendor/quiet-core/src/emoji.tsv` | MIT，许可 blob `a82512e9801fc52264be325de678c6cf692a6abc` 见 NOTICE。[只读数据声明](../vendor/quiet-core/TEXZI-PATCH.md)与表内容分开跟踪，核名字、标识符和顺序 |
| [KaTeX 字体](../vendor/nsh-base/fonts/katex.LICENSE.txt) | 仓内 zstd 字体包，许可随分发材料携带 | SIL OFL 1.1，包摘要见 `inputs`。实际嵌入另查字体加载路径 |
| [emojibase-data 与 CLDR](../vendor/nsh-base/src/emoji_picker/emoji.LICENSE.txt) | NSH 资源留在源码，应用未开 emoji-picker | MIT 与 Unicode 许可，和 Quiet 的 Emoji Mart 数据分开 |
| [marked 17.0.5](../docs/design-v1/tools/vendor/marked-LICENSE.md) | [设计文档工具](../docs/design-v1/tools/vendor/marked.mjs)专用，MIT | 复核同步源码和许可。未进入 Windows Rust 生产图 |

<a id="tools"></a>
## 构建与分发

| 工具或 SDK | 输入与职责 | 核对方式 |
|---|---|---|
| [Rust](https://www.rust-lang.org/) 1.97.0、Cargo、rustfmt | [工具链](../rust-toolchain.toml)，Edition 2024，resolver 3。cc 1.11.2 等构建依赖编译原生源 | 复核 MSVC x64 目标、静态 CRT 和打包的 Rust 许可目录 |
| [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/)、[Windows SDK](https://developer.microsoft.com/windows/downloads/windows-sdk/) | [选择工具链](../scripts/select-linker.ps1)，C++ x64、链接器与资源。DirectWrite、D2D、Win32 来自 Windows 系统 | 版本由运行机提供，以 CI 的 MSVC、SDK、镜像和构建身份为准。按微软工具条款使用，运行机 API 不随包复制 |
| [Git](https://git-scm.com/)、[GitHub CLI](https://cli.github.com/)、[PowerShell 7](https://github.com/PowerShell/PowerShell)、[Python](https://www.python.org/) | 检出、CI、[发布准备](../scripts/draft-windows-release.ps1)、包验证和本页工具。清单脚本需要 Python 3.11+ | 维护工具，原工具许可分别为 GPL-2.0、MIT、MIT、PSF。实际补丁版随环境，发布前记录 |
| [GitHub Actions](../.github/workflows) | windows-2022 执行 windows-ci、windows-release、tx00。仅使用 [checkout](https://github.com/actions/checkout) 与 [upload-artifact](https://github.com/actions/upload-artifact)，MIT | `workflows` 记录每个文件中的实际 action 提交。镜像和托管服务另按平台条款 |
| [Inno Setup 6](https://jrsoftware.org/isinfo.php) | [安装包](../scripts/package-windows-installer.ps1)用 ISCC 和 [安装脚本](../scripts/windows-installer.iss)，安装器含其运行组件 | 以日志里的具体版本、SHA-256 和该版分发条款复查。单独验证安装、升级和卸载 |
| [MakeAppx 与 SignTool](../scripts/package-windows-msix.ps1) | MSIX 路线使用 Windows SDK 打包及验签 | 与便携 ZIP、按用户安装包分开验证。私钥和本机身份不写入清单 |
| [Node.js](https://nodejs.org/)、[Pillow](https://python-pillow.org/) | 图标导入与历史素材转换。Node 20+，Satin Z 导出用 Pillow 13.0.0 | 仅工具，分别沿用 Node 的 MIT 及随附许可、Pillow 的 HPND 许可。更新后核导出字节和像素 |

[打包许可逻辑](../scripts/package-licenses.ps1) 按实际元数据复制本地和上游许可，另处理 limu 工作区根许可、NSH 根许可、PCRE2、SLJIT、字体、语法和 mac 0.1.1 的历史许可。使用 [history.md](history.md) 对照变更后，再用实际包内 SBOM 核对分发材料。
