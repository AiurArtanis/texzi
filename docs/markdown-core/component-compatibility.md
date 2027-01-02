# Editor component compatibility

Keep the patched NSH 0.7.1 Windows adapter for the Markdown core refactor. The Store owns text, revision, history and authored line endings. An adapter supplies an editing intent, preserves the selection and publishes the result accepted by the Store. The Markdown core accepts read-only input and describes source edits. These boundaries are the acceptance criteria for a component change. [Live adapter](../../crates/texzi-app/src/rich_owner.rs) · [Core manifest](../../crates/texzi-markdown/Cargo.toml)

## Reproduce the current configuration

| Part | Locked identity and relevant gates |
| --- | --- |
| Toolchain | Rust 1.97.0, edition 2024, workspace resolver 3. Release CI builds and tests `x86_64-pc-windows-msvc` on Windows Server 2022. The local GNU test executable below uses a different Windows target. |
| NSH | `nsh-core`, `nsh-engine`, `nsh-macros` and `nsh-updater` resolve from `f78eace7af23a9c1c72605c7ee46204f57f3e8e6`. The workspace patches the Git source for `nsh-base` and `nsh-platform-windows`. The app also references the vendored base directly. All six packages are 0.7.1. |
| Windows feature set | The app uses base features `editor,highlight,rich-editor` and platform features `editor,rich-editor,net,svg`, with defaults disabled. The app's NSH dependencies are gated on `cfg(windows)`. |
| Markdown dependencies held fixed | The core uses the patched `markdown` 1.0.0 and `ropey` 1.6.1 with Ropey's defaults disabled. The core also reads clipboard HTML with `html5ever` 0.27.0 and `markup5ever_rcdom` 0.3.0, the versions of the vendored base. The parser tree at the adapter baseline is `b8a42efac241693c82bd9faa7f9a6e246b0e14e9`. The Quiet core `fdl_core` 0.2.1 (tree `ad791aef27bde0408da4462d3675064f3abe76fe`) was part of the baseline and left the build in 0.8.0. |

Check both feature declarations and resolved package sources when updating a pin. Keep NSH types on one source graph and keep UI dependencies out of the core. [Workspace manifest](../../Cargo.toml) · [App manifest](../../crates/texzi-app/Cargo.toml) · [Dependency lock](../../Cargo.lock) · [Toolchain](../../rust-toolchain.toml) · [Windows CI](../../.github/workflows/windows-ci.yml)

At M0 (`a99d65b7`), the vendored base tree was `a8e35db6e996467b585ca1d425406464b405bb19`. The comparison against upstream at that point counted 46 modified and 13 added source/font files in the base, and 31 modified and 22 added source files in the Windows platform.

The regression build at `3925a590` uses base tree `8acf62120fa5ab00e751c980854f693ab1a8e23e`. Since M0, `99618517` added opt-in drawing and invalidation for multiple rich selections, and `419c8810` kept extended graphemes intact during ordinary rich input. The changes cover three Rust files and the base patch inventory. Both revisions use Windows tree `668b1d0b0ef7c8628edd5f1cb66aa0a9680e3bba`. Run `git ls-tree HEAD vendor/nsh-base vendor/nsh-platform-windows` to check the two objects in a checkout.

Compare the two `UPSTREAM-MANIFEST.json` files, upstream Cargo manifests and patch notes to decide which patches a candidate has absorbed and which still need a port. Retain the licenses and font notices. [Base patch inventory](../../vendor/nsh-base/TEXZI-PATCH.md) · [Windows patch inventory](../../vendor/nsh-platform-windows/TEXZI-PATCH.md)

## Candidate trial order

The M0 comparison inspected the following fixed source and package identities. None of these alternatives has a Texzi build or runtime result in this assessment.

