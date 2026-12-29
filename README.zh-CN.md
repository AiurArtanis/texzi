<div align="center">

<img src="docs/readme/emblems/soft-ribbon.png" alt="Texzi 折纸玻璃徽标" width="88" height="88" />

<h1>Texzi</h1>

<p>
  🌐 <a href="./README.md">English</a> · <strong>简体中文</strong>
</p>

<p>
  <strong>基于 Rust + NSH 打造的 Windows 原生文本与 Markdown 工作台</strong><br/>
  <em>折纸玻璃 · 纸面庇护所（Origami Glass · Paper Sanctuary）</em> — 把色彩留在纸边，把玻璃留给浮层，阅读与编辑始终共用一张 100% 不透明的纸。
</p>

<p>
  <a href="https://github.com/AiurArtanis/texzi/releases/latest">
    <img src="https://img.shields.io/badge/Release-v0.7.4-5B50E6?style=flat-square" alt="最新正式版 v0.7.4" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%20x64-2552B8?style=flat-square" alt="平台 Windows x64" />
  <img src="https://img.shields.io/badge/Native-Rust%20%2B%20NSH-356B52?style=flat-square" alt="Rust + NSH 原生" />
  <img src="https://img.shields.io/badge/Palettes-5%C3%972%20Origami%20Glass-8F1D48?style=flat-square" alt="5×2 折纸玻璃配色" />
  <a href="./LICENSE">
    <img src="https://img.shields.io/badge/License-Apache--2.0-394B61?style=flat-square" alt="Apache-2.0 许可证" />
  </a>
</p>

<p>
  <a href="https://github.com/AiurArtanis/texzi/releases/latest"><strong>⬇ 下载 Windows x64 正式版（安装版 / 便携 ZIP）</strong></a> ·
  <a href="./CHANGELOG.md">版本记录</a> ·
  <a href="./docs/WINDOWS_RUN.md">Windows 使用说明</a>
</p>

<p>
  <a href="#-设计亮点">设计亮点</a> ·
  <a href="#-快速开始与下载">快速下载</a> ·
  <a href="#-折纸玻璃配色画廊">5×2 配色</a> ·
  <a href="#-核心能力视觉巡礼">核心功能</a> ·
  <a href="#-材质体系与无障碍回退">材质体系</a> ·
  <a href="#-从源码构建与文档索引">构建与文档</a>
</p>

<br/>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/zh-CN/hero-dark.png" />
  <img src="docs/readme/zh-CN/hero-light.png" alt="Texzi 折纸玻璃工作台 — 自动适配明暗模式封面图" width="100%" />
</picture>

<sub>折纸玻璃 · 柔光缎带（默认配色）— 随 GitHub 浅色 / 深色模式自动切换</sub>

</div>

<details>
<summary>🌓 <strong>展开同时对照浅色 / 深色首屏界面</strong></summary>

#### ☀️ 浅色模式 · Light
<img src="docs/readme/zh-CN/hero-light.png" alt="Texzi 折纸玻璃工作台 — 浅色模式" width="100%" />

#### 🌙 深色模式 · Dark
<img src="docs/readme/zh-CN/hero-dark.png" alt="Texzi 折纸玻璃工作台 — 深色模式" width="100%" />

</details>

---

## ✨ 设计亮点

| 核心支柱 | 说明 |
| :--- | :--- |
| **原生 Rust + NSH 轻快流畅** | 基于 Windows Direct2D / DirectWrite 与本机系统字体（界面、正文、等宽代码独立选字），零浏览器内核开销；常规完整编辑最高支持 256 MiB，分页编辑最高支持 **2 GiB** 大文件。 |
| **折纸玻璃 P0–P3 纸面庇护所** | 以连续 **132° Mica Alt 渐变外框（`P0`）** 托起 **100% 不透明 `10 DIP` 纸面（`P1`）**，仅在浮层（`P2`）克制使用局部玻璃；关闭系统透明或开启高对比度时，确定性回退为 `1.5 DIP` 实线与独立焦点环。 |
| **Markdown 富文本与源码零失真往返** | 通过 `Ctrl+E` 或右上双图标在富文本与源码间自由切换，或双栏分屏实时对照，共用一份撤销历史；内置 H1–H6 主题色相渐变标题、相对图片内链与离线 **Mermaid** 图表预览。 |
| **纯本地优先 · 零遥测零云端绑定** | 文稿、书签、个人/资料库模板与偏好设置全部保存在本机，无账号登录、无遥测上报、不自动外联（仅在用户主动开启检查更新或点击加载远程图片时发起请求）。 |

---

## 🚀 快速开始与下载

