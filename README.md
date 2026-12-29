# texzi

<img src="docs/readme/texzi-logo.png" alt="texzi 标志" width="72" height="72">

texzi 是 Windows 原生文本与 Markdown 编辑器。Markdown 可在源码和所见即所得之间切换，也可在分屏中对照编辑。

普通文件在外部保存后，未修改的视图自动刷新。有本地修改时，可在保存冲突中比较版本，再决定重载、覆盖或取消后另存。界面、正文和代码字体可分别选择。详见 [Windows 运行说明](docs/WINDOWS_RUN.md)。

## 下载

[下载最新正式版（Windows x64）](https://github.com/AiurArtanis/texzi/releases/latest)

完整解压发布页中的 Windows x64 ZIP，双击 `texzi-app.exe`。发布页的 `SHA256SUMS.txt` 可用于校验下载。[Windows 运行说明](docs/WINDOWS_RUN.md)

v0.4.0 的便携包也包含 `texzi.exe`，可在 PowerShell 中批量搜索、检查与转换行尾，并打开命中的行列位置。

## 功能

- 用编辑区右上方的双按钮切换 Markdown 富文本和纯文本，默认快捷键为 Ctrl+E。
- 在输入框放好光标，按 Ctrl+Win+B 呼出[闪写](docs/WINDOWS_RUN.md#回填到其他应用)，写好后在闪写中按 Ctrl+Enter 回填一次。改过快捷键时用自己的组合。通用外部回填仅支持单行，标准多行编辑框可接收换行。若结果未确认，先核对原处，草稿会保留并阻止重复回填。
- 按 **Ctrl+K** 搜索「模板」，预览、填写并插入[本地写作模板](docs/WINDOWS_RUN.md#本地写作模板)。换电脑时可以单独[迁移个人偏好](docs/WINDOWS_RUN.md#个人偏好迁移)。
- [打开 Mermaid 图表示例](docs/MERMAID.md)，在富文本中离线预览流程图、时序图、思维导图等九类图表。
- 在设置中切换简体中文或英文界面，按命令或组合键搜索并[自定义工作台快捷键](docs/WINDOWS_RUN.md#编辑模式界面语言与快捷键)。
- 搜索和替换当前文档，也可在打开的文件夹中搜索。
- 从状态栏切换当前文档的 LF 或 CRLF，保存时写入所选行尾。
- 可[分页编辑大文件](docs/WINDOWS_RUN.md#大文件分页编辑)，按页保存 UTF-8 或 UTF-16 文本（最大 2 GiB）。无法无损解码时可只读预览。
- 纯文本中按 End 可定位到长行末尾，缩放后也能横向滚动到光标处。超长段落自动换行时，排版会复用本次计算中完全相同的相邻片段。

## 实际界面（v0.3.5）

**Markdown 分屏**，同一份文档的源码与富文本并排。

![texzi 的 Markdown 分屏，左侧为源码，右侧为所见即所得编辑区](docs/readme/markdown-split.png)

**当前文档行尾转换**，从状态栏查看和选择 LF 或 CRLF。

![texzi 的行尾选择面板，列出 LF 和 CRLF](docs/readme/line-endings.png)

## 从源码构建

在 Windows x64 安装 Rustup、Visual Studio C++ Build Tools 和 Windows SDK。在仓库根目录运行以下 PowerShell 命令。

```powershell
cargo build -p texzi-app --release --locked --target x86_64-pc-windows-msvc
& .\target\x86_64-pc-windows-msvc\release\texzi-app.exe
```

[贡献指南](CONTRIBUTING.md) · [依赖清单与升级记录](dependencies/README.md) · [Apache-2.0 许可证](LICENSE)