| Candidate | Isolated experiment |
| --- | --- |
| [NSH 0.9.0](https://github.com/longbridge/nsh/tree/24aaed6cad66d4456cbaae5145694dd9c1aafae0) | Test first. Its repository selects stable Rust and declares a 1.97 minimum. Port both vendor overlays and their manifests, then replay the existing adapter cases. Check transaction appends, plugin ordering and duplicate package identities. |
| [GPUI source snapshot](https://github.com/zed-industries/gpui/tree/b0c463b31c2548c3387f92b499a9b180a73968be) | The source manifest declares `gpui` 0.3.0 and the repository pins Rust 1.100.0. Build a minimal Windows editor host in a separate checkout and toolchain. Test how it reports edits, composition and offsets before attempting a workbench port. |
| [GPUI Fast 0.1.22](https://github.com/longbridge/gpui-fast/tree/0790213d2756c158fd254fabfdd1e05550b05173) | Test separately. This checkout declares `gpui` 0.2.2 and uses Rust 1.100.0. The distributed `gpui-fast` 0.1.22 package can be aliased as `gpui` and has SHA-256 `0000afd34f9b52f967d3a77ccc6d9c6316b7c8478c3630e4ed6afe4df2633ad3`. Record which source supplied the built crate. |
| [GPUI Kit 0.13.0](https://github.com/longbridge/gpui-kit/tree/24bbe05a8345e463355792e6d070f2269aec2e7a) | Trial the default `gpui-pre` 0.3.16 pairing and the optional `gpui-fast` 0.1.22 pairing independently. Check matching base and asset features. The kit toolchain is unverified. A text field is an entry point for input tests. Structural editing still requires a transaction adapter. |

## What was verified

For the pinned NSH stack, the original application plus the baseline fixture at
`9a3ae627` and the extracted core at `21e8dc86` agree on 120 entity-edit states.
These include both selection directions, Undo, Redo and reopening. On Windows GNU,
the latter passed 46 focused tests and the workspace passed 1,427 with six
ignored across the test targets. The mounted host kept one composing input across
a 640-paragraph scroll round trip, with separate cancellation and one-commit
controls. This exercises the host's event contract. OS candidate placement and
focus still need authorized device tests. See the [projection tests](../../crates/texzi-app/src/rich_projection/core_contract_tests.rs),
[composition fixtures](../../crates/texzi-app/src/rich_thumb_tests/markdown_composition.rs)
and [performance harness](../../experiments/markdown-core/README.md).

The later production snapshot at `17f3fa37` passed 62 focused cases and 1,432
workspace tests with six ignored on the same Windows GNU toolchain. These
counts overlap. This snapshot also expires queued Wiki actions on a pane
switch and reimports eligible whole containers after a word edit. Its full
workspace run uses the normal sources. Timing and mapping probes run on
separate instrumented copies.

The NSH source trial verified 284 base and 59 Windows manifest entries against
the old upstream and checked Texzi's changed files against the pinned new
archive. These are file counts. An unchanged upstream file, an unused new path
or a patch that passes `git apply --check` can still require API and behavior
changes.

| Overlay | Same upstream bytes | New path free | Applies despite upstream change | Manual port |
| --- | ---: | ---: | ---: | ---: |
| Base | 13 | 13 | 13 | 20 |
| Windows | 2 | 22 | 4 | 25 |

The 45 manual ports include editor/controller, Markdown import, table selection
and native window/accessibility paths. Keep both overlays at the production pin
until those ownership boundaries and tests have been reconciled. Offline Cargo
metadata resolution for GPUI source, Fast, Kit with Pre and Kit with Fast stopped
at unavailable sources in the local cache. Compatibility of those hosts remains
unmeasured. No dependency or compiler upgrade was applied.

### Replay protocol

In a disposable checkout, record the commit and vendor tree IDs, Cargo.lock digest, actual `rustc -Vv` and `cargo -V`, Windows target and features. Keep a separate target directory per candidate. With a populated offline cache, these commands expose the resolved graph and run a cross-view history control on the current adapter.

```sh
cargo tree --offline --locked -p texzi-markdown --target x86_64-pc-windows-msvc -e normal,build,dev
cargo tree --offline --locked -p texzi-app --target x86_64-pc-windows-msvc -e features
cargo test --offline --locked --release --target x86_64-pc-windows-msvc -p texzi-app --bin texzi-app external_source_view_updates_live_rich_projection_without_a_second_history -- --test-threads=1
```

Replay the same authored documents and input sequences against both hosts, recording the following observations.

| Area | Required comparison |
| --- | --- |
| Transactions and history | Capture rejected and appended steps. Compare the Store revision, saved bytes, reopened text, one-step Undo/Redo and both selection endpoints across views. Preserve refusal for unsupported multi-selection and opaque structural replacements. |
| Positions, IME and virtualization | Exercise reverse selection, UTF-16 surrogate pairs, block edges and table cells. Keep the composing node alive through off-screen scrolling and resize. Compare preedit, commit-once and cancel, including candidate-box placement on an authorized native Windows run. |
| Clipboard, drag and controls | Replay text, HTML, Markdown, image and file inputs with isolated providers. Compare payload precedence, safe refusals and unchanged document bytes on failure. Exercise matrix selection, table edits and resource-form focus on the originating pane. |
| Viewport and host lifecycle | Repeat long-block and split-view scrolling, zoom and caret reveal. Check real Windows focus handoff, per-monitor DPI, embedding and dismissal of pending work on window destruction. Record Win10 execution and native input independently. |

These native checks and alternate-host comparisons remain open. A single-window example or a successful Cargo resolution leaves them open. If any required behavior regresses, retain the current adapter and record the first failing vector, affected patch and porting cost. To revert a trial, restore the adapter, vendor trees, lock and toolchain together, then replay the same saved-byte and shared-history checks. Component trials must preserve the Store authority and the document format.
