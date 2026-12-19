# Windows x64 安装与更新

## 发行物

正式安装器 `texzi-vX.Y.Z-win-x64-setup.exe` 只安装到当前用户的 `%LOCALAPPDATA%\Programs\Texzi`。程序在 `App`，卸载器留在外层。安装器暂未做 Authenticode 代码签名，Windows 可能显示提示。请保持系统防护开启。只从 [Texzi 官方发布页](https://github.com/AiurArtanis/texzi/releases/latest) 获取安装器。

安装时写入 HKCU 的 Texzi 卸载信息、当前程序路径和默认闪写快捷键 `Ctrl+Win+B`，并通过现有 CLI 安装两个文件夹菜单。默认值不覆盖应用内已清除的设置。真正的热键由应用进程注册，注册冲突或原目标不可验证时继续遵守闪写的保护规则。卸载仅清理指向该安装的菜单值和安装记录，不遍历删除文稿、草稿或个人设置。安装、升级及卸载前请自行保存并关闭其他 Texzi 窗口。

安装器把新包先解到安装根内的专用 `Incoming`。原程序目录和新包均须通过 `texzi-install.sha256` 中的版本、目标和逐文件摘要核对。遇到新增文件、同名文件被改写、重解析点或残留的 `Incoming`、`Previous` 目录时停止升级。原目录经改名保留到新包切换完成。卸载时只在整组清单核对成功后逐文件复核再删除，清单不符会保留程序目录。请先另行备份、检查其中的用户文件。菜单只在初装且两个菜单键均不存在时注册，用户修改过的菜单值和默认键不会被卸载器覆盖。

### 旧程序仍被 Windows 占用时

NSH 换版后若旧程序仍在 %LOCALAPPDATA%\Programs\Texzi\App 中，Texzi 只检查本次进程号对应的 .nsh-updater-old-进程号-texzi-app.exe，并要求该文件与切换前持有的 GUI 句柄具有同一卷和文件 ID。能确认时将它移到外层 Texzi 目录中的 retained-gui-进程号.bak，保留原件且不覆盖已有备份。安装器不删除这些保全文件。

若系统仍拒绝移动，先保存文稿，关闭所有 Texzi 窗口，并确认进程已退出。用 PowerShell 的 Get-FileHash 对该单个文件计算 SHA-256，与升级前官方便携 ZIP 中 SHA256SUMS.txt 的 texzi-app.exe 项核对。只有摘要相同时，才将这一个文件移到自己选择的空备份目录，再重试安装或卸载。摘要不符或没有旧版校验信息时请保留文件，先核对来源。不要按通配符删除，也不要把改动过的文稿当成程序文件。

便携版保留原来的 `texzi-<短提交>-win-x64.zip`，只检查并提示，下载和替换由用户发起。MSIX 沿用原有 Windows 包身份、系统签名及部署规则。

## 构建和发布

Windows CI 从已经核验的 MSVC ZIP 提取同一组文件。Inno Setup 6 编译当前用户安装器，NSH ZIP 使用同一个 `App/` 根和同一份逐文件库存。便携件的两文件 artifact 保持原样。额外 artifact 名为 `texzi-installer-x64-<完整提交>-attempt-<次数>`，包含安装器、`*.nsh.zip`、`latest.json` 和 `installer-inputs.json`。未签名清单只供核验和签名，不能直接作为更新源。

1. 如需启用安装版自动更新，在**构建受信的主线候选之前**配置仓库普通变量 `TEXZI_NSH_PUBLIC_KEY`，值为 NSH Ed25519 公钥的 32 字节 Base64。首个含公钥版本需要手动安装。任何私钥都不进入仓库、工作流参数或产物。公钥轮换需单独安排过渡版本。
2. 复核同一次主线构建的两个 artifact。确认 GUI、CLI、所有许可证及构建身份一致。记录便携 ZIP 和 `installer-inputs.json` 各自的 SHA-256。为精确主线提交打 `vX.Y.Z` 正式标签。
3. 在受信签名环境使用与锁定 NSH 版本匹配的清单签名功能，对 `latest.json` 原始字节签名。不要调整 JSON 或换行。NSH f78eace 在消息前加入 `nsh-updater-manifest` 和一个 NUL。只有公开的 Base64 分离签名会交给发布任务。
4. 先在 Windows release draft 执行只读核验。沿用 tag、run、attempt 和 ZIP 摘要，并填写 `installer_inputs_sha256` 及 `nsh_signature`。流水线核对同批次所有摘要、版本和架构，复查 NSH 清单、签名和更新包。再以相同输入创建草稿。正式标签只接受稳定三段版本。ZIP 单独发布和既有 MSIX 入口仍可用。
5. **无更新公钥**时仍可提供安装器。传安装输入摘要但留空签名。此时同一 Release 仅包含安装器、便携 ZIP 和 SHA256SUMS.txt，不发布 NSH ZIP 或未签名清单。安装版显示手动更新说明。配置公钥后缺签名、签名不符或两次构建来源不一致都会拒绝该安装版发布。

## 应用内行为和验收

- 检查阶段只使用官方稳定 Release。NSH 清单签名、应用 ID、Windows x64、具体版本 Tag 的固定下载地址、长度、GitHub 资产摘要和清单摘要必须同时吻合。SHA-256 不等同于代码签名。
- 下载阶段可取消，关闭自动检查也取消本次后台任务。中断或校验失败时不启动安装，保留手动重试和官方下载入口。校验完毕才提示就绪。
- 点击立即升级并重启前，不执行安装、替换或退出。选择稍后不会在退出时升级。草稿、分页改动、闪写、输入法和文件操作未处理完时延后。升级复查安装位置、原库存、下载文件，完成恢复快照后由 NSH 替换并重启。程序目录出现额外文档或异常内容时拒绝替换。
- Win10 和 Win11 应分别用相邻真实发行件检查安装、启用和关闭自动更新、离线及断点中断、错误签名和包体损坏、稍后并退出、保存前后的立即升级、重启、菜单和卸载。保留禁用闪写的状态，核对文稿、草稿和设置。同步验证同版本便携 ZIP 不进入安装版通道。

参考 [NSH App Updates](https://nsh.dev/docs/app-updates/) 和 [Texzi 固定版本的 NSH Rust 接口](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6/crates/nsh-updater)。
