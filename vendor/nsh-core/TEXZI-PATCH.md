# NSH core · Windows SVG decoder

Imported from [longbridge/nsh](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6/crates/nsh-core), v0.7.1, upstream crate tree `c3635c3447a49c4dbbbc0d40ad3c4dfa7c4802dd`. Retain the upstream Apache license and workspace README. Cargo's workspace Git patch resolves every NSH consumer to this checkout, including nsh-base and nsh-platform-windows.

For #217, the upstream manifest inherits `resvg = "0.48.1"`. Cargo cannot select 0.49 for that requirement. This standalone manifest expands inherited package, lint and dependency fields, pins sibling crates to the same NSH commit, disables publishing and pins resvg 0.49.0 with the original text, system-fonts, memmap-fonts and raster-images features. No NSH framework upgrade is implied. The upstream tests referencing fonts, Android or other workspace-only assets require the original NSH repository.

Check `cargo tree --locked -p texzi-app --target x86_64-pc-windows-msvc` for a single nsh-core → resvg → usvg chain. On a framework upgrade re-evaluate the manifest constraint and drop this patch when the upstream manifest can carry the same decoder. Retain the app's static input and raster checks.

The one library edit in `src/svg/drawing.rs` maps the new usvg 0.49 `PlusLighter` variant to Canvas `Composite::Lighter`. This uses Windows D2D composite PLUS, matching the raster backend's tiny-skia Plus. All other blend modes retain their previous mapping.
