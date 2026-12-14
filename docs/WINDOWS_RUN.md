# 在 Windows x64 试用 texzi

1. 下载并解压整个 Windows x64 ZIP，两份 EXE 放在同一目录。
2. 双击 **texzi-app.exe** 打开工作台。也可在 PowerShell 中调用 **texzi.exe**，脚本可读取结果和退出码。
3. 通过顶栏菜单访问常用命令。默认按 **Ctrl+K** 打开命令面板，可搜索命令和文件。

## 编辑模式、界面语言与快捷键

打开 Markdown，在现代布局的路径行右侧选择左边的「富文本」或右边的「纯文本」。进入富文本后，两个按钮移到下方格式工具栏右端。书架布局的切换按钮在纸面右上角。悬停或按 Tab 聚焦可展开名称，用左右方向键切换。默认快捷键是 **Ctrl+E**。

- 在「设置 → 常用 → 界面语言」选择「简体中文」或「English」，界面立即切换，重启后沿用。文稿内容、文件名和语法高亮语言保持原样。
- 在「设置 → 快捷键」按命令或组合键搜索，点击对应快捷键开始录制。Esc 取消，Backspace 清除绑定。遇到冲突时，选择「替换原绑定」把组合键交给当前命令，或取消以保留原设置。
- 可对一条命令「恢复默认」，也可「全部恢复默认」。闪写的全局快捷键单独设置，不受这两种重置影响。文中所列均为默认键位，改键后以设置中保存的组合为准。

包内的 `build-identity.txt` 记录完整 Git 提交和构建运行。运行 `Get-FileHash -LiteralPath ./texzi-app.exe, ./texzi.exe`，与包内 `SHA256SUMS.txt` 核对两份 EXE。下载页的外部 `SHA256SUMS.txt` 校验整个 ZIP。

## 矩形选区与标签脱离

在纯文本和代码视图中，按住鼠标中键拖动可创建矩形选区。Markdown 富文本使用普通选区。要在 Markdown 中按列编辑，先切换到纯文本。

同一未命名稿在两个编辑组打开时，可以把其中一个标签拖到窗口外。新实例承接该标签的草稿、光标和滚动位置。脱离后两个窗口可各自编辑。首次成功保存会关联目标文件，另一窗口的未保存内容继续保留，可以另存为不同文件。

## PowerShell

在解压目录打开 PowerShell，将示例中的路径替换为自己的目录。

```powershell
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
.\texzi.exe --help
.\texzi.exe open --workspace 'D:\测试 样本\笔记'

$results = .\texzi.exe search '草稿' 'D:\测试 样本\笔记' --json | ConvertFrom-Json
if ($LASTEXITCODE -eq 0 -and $results.complete) {
    $hit = $results.hits[0]
    .\texzi.exe --goto "$($hit.path):$($hit.line):$($hit.column)"
}

.\texzi.exe files 'D:\测试 样本\笔记' --format ndjson
.\texzi.exe inspect 'D:\测试 样本\笔记\旧稿.txt' --encoding gb18030 --json
.\texzi.exe eol lf 'D:\测试 样本\笔记\旧稿.txt' --encoding gb18030 -o 'D:\测试 样本\笔记\旧稿 LF.txt'
```

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功。 |
| `1` | 搜完约定范围后零命中，或 `eol --check` 检查不通过。 |
| `2` | 参数或正则语法错误。 |
| `3` | 路径、访问权限、编码判定或写入错误。 |
| `4` | 正则 worker 或内部启动错误。 |
| `5` | 搜索或枚举达到预算，输出为可用的部分结果。 |

搜索命中的 `path` 是绝对路径，拼接 `line` 和 `column` 可从其他工作目录启动精确定位。文本搜索、枚举、检查和转换可在后台运行。文内替换在工作台中操作。

`inspect` 在超过 256 MiB 或 200 万行时报告未知的全文统计。`eol` 的写入需要文件处于完整模型上限以内，无 BOM 的非 UTF-8 文件需要显式指定编码。`-o` 会保留原文件，`-i` 才会逐文件写回。`--stdout` 输出转换后的原编码字节流，PowerShell 文本处理请使用 JSON 或直接另存。

## 资源管理器右键入口

在 Texzi 的「窗口与标签」设置中启用、修复或移除「在 Texzi 中打开」。也可使用 `.\texzi.exe context-menu status`、`install`、`uninstall`。设置只作用于当前用户，覆盖文件夹项和文件夹背景。

## 交付来源

正式候选由 Windows CI 的双 EXE 打包步骤生成。发版使用主线 push 的同一份已验 ZIP。PR 构建用于评审和试用，TX-00 用于历史组件诊断。
