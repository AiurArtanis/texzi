<div align="center">

<img src="docs/readme/emblems/soft-ribbon.png" alt="Texzi Origami Glass Logo" width="88" height="88" />

<h1>Texzi</h1>

<p>
  🌐 <strong>English</strong> · <a href="./README.zh-CN.md">简体中文</a>
</p>

<p>
  <strong>Native Windows Text &amp; Markdown Workbench built with Rust + NSH</strong><br/>
  <em>Origami Glass · Paper Sanctuary</em> — keep color at the frame, reserve glass for transient overlays, and keep reading and writing on one 100% opaque sheet of paper.
</p>

<p>
  <a href="https://github.com/AiurArtanis/texzi/releases/latest">
    <img src="https://img.shields.io/badge/Release-v0.7.4-5B50E6?style=flat-square" alt="Latest Release v0.7.4" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%20x64-2552B8?style=flat-square" alt="Platform Windows x64" />
  <img src="https://img.shields.io/badge/Native-Rust%20%2B%20NSH-356B52?style=flat-square" alt="Native Rust + NSH" />
  <img src="https://img.shields.io/badge/Palettes-5%C3%972%20Origami%20Glass-8F1D48?style=flat-square" alt="5x2 Origami Glass Palettes" />
  <a href="./LICENSE">
    <img src="https://img.shields.io/badge/License-Apache--2.0-394B61?style=flat-square" alt="Apache-2.0 License" />
  </a>
</p>

<p>
  <a href="https://github.com/AiurArtanis/texzi/releases/latest"><strong>⬇ Download for Windows x64 (Installer &amp; Portable ZIP)</strong></a> ·
  <a href="./CHANGELOG.md">Changelog</a> ·
  <a href="./docs/WINDOWS_RUN.md">Windows Guide</a>
</p>

<p>
  <a href="#-design-highlights">Highlights</a> ·
  <a href="#-quick-start">Quick Start</a> ·
  <a href="#-origami-glass-palettes">5×2 Palettes</a> ·
  <a href="#-feature-showcase">Features</a> ·
  <a href="#-origami-glass-materials">Materials</a> ·
  <a href="#-build-from-source">Build &amp; Docs</a>
</p>

<br/>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/en/hero-dark.png" />
  <img src="docs/readme/en/hero-light.png" alt="Texzi Origami Glass Workbench — Light and Dark adaptive preview" width="100%" />
</picture>

<sub>Origami Glass · Soft Ribbon (Default) — adapts automatically to your GitHub Light / Dark appearance</sub>

</div>

<details>
<summary>🌓 <strong>Compare Light &amp; Dark Hero Previews</strong></summary>

#### ☀️ Light Mode
<img src="docs/readme/en/hero-light.png" alt="Texzi Origami Glass Workbench — Light Mode" width="100%" />

#### 🌙 Dark Mode
<img src="docs/readme/en/hero-dark.png" alt="Texzi Origami Glass Workbench — Dark Mode" width="100%" />

</details>

---

## ✨ Design Highlights

| Pillar | Details |
| :--- | :--- |
| **Native Rust + NSH Performance** | Built directly on Windows Direct2D / DirectWrite and native system fonts (independent UI, prose, and monospace pickers) with zero browser runtime; handles full editing up to 256 MiB and paged editing up to **2 GiB**. |
| **Origami Glass · Paper Sanctuary** | Frames a **100% opaque `10 DIP` paper (`P1`)** inside a continuous **132° Mica Alt outer wash (`P0`)**, reserving translucent glass (`P2`) strictly for floating overlays and degrading deterministically to `1.5 DIP` solid borders under Reduced Transparency or High Contrast. |
| **Lossless Markdown Rich ↔ Source** | Toggle between Rich WYSIWYG and Plain Source (`Ctrl+E`) or edit side-by-side in Split View with shared undo history, H1–H6 theme-matched heading ladders, relative image previews, and offline **Mermaid** diagrams. |
| **Local-First · Zero Telemetry** | All documents, bookmarks, personal/workspace templates, and preferences stay strictly on your machine — zero accounts, zero cloud lock-in, zero telemetry (optional official release checks and remote images require explicit consent). |

---

## 🚀 Quick Start

