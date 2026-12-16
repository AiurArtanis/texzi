# Origami Icon

The original 99 outline and 99 duotone SVGs are derived from
[Origami Icon 50e3bf0](https://github.com/AiurArtanis/origami-icon/tree/50e3bf0809521872fad64849b5cb118d798cf0da).
The upstream MIT license is in this directory.

The native SVG exports carry CSS presentation rules as attributes. Outline
and duotone primary strokes use the control's current color. The entries for
accent, wash, and paper in the duotone resources are replaced at render time
with the active palette. Geometry and mask references are preserved, and the
extra closing group in the two upstream theme toggle exports is removed.
The ampersands in the two `settings-files` titles and accessibility labels
are escaped for native XML parsing.

The original browser animation assets stay in the upstream project. Texzi
plays sampled native SVG frames and uses the settled artwork for reduced
motion. The eleven icons changed or added by 50e3bf0 use new tracks derived
from that commit. The other native tracks retain the previous import.

## 0.6.4 additions

[Origami Icon 0204fc7](https://github.com/AiurArtanis/origami-icon/tree/0204fc716922981bb6dedf72c06ad5ef74b87914)
uses the same MIT license. Run the following from the Texzi root with Node 20+
and a local copy of that Git object. Omit `--check` to regenerate the additions.
The script reads committed objects only and executes the pinned v2 renderer.

```sh
node scripts/import-origami-icons.mjs /path/to/origami-icon --check
```

The catalog adds #100 `folder` and #101 `settings-logs` from the two static
line exports and samples their CSS gestures into native hover tracks. The
pre-catalog folder files remain intact but are no longer referenced.
The 21 Fluid pilots use upstream's native flat glass profile. Each has
33 reversible poses per channel at tiny, compact, workbench and display
sizes (1.58, 1.58, 1.16 and 0.88 stroke units). The importer compares the
24-unit renders against the pinned reversible JSON, and verifies that every
generated frame reproduces the ten theme renders from `spec/resolved.json`.
Color tuples in `motion/editions.rs` follow PaletteId order, light then dark.

Fluid is the default. Line uses duotone, Outline uses monochrome, and Windows
high contrast forces Outline. Reduced motion keeps the committed state.
The 80 explicit Line fallbacks in Fluid are listed below.

- `align-center`, `align-left`, `align-right`, `arrow-down`, `arrow-up`
- `bold`, `breadcrumb-path`, `check-confirm`, `chevron-down`, `chevron-right`
- `close`, `code-block`, `col-delete`, `col-insert-left`, `col-insert-right`
- `command-spotlight`, `context-menu`, `cut`, `divider-hr`, `drag-handle`
- `error-octagon`, `file-code`, `file-plus`, `folder-open`, `folder-plus`
- `formula-math`, `goto-line`, `heading`, `history`, `info-help`
- `inline-code`, `italic`, `language-code`, `layout-modern`, `layout-switch`
- `link`, `list-ordered`, `list-unordered`, `match-case`, `mobile-device`
- `moon-dark`, `open-docs`, `outline`, `paste`, `plus`
- `redo`, `refresh`, `regex`, `replace`, `restore-draft`
- `rich-mode`, `row-delete`, `row-insert-above`, `row-insert-below`, `save`
- `select-all`, `selection-filter`, `settings-files`, `settings-general`, `sidebar-toggle`
- `source-mode`, `split-vertical`, `spotlight-writing`, `strikethrough`, `sun-light`
- `table-grid`, `theme-mode-toggle`, `trash`, `typewriter-mode`, `ui-language`
- `undo`, `update-download`, `update-restart`, `warning-draft`, `whole-word`
- `window-close`, `window-maximize`, `window-minimize`, `yaml-frontmatter`, `zen-focus`
