# Android 单文档探索

此入口在 Android 26 及以上通过系统「打开」和「新建」操作取得一个文档 URI。富文本使用 NSH RichEditor，纯文本使用 NSH Editor，编码、行尾及局部文本事务由桌面共用的 texzi-document Store 处理。支持 UTF-8、可选 BOM、CRLF / LF / CR，导入与输出的单文档上限为 1 MiB、32,768 行。普通文字编辑优先保留原始 Markdown 拼写；富文本修改无法唯一映射回原文时会提示撤销并在纯文本中编辑。

保存会检查当前赋权、提供者写标记及原件自打开以来的字节，再写回并读回同一 URI。只读或失权时仍可在内存中编辑，点「另存为新文件」选择新的系统文档。系统提供者决定其流式写入的原子性；中断或回读失败会明确报错。此探索目前面向一次只开一篇的文档工作流。

## 构建

需要 Python 3.11+、JDK 17、Android SDK platform/build-tools 35、NDK r27c、同一发行版的 NSH v0.7.1 CLI 和 Android AAR，以及 Rust 1.97.0 的 aarch64-linux-android 和 x86_64-linux-android 标准库。在只存试验数据的外置目录准备 SDK 和构建输出。将 Cargo 的两个目标 linker 分别指向 NDK 的 aarch64-linux-android26-clang 和 x86_64-linux-android26-clang（Windows NDK 使用对应 .cmd 包装，或把目标显式传给 clang.exe）。

~~~text
cargo test --locked --manifest-path mobile/android/core/Cargo.toml
cargo build --locked --manifest-path mobile/android/core/Cargo.toml --target aarch64-linux-android --release --target-dir <cargo-target>
cargo build --locked --manifest-path mobile/android/core/Cargo.toml --target x86_64-linux-android --release --target-dir <cargo-target>
python mobile/android/package.py --jdk <jdk-root> --android-jar <sdk>/platforms/android-35/android.jar --build-tools <sdk>/build-tools/35.0.0 --nsh <nsh-cli> --aar <nsh.aar> --cargo-target <cargo-target> --out <private-build-directory>
~~~

打包脚本校验签名并输出 APK 的完整 SHA-256。单独目录中的调试签名只供探索使用，交付只需 APK、公开摘要和合成夹具。实体复验可直接在设备上打开 APK，使用系统选择器和单独的测试文件。
