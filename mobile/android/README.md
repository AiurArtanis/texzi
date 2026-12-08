# Android 单文档探索

此入口在 Android 26 及以上通过系统「打开」和「新建」操作取得一个文档 URI。富文本使用 NSH RichEditor，纯文本使用 NSH Editor，编码、行尾及局部文本事务由桌面共用的 texzi-document Store 处理。支持 UTF-8、可选 BOM、CRLF / LF / CR，导入与输出的单文档上限为 1 MiB、32,768 行。普通文字编辑优先保留原始 Markdown 拼写；富文本修改无法唯一映射回原文时会提示撤销并在纯文本中编辑。

保存会检查当前赋权、提供者写标记及原件自打开以来的字节。覆盖原件前，应用将写入前的原始字节和本次编辑字节保存到自己的私有目录，核对 SHA-256，再写回并读回同一 URI。普通保存成功后清退这次保全。只读或开流前失权时，可在内存中继续编辑并另存新文件。

提供者可能先截短原件再报告写入失败。发生故障或写后回读不符时，界面提示原件可能已部分写入。重开应用可见「待处理写入保全」。分别用「另存写入前原件」「另存编辑草稿」选择不同的新文件，两份导出都逐字节回读后自动清退保全。取消导出、目标不可写或只导出一份都会保留其余恢复机会。应用不会自动覆盖发生故障的原 URI。

## 构建

需要 Python 3.11+、JDK 17、Android SDK platform/build-tools 35、NDK r27c、同一发行版的 NSH v0.7.1 CLI 和 Android AAR，以及 Rust 1.97.0 的 aarch64-linux-android 和 x86_64-linux-android 标准库。在只存试验数据的外置目录准备 SDK 和构建输出。将 Cargo 的两个目标 linker 分别指向 NDK 的 aarch64-linux-android26-clang 和 x86_64-linux-android26-clang（Windows NDK 使用对应 .cmd 包装，或把目标显式传给 clang.exe）。

~~~text
cargo test --locked --manifest-path mobile/android/core/Cargo.toml
cargo build --locked --manifest-path mobile/android/core/Cargo.toml --target aarch64-linux-android --release --target-dir <cargo-target>
cargo build --locked --manifest-path mobile/android/core/Cargo.toml --target x86_64-linux-android --release --target-dir <cargo-target>
python mobile/android/package.py --jdk <jdk-root> --android-jar <sdk>/platforms/android-35/android.jar --build-tools <sdk>/build-tools/35.0.0 --nsh <nsh-cli> --aar <nsh.aar> --cargo-target <cargo-target> --out <private-build-directory>
~~~

打包脚本校验签名并输出 APK 的完整 SHA-256。单独目录中的调试签名只供探索使用，交付只需 APK、公开摘要和合成夹具。实体复验可直接在设备上打开 APK，使用系统选择器和单独的测试文件。