前往 **[GitHub Releases 最新正式版](https://github.com/AiurArtanis/texzi/releases/latest)** 获取 Windows x64 发行物：

- **Windows x64 安装版（`texzi-vX.Y.Z-win-x64-setup.exe`）**：仅安装至当前用户的 `%LOCALAPPDATA%\Programs\Texzi`，支持在「关于与更新」中按需检查正式版更新，并自动注册资源管理器文件夹右键入口（`在 Texzi 中打开`）。
- **免安装便携 ZIP（`texzi-*-win-x64.zip`）**：完整解压后直接双击 `texzi-app.exe` 运行；同目录内置 `texzi.exe` 命令行工具、`build-identity.txt` 与 `SHA256SUMS.txt`。

在 PowerShell 中对照发布页的 `SHA256SUMS.txt` 校验下载文件：

```powershell
# 核对下载的完整便携 ZIP 摘要（对照发布页外部 SHA256SUMS.txt）
Get-FileHash -LiteralPath .\texzi-*-win-x64.zip -Algorithm SHA256

# 核对解压后的双 EXE 摘要（对照压缩包内置 SHA256SUMS.txt）
Get-FileHash -LiteralPath .\texzi-app.exe, .\texzi.exe -Algorithm SHA256
```

<details>
<summary>📦 <strong>展开查看安装版、便携包与首次运行指引</strong></summary>

1. **安装版说明**：安装器目前暂未做 Authenticode 代码签名，Windows 可能给出提示；请保持系统防护开启并仅从 [Texzi 官方发布页](https://github.com/AiurArtanis/texzi/releases/latest) 获取。升级清单核验与卸载规则见 [Windows 安装与更新说明](docs/WINDOWS_INSTALLER.md)。
2. **便携版说明**：请将 `texzi-app.exe` 与 `texzi.exe` 保留在同一解压目录中；便携版仅提示新版本，由用户自主下载替换。完整操作见 [Windows 运行说明](docs/WINDOWS_RUN.md) 与 [便携测试说明](docs/PORTABLE_RUN.md)。
3. **资源管理器与任务栏集成**：可在「设置 → 窗口与标签」中管理当前用户的文件夹右键入口，或运行 `.\texzi.exe context-menu status|install|uninstall`；右键点击任务栏 Texzi 图标可快速新建窗口或新建闪写。

</details>

---

## 🎨 折纸玻璃配色画廊

Texzi 内置 **5 套统一轮廓配色 × 浅 / 深双模式（共 10 套主题）**，全部源自同一语义令牌真源（`v050-palettes.json`）。明暗模式（跟随系统 / 浅色 / 深色）与配色风格采用双键独立持久化，并自动联动窗内左上角折纸 Z 徽标与 **120° `z-ribbon`** 彩条：

| 徽标 | 配色名称 | ID | 风格气质 | 浅色纸面 / 强调色 | 深色纸面 / 强调色 |
| :---: | :--- | :--- | :--- | :--- | :--- |
| <img src="docs/readme/emblems/soft-ribbon.png" width="24" height="24" alt="柔光缎带" /> | **柔光缎带** · Soft Ribbon | `soft-ribbon` | 柔粉 × 薰衣草紫，明朗通透（默认） | `#FCFCFE` · `#5B50E6` | `#151923` · `#9B92FF` |
| <img src="docs/readme/emblems/indigo-sea.png" width="24" height="24" alt="靛蓝夜海" /> | **靛蓝夜海** · Indigo Sea | `indigo-sea` | 深海靛蓝 × 冰青微光，沉静专注 | `#F9FBFE` · `#2552B8` | `#0E1524` · `#74A9FF` |
| <img src="docs/readme/emblems/autumn-glow.png" width="24" height="24" alt="秋日暖照" /> | **秋日暖照** · Autumn Glow | `autumn-glow` | 暖杏纸面 × 苍翠苔绿，温润耐看 | `#FCFBF7` · `#356B52` | `#151815` · `#8CC9AC` |
| <img src="docs/readme/emblems/burgundy-amber.png" width="24" height="24" alt="酒红琥珀" /> | **酒红琥珀** · Burgundy Amber | `burgundy-amber` | 绛红 × 琥珀暖金，饱满醇厚 | `#FDFBFA` · `#8F1D48` | `#181216` · `#EC7D9E` |
| <img src="docs/readme/emblems/mist-white.png" width="24" height="24" alt="素白微岚" /> | **素白微岚** · Mist White | `mist-white` | 极简纯白 × 石板灰蓝，极致降噪 | `#FFFFFF` · `#394B61` | `#14161A` · `#B8CBE0` |

### ☀️ 浅色系列 · Light Collection（纵向五行同尺度对照）

<img src="docs/readme/zh-CN/palettes-light.png" alt="Texzi 5 套官方折纸玻璃配色 — 浅色系列纵向五行全景图" width="100%" />

### 🌙 深色系列 · Dark Collection（纵向五行同尺度对照）

<img src="docs/readme/zh-CN/palettes-dark.png" alt="Texzi 5 套官方折纸玻璃配色 — 深色系列纵向五行全景图" width="100%" />

---

## 🧩 核心能力视觉巡礼

### 1. Markdown 富文本 / 源码分屏 · 离线 Mermaid 与图片内链

使用 `Ctrl+E` 或编辑区右上角双图标在富文本与源码间自由切换，或在分屏中双栏对照编辑并共用撤销历史。富文本支持与 5 套主题联动的 H1–H6 色相渐变标题、克制低饱和行内代码、工作区文件与文内标题链接补全、相对路径本地图片随正文宽度预览，以及无需联网的 **Mermaid 图表预览**（流程图、时序图、思维导图，支持滚轮缩放、拖拽与全屏查看 — 详见 [Mermaid 图表示例](docs/MERMAID.md)）。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/zh-CN/showcase-markdown-dark.png" />
  <img src="docs/readme/zh-CN/showcase-markdown-light.png" alt="Texzi Markdown 源码与富文本分屏、离线 Mermaid 流程图与本地图片内链预览" width="100%" />
</picture>

### 2. 闪写（Blitz）光标原点回填 · 统一命令面板与写作模板

在 Texzi 正文或受支持的外部输入框放好光标，按 **`Ctrl+Win+B`** 呼出无干扰的 **闪写** 悬浮窗，起草完毕后按 **`Ctrl+Enter`** 精准回填到原光标处（Texzi 内支持 `Ctrl+Z` 一步撤销；通用外部回填支持单行，标准多行 Edit 与部分无页签 RichEdit50W 窗口可接收多行；结果未确认时保留草稿并阻止重复写入）。按 **`Ctrl+K`** 呼出统一命令面板，快速检索命令、文件、书签与 **本地写作模板**（内置会议纪要 / 周报 / 读书摘录，支持自建个人与资料库模板及 `{{date}}`、`{{date:zh}}`、`{{title}}`、`{{1:主题}}` 等最多 24 项占位符，纯文本预览零脚本）。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/zh-CN/showcase-blitz-palette-dark.png" />
  <img src="docs/readme/zh-CN/showcase-blitz-palette-light.png" alt="Texzi 闪写光标原点回填窗口与 Ctrl+K 统一命令面板及本地写作模板预览" width="100%" />
</picture>

### 3. 现代 / 书架双布局 · 主动文稿比较（Diff）与偏好迁移

支持 **现代**（顶部横排标签）与 **书架**（紧凑侧栏双卡显示完整真实扩展名与目录树）一键切换。内置只读 **双栏文稿比较（Diff）**，可与上次保存的磁盘版本、剪贴板快照、已打开标签或任意两个文件对照，直观标示空格（`·`）、制表符（`⇥`）、换行（`↵`）及字素级差异；外部改稿未冲突时静默刷新，有本地草稿冲突时默认安全聚焦「取消」。换机可通过 **个人偏好迁移** 导出 `.json`、预览差异与缺失字体、备份并应用或一键恢复上次备份。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/zh-CN/showcase-workspace-diff-dark.png" />
  <img src="docs/readme/zh-CN/showcase-workspace-diff-light.png" alt="Texzi 书架布局、双栏只读文稿比较 Diff 与个人偏好迁移预览" width="100%" />
</picture>

### 4. 大文件、行尾编码、双语设置与命令行 `texzi.exe`

- **大文件分页编辑（最高 2 GiB）**：20 MiB 起平滑预览，256 MiB / 200 万行以内支持完整编辑，超限或超大无损 UTF-8 / UTF-16 LE / UTF-16 BE 文本可启用**分页编辑**（默认每页 1,000 行，可设 1–10,000 行，最大 **2 GiB**；无法无损解码时提供只读预览）。详见 [大文件分页编辑说明](docs/WINDOWS_RUN.md#大文件分页编辑)。
- **行尾、编码与高效编辑**：状态栏一键切换 `LF` / `CRLF` 并按所选行尾保存；支持多光标（`Alt` 单击）、纯文本/代码矩形选区（中键拖动）、跨窗口拖放标签与脱离新窗口、文件夹搜索「仅匹配行」筛选与独立只读搜索结果标签。
- **双语界面与自定义快捷键**：在「设置 → 常用 → 界面语言」中即时切换 **简体中文 / English**；支持灵动版 / 线稿版 / 纯线性图标风格，以及「设置 → 快捷键」按命令或组合键搜索并自定义工作台键位。
- **PowerShell 命令行（`texzi.exe`）**：支持打开工作区、JSON 批量检索、精确定位 `path:line:column`、编码检测与无损行尾转换：

```powershell
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

# 打开工作区或在目录中检索并精准跳转到首个命中行列
.\texzi.exe open --workspace "D:\笔记"
$results = .\texzi.exe search "草稿" "D:\笔记" --json | ConvertFrom-Json
if ($LASTEXITCODE -eq 0 -and $results.complete) {
    $hit = $results.hits[0]
    .\texzi.exe --goto "$($hit.path):$($hit.line):$($hit.column)"
}

# 检查编码并将行尾转换为 LF（-o 输出新文件，保留原稿）
.\texzi.exe inspect "D:\笔记\旧稿.txt" --encoding gb18030 --json
.\texzi.exe eol lf "D:\笔记\旧稿.txt" --encoding gb18030 -o "D:\笔记\旧稿 LF.txt"
```

---

## 🪟 材质体系与无障碍回退

Texzi 严格遵循四层原生材质规范（`P0–P3`），在各种 Windows 系统视觉设置下保持清晰稳定的层次与焦点：

| 材质层级 | 覆盖区域 | 标准外观（Windows 11） | 回退与无障碍承诺 |
| :--- | :--- | :--- | :--- |
| **P0 · 外框** | 标题栏、44 DIP 活动栏、侧栏底板、26 DIP 状态栏 | DWM Mica Alt + 连续 **132° 三段式 `mica-wash` 渐变底染** | Win10 实色环境回退为 `shell-solid` + 清晰 `1 DIP` 细边；降低透明 / 高对比度使用 `1.5 DIP` 实线外框 |
| **P1 · 纸面** | 单栏或分屏文档编辑画布 | **100% 不透明**纯纸面、`10 DIP` 圆角、`1 DIP` 低噪点细边 | 任何模式下均保持 100% 不透明（正文底面绝不透底），保障打字零抖动与中文输入法候选题位稳定；高对比度强化为 `1.5 DIP` 实线 |
| **P2 · 局部玻璃** | 命令面板（`Ctrl+K`）、查找浮层、语言选择器、斜线菜单、通知卡片 | Direct2D 局部磨砂玻璃 + `1 DIP` `seam-strong` 亮边与柔和景深 | 关闭系统透明或高对比度时自动关闭模糊与玻璃投影，切换为实底 + **`1.5 DIP` 实线** + 独立 **`2 DIP` 焦点环** |
| **P3 · 模态确认** | 破坏性确认对话框（未保存草稿关闭、保存冲突覆盖） | 单帧静态模糊遮罩，严格限定于破坏性确认 | 实底弹窗 + 系统遮罩 + `1.5 DIP` 实线；点击遮罩外部绝不误关闭破坏性确认 |

> ♿ **动态与对比度承诺**：全部动效严格响应 Windows **减弱动态（Reduced Motion · `0 ms` 即时切换）**；状态栏坐标、命中计数与字节范围统一启用 `tabular-nums` 等宽数字防横向抖动；键盘 `2 DIP` 焦点环与选中背景始终保持视觉独立。

---

## 🛠️ 从源码构建与文档索引

在 **Windows x64** 安装 [Rustup](https://rustup.rs/)（工具链版本锁定于 `rust-toolchain.toml`）、**Visual Studio C++ Build Tools** 与 **Windows SDK**，在仓库根目录执行：

```powershell
cargo build -p texzi-app --release --locked --target x86_64-pc-windows-msvc
& .\target\x86_64-pc-windows-msvc\release\texzi-app.exe
```

### 仓库文档索引

| 文档 | 内容说明 |
| :--- | :--- |
| [CHANGELOG.md](./CHANGELOG.md) | 截至 `v0.7.4` 的完整版本更新记录 |
| [docs/WINDOWS_RUN.md](./docs/WINDOWS_RUN.md) | Windows 完整使用指南：闪写回填、写作模板、书签、大文件分页编辑、CLI 退出码、任务栏与右键菜单 |
| [docs/WINDOWS_INSTALLER.md](./docs/WINDOWS_INSTALLER.md) | 当前用户安装器目录结构、SHA-256 清单核验与应用内更新机制 |
| [docs/PORTABLE_RUN.md](./docs/PORTABLE_RUN.md) | 便携开发测试包校验、多光标、Markdown 富文本边界与启动检查 |
| [docs/MERMAID.md](./docs/MERMAID.md) | 离线 Mermaid 流程图、时序图与思维导图示例（可直接用 Texzi 打开体验） |
| [CONTRIBUTING.md](./CONTRIBUTING.md) | 公开维护流程、Windows CI 验收规范与提交回退约定 |
| [dependencies/README.md](./dependencies/README.md) | 第三方依赖清单、许可证履约与可复现核验命令 |
| [LICENSE](./LICENSE) | Apache-2.0 开源许可证 |

---

<div align="center">
  <sub><strong>Texzi</strong> · 折纸玻璃 · 纸面庇护所（Origami Glass Paper Sanctuary）· 基于 <a href="./LICENSE">Apache-2.0</a> 协议开源</sub>
</div>
