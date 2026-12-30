# Texzi 依赖维护入口

核对日期为 2026-12-27。清单对应 Texzi **0.7.4** 开发集成快照 `bba2537a8fa371a715cb87b88b9d7192f3a09f1d` 的输入。快照用于追溯，运行工具只读当前检出，无需获取历史提交。

| 要查的内容 | 从这里开始 |
|---|---|
| 工作台、原生窗口、输入、字体与更新 | [应用与 NSH](inventory.md#app) |
| Markdown、剪贴板 HTML、Mermaid、SVG 与图片 | [编辑与图表](inventory.md#editing) |
| 文件、搜索、编码、Unicode 与正则 | [文档和搜索](inventory.md#text) |
| 本地补丁、插件、图标、数据、SDK、CI、许可证 | [资源](inventory.md#assets) · [构建与分发](inventory.md#tools) |
| 某个 Cargo 包的精确版本、上游、许可、别名、约束、直接依赖方及启用特性 | [按包名排序的 resolved.json](resolved.json) · [反查脚本](generate.py) |
| 版本变化、暂缓项、验证与回退 | [history.md](history.md) |

## 发布前核对

在 Windows 干净检出根目录使用 [Rust/Cargo 1.97.0](../rust-toolchain.toml)、Git、Python 3.11 或以上。脚本只用标准库，不运行产品、测试、构建脚本或升级命令。首次运行 Cargo 可能下载锁定的全部平台包。无网络时先备好完整缓存，再设 `CARGO_NET_OFFLINE=true`。只缓存 Windows 依赖不足以复原整张图。

```powershell
python dependencies/generate.py --check
python dependencies/generate.py --explain usvg
python dependencies/generate.py --explain html5ever
python dependencies/generate.py --explain syn@2.0.119
cargo tree --locked --target x86_64-pc-windows-msvc -p texzi-app -e normal,build -d
```

1. 先查 [登记表](inventory.md) 中的上游、使用入口与许可证。复查候选变更、关联补丁及平台影响。只有实际决定升级时才单独改声明和锁。
2. `--check` 是默认动作。差异返回 1，输出 `+` 新增、`-` 删除、`~` 记录改变。父包版本改变也会改变子包的反查记录。命令或元数据核对失败返回 2，先修输入条件。
3. 确认依赖变化后运行 `python dependencies/generate.py --write`。此命令只写 `dependencies/resolved.json`。审阅 `git diff -- dependencies`，补用途、履约方式、验证证据和回退点，再运行 `--check`。同一 PR 提交清单和变更。手工登记的外部工具和资源仍需单独核实。
4. 对照 [Windows CI](../.github/workflows/windows-ci.yml) 的目标、[实际打包脚本](../scripts/package-licenses.ps1) 和包内 SBOM、许可文件。构建条件、实机运行及签名验证各自取证。仅凭依赖树无法判定最终机器码的组成。

## 如何读图

- `packages` 的键为 `包名@版本`。`source` 给出 registry、完整 Git 修订或仓内清单。`sha256` 是 registry 锁包校验值。`upstream` 取自本地包的上游清单或声明。不同来源一旦出现同名同版本，生成器会停止，需先扩展身份与树的匹配规则。
- `used_by` 按 Cargo 全平台、工作区全部特性解析，沿 `from` 可反查每个父包。`kind` 区分 normal、build 和 dev，`target` 为声明所限目标，`req` 为 Cargo 规范化约束。`as` 为别名。缺省时不重命名、无目标限制、非可选、启用默认特性，显式特性为空。工作区可选探针和其他平台的边也会出现。
- `windows_parents` 和包级 `features` 取自应用默认配置的 Windows 实际生产树，分别为直接父包与选中特性的并集。多条条件声明指向同一包时，以实际父子关系判定可达，不能由此断言每条条件均开启。`--explain` 对每个可达工作区成员显示一条最短反查路径。名称有多个版本时需给完整键。
- `windows` 按可达范围依次归类，含工作区自身。`normal` 由排除过程宏的普通边到达，`build` 为生产树剩余的构建依赖、过程宏及其依赖，`test` 为 Windows 工作区加开发依赖后才出现的包，`other` 为其余已锁定包。一个包可同时有普通和构建用途，详见 `used_by`。各分类的实际计数见[历史](history.md)。
- `inputs` 是锁、清单、工具链、声明与部分资源的 SHA-256。文本统一 LF，ICO、RGBA 和 zstd 包按原始字节。`workflows` 摘录当前工作流的单行 runner 及 action 声明。它们帮助发现版本号以外的变化。上游补丁实现仍需对照实际 Git 差异，新增资源须同步复核脚本的覆盖范围。

生成时运行 `cargo metadata --locked --format-version 1 --all-features`，再分别读取 `cargo tree --locked --target x86_64-pc-windows-msvc` 下的 `-p texzi-app -e normal,no-proc-macro`、`-p texzi-app -e normal,build` 和 `--workspace -e normal,build,dev`。清单不保存绝对工作路径、时间戳或机器环境。