Download the latest stable Windows x64 release from **[GitHub Releases](https://github.com/AiurArtanis/texzi/releases/latest)**:

- **Windows x64 Installer (`texzi-vX.Y.Z-win-x64-setup.exe`)**: Per-user installation under `%LOCALAPPDATA%\Programs\Texzi`, optional in-app update checks (**About & Updates**), and Explorer folder context-menu registration (`Open in Texzi`).
- **Portable ZIP (`texzi-*-win-x64.zip`)**: Extract the entire archive and launch `texzi-app.exe` directly — ships alongside the `texzi.exe` PowerShell CLI, `build-identity.txt`, and `SHA256SUMS.txt`.

Verify downloads in PowerShell against the release `SHA256SUMS.txt`:

```powershell
# Verify the downloaded ZIP against the release SHA256SUMS.txt
Get-FileHash -LiteralPath .\texzi-*-win-x64.zip -Algorithm SHA256

# Verify both extracted executables against the bundled SHA256SUMS.txt
Get-FileHash -LiteralPath .\texzi-app.exe, .\texzi.exe -Algorithm SHA256
```

<details>
<summary>📦 <strong>Installer, Portable ZIP &amp; First-Run Notes</strong></summary>

1. **Installer note**: The Windows installer is currently unsigned (no Authenticode certificate yet), so Windows may display a prompt. Keep system protection enabled and download exclusively from [Texzi's official Releases page](https://github.com/AiurArtanis/texzi/releases/latest). See [Windows Installer &amp; Updates](docs/WINDOWS_INSTALLER.md) for manifest/integrity checks and uninstall behavior.
2. **Portable ZIP**: Keep `texzi-app.exe` and `texzi.exe` in the same extracted directory. Portable builds notify on new releases without modifying files automatically. See [Windows Usage Guide](docs/WINDOWS_RUN.md) and [Local Portable Notes](docs/PORTABLE_RUN.md).
3. **Explorer &amp; Taskbar integration**: Manage the per-user folder context menu in **Settings → Window &amp; Tabs** or via `.\texzi.exe context-menu status|install|uninstall`. Right-click the Texzi taskbar icon to open a new window or standalone Blitz draft.

</details>

---

## 🎨 Origami Glass Palettes

Texzi ships **5 unified-silhouette palettes × Light / Dark (10 themes)** derived from one semantic token catalog (`v050-palettes.json`). Mode (`System / Light / Dark`) and palette persist independently, syncing the in-window top-left Origami Z emblem and the **120° `z-ribbon`** accent strip automatically:

| Emblem | Palette | ID | Character | Light Paper / Accent | Dark Paper / Accent |
| :---: | :--- | :--- | :--- | :--- | :--- |
| <img src="docs/readme/emblems/soft-ribbon.png" width="24" height="24" alt="Soft Ribbon" /> | **Soft Ribbon** · 柔光缎带 | `soft-ribbon` | Soft blush &amp; lavender, bright and airy (default) | `#FCFCFE` · `#5B50E6` | `#151923` · `#9B92FF` |
| <img src="docs/readme/emblems/indigo-sea.png" width="24" height="24" alt="Indigo Sea" /> | **Indigo Sea** · 靛蓝夜海 | `indigo-sea` | Deep indigo &amp; glacial cyan, calm and focused | `#F9FBFE` · `#2552B8` | `#0E1524` · `#74A9FF` |
| <img src="docs/readme/emblems/autumn-glow.png" width="24" height="24" alt="Autumn Glow" /> | **Autumn Glow** · 秋日暖照 | `autumn-glow` | Warm cream paper &amp; moss green, gentle on eyes | `#FCFBF7` · `#356B52` | `#151815` · `#8CC9AC` |
| <img src="docs/readme/emblems/burgundy-amber.png" width="24" height="24" alt="Burgundy Amber" /> | **Burgundy Amber** · 酒红琥珀 | `burgundy-amber` | Rich burgundy &amp; warm honey gold | `#FDFBFA` · `#8F1D48` | `#181216` · `#EC7D9E` |
| <img src="docs/readme/emblems/mist-white.png" width="24" height="24" alt="Mist White" /> | **Mist White** · 素白微岚 | `mist-white` | Pure pearl white &amp; slate blue-grey, ultra-minimal | `#FFFFFF` · `#394B61` | `#14161A` · `#B8CBE0` |

### ☀️ Light Collection (5-Row Panoramic Comparison)

<img src="docs/readme/en/palettes-light.png" alt="Texzi 5 Official Origami Glass Palettes — Light Collection" width="100%" />

### 🌙 Dark Collection (5-Row Panoramic Comparison)

<img src="docs/readme/en/palettes-dark.png" alt="Texzi 5 Official Origami Glass Palettes — Dark Collection" width="100%" />

---

## 🧩 Feature Showcase

### 1. Markdown Rich / Source Split · Offline Mermaid & Relative Images

Edit Markdown in Rich WYSIWYG or Plain Source (`Ctrl+E` or the top-right dual-icon toggle), or compare both side-by-side in Split View with one shared undo stack. Rich mode features theme-matched H1–H6 heading ladders, calm desaturated inline code, Markdown link completion for workspace files and document headings, responsive local image embeds, and **offline Mermaid rendering** (flowcharts, sequence diagrams, and mindmaps with zoom, pan, and fullscreen — try [docs/MERMAID.md](docs/MERMAID.md)).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/en/showcase-markdown-dark.png" />
  <img src="docs/readme/en/showcase-markdown-light.png" alt="Markdown Rich and Source split view with offline Mermaid flowchart and relative image preview" width="100%" />
</picture>

### 2. Blitz Cursor-Origin Writeback · Unified Command Palette & Templates

Press **`Ctrl+Win+B`** from a Texzi document or a supported external Windows input to open the distraction-free **Blitz** capture window, draft your note, and press **`Ctrl+Enter`** to write back to the original caret (single-step `Ctrl+Z` undo inside Texzi; single-line general external writeback, multi-line for standard Unicode Edit and supported tabless RichEdit50W windows, with safe draft preservation whenever verification is unconfirmed). Press **`Ctrl+K`** to search commands, files, bookmarks, and **local writing templates** (`{{date}}`, `{{date:zh}}`, `{{title}}`, `{{1:Topic}}`, up to 24 fields, zero scripts).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/en/showcase-blitz-palette-dark.png" />
  <img src="docs/readme/en/showcase-blitz-palette-light.png" alt="Blitz capture window with cursor-origin writeback and Ctrl+K Command Palette with local template preview" width="100%" />
</picture>

### 3. Modern / Bookshelf Layouts · Document Compare & Preference Migration

Switch between **Modern** (horizontal tabs) and **Bookshelf** (compact vertical shelf showing full real file extensions + Explorer folder tree) in one click. Run read-only **2-column Document Compare (Diff)** against the last saved disk version, clipboard snapshot, open tabs, or any two files — visualizing spaces (`·`), tabs (`⇥`), line breaks (`↵`), and Unicode grapheme diffs — with silent reload on clean external saves and safe Cancel-first conflict resolution. Move setups cleanly across machines with **Preference Migration** (export `.json`, preview diffs & missing fonts, backup & apply, or restore last backup).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/en/showcase-workspace-diff-dark.png" />
  <img src="docs/readme/en/showcase-workspace-diff-light.png" alt="Bookshelf layout with read-only two-column Document Compare diff and Preference Migration" width="100%" />
</picture>

### 4. Built for Serious Daily Text Work & PowerShell CLI

- **Large-File Paged Editing (up to 2 GiB)**: Smooth preview from 20 MiB, full editing up to 256 MiB / 2M lines, and **paged editing** for lossless UTF-8 / UTF-16 LE / UTF-16 BE files up to **2 GiB** (1,000 lines/page default, configurable 1–10,000; read-only preview when lossless decoding is unavailable). See [Large-File Paged Editing](docs/WINDOWS_RUN.md#大文件分页编辑).
- **Line Endings, Encodings & Precision Editing**: Switch `LF` / `CRLF` directly from the status bar; use multi-cursor (`Alt+Click`), rectangular column selection (middle-mouse drag in plain/code view), cross-window tab dragging & tab detach, folder search with match-lines-only filtering, and read-only search results tabs.
- **Bilingual UI & Custom Shortcuts**: Switch live between **English** and **简体中文** in **Settings → General → Interface Language**, choose icon editions (Fluid / Line / Outline), and customize workbench shortcuts in **Settings → Shortcuts**.
- **PowerShell CLI (`texzi.exe`)**: Automate workspace launch, JSON search, exact `path:line:column` navigation, encoding inspection, and line-ending conversion:

```powershell
# Open a workspace or jump directly to a search hit
.\texzi.exe open --workspace "D:\Notes"
$hits = .\texzi.exe search "draft" "D:\Notes" --json | ConvertFrom-Json
if ($LASTEXITCODE -eq 0 -and $hits.complete) {
    $h = $hits.hits[0]
    .\texzi.exe --goto "$($h.path):$($h.line):$($h.column)"
}

# Inspect encoding and convert line endings without mutating the source file
.\texzi.exe inspect "D:\Notes\legacy.txt" --encoding gb18030 --json
.\texzi.exe eol lf "D:\Notes\legacy.txt" --encoding gb18030 -o "D:\Notes\legacy-lf.txt"
```

---

## 🪟 Origami Glass Materials

Texzi enforces a four-tier native Windows material hierarchy (`P0–P3`) with deterministic accessibility fallbacks:

| Tier | Workbench Surfaces | Standard Appearance (Win11) | Accessibility &amp; Fallback Contract |
| :--- | :--- | :--- | :--- |
| **P0 · Outer Frame** | Titlebar, 44 DIP activity rail, sidebar backdrop, 26 DIP status bar | DWM Mica Alt + continuous **132° 3-stop `mica-wash` gradient** framing the workspace | Win10 solid fallback uses `shell-solid` + crisp `1 DIP` seam; Reduced Transparency / High Contrast uses `1.5 DIP` solid outer borders |
| **P1 · Opaque Paper** | Document editor canvas (single or split) | **100% opaque** `paper` with `10 DIP` corners and calm `1 DIP` hairline seams | Always 100% opaque (never translucent behind editable text) for zero-jank typing and TSF IME stability; `1.5 DIP` solid border in High Contrast |
| **P2 · Local Glass** | Command Palette (`Ctrl+K`), Find HUD, Language Picker, Slash Menu, Notifications | Local Direct2D frosted glass with crisp `1 DIP` `seam-strong` edge and layered elevation | Removes blur &amp; glass shadows; switches to opaque surface + **`1.5 DIP` solid border** + independent **`2 DIP` focus ring** |
| **P3 · Modal** | Destructive confirmation dialogs (close unsaved draft, save conflicts) | Single-frame blurred backdrop strictly reserved for destructive confirmation | Solid modal card + system scrim + `1.5 DIP` solid border; outside clicks never dismiss destructive prompts |

> ♿ **Motion &amp; Contrast Commitment**: All transitions respect Windows **Reduced Motion (`0 ms` instant switch)**, dynamic counters use `tabular-nums` to prevent horizontal jitter, and keyboard focus rings (`2 DIP`) remain visually distinct from selection fills.

---

## 🛠️ Build from Source

Prerequisites on **Windows x64**: [Rustup](https://rustup.rs/) (toolchain pinned in `rust-toolchain.toml`), **Visual Studio C++ Build Tools**, and the **Windows SDK**. Run from the repository root in PowerShell:

```powershell
cargo build -p texzi-app --release --locked --target x86_64-pc-windows-msvc
& .\target\x86_64-pc-windows-msvc\release\texzi-app.exe
```

### Documentation Index

| Document | Description |
| :--- | :--- |
| [CHANGELOG.md](./CHANGELOG.md) | Release history and feature highlights through `v0.7.4` |
| [docs/WINDOWS_RUN.md](./docs/WINDOWS_RUN.md) | Full Windows usage guide: Blitz writeback, templates, bookmarks, paged editing, CLI exit codes, taskbar &amp; context menu |
| [docs/WINDOWS_INSTALLER.md](./docs/WINDOWS_INSTALLER.md) | Per-user installer layout, SHA-256 integrity verification, and in-app update behavior |
| [docs/PORTABLE_RUN.md](./docs/PORTABLE_RUN.md) | Portable build verification, multi-cursor, Markdown editor boundaries, and startup checks |
| [docs/MERMAID.md](./docs/MERMAID.md) | Offline Mermaid examples (flowchart, sequence diagram, mindmap) ready to open in Texzi |
| [CONTRIBUTING.md](./CONTRIBUTING.md) | Public maintenance workflow, Windows CI checks, and release verification standards |
| [dependencies/README.md](./dependencies/README.md) | Third-party dependency inventory, license tracking, and reproducible verification commands |
| [LICENSE](./LICENSE) | Apache License 2.0 |

---

<div align="center">
  <sub><strong>Texzi</strong> · Origami Glass Paper Sanctuary · Licensed under <a href="./LICENSE">Apache-2.0</a></sub>
</div>
