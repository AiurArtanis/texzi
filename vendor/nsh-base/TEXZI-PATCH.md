# texzi native editor fork

The source baseline is [NSH v0.7.1](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6/crates/nsh-base). `UPSTREAM-MANIFEST.json` identifies each original file under `src` and `fonts` by SHA-256. `Cargo.upstream.toml` preserves the upstream manifest. `Cargo.toml` resolves workspace dependencies outside the NSH workspace and declares the MIT terms applicable to the rich-editor ports alongside Apache-2.0. The KaTeX fonts carry their own SIL OFL 1.1 license.

## Blitz editor identity

The Rust EditorApi and RichEditorApi expose only the mounted input NodeId for the Blitz handoff. The app tests both modes and sibling groups via spotlight_tests::blitz_origin.

## Display-only heading numbers (#211)

`rich_editor/view/parts.rs` accepts optional numbering by document position. In `view/render.rs` each number is a separate label next to the existing heading text box. The text box still reports its own frame for pointer, selection and caret geometry. Numbers never enter inline text, source mapping, clipboard or history. The workbench derives labels from the complete projection before folding.

## Rich heading selection contrast (#267)

In `rich_editor/view/render.rs` a heading with visible selection rectangles can inherit a per-level `rich-selected-hN` ink from the host theme. The text box uses the same rectangle signal as the painted highlight. A caret, an empty range or a theme without the token leaves the normal heading style intact. The document, marks, range, geometry and selection background are unchanged.

## Source editor

- Display rows already split by the source editor keep their natural single-line shape. An embedded mandatory line separator retains the line clamp. The viewport, scrolling, soft wrapping, input and document bytes are unchanged (#182).

- `editor/controller.rs` keeps the first visible source row and its offset on font reflow for unfocused views with `anchor_wrap_reflow`. Focused views still keep a visible caret in place (#208).
- Optional `tab_display_width` reflows display stops, indentation guides, hit testing and caret geometry without changing the language or document indentation policy. Unset editors still derive both from `tab_size` (#181).

- Both source gutter layers reserve the widest regular or semibold digit at the active font scale, with a whole-point rounding allowance. Number cells follow the live width, never wrap or shrink, and keep the fold slot separate (#174).

- The optional `preserve_small_han_strokes` property marks visible document
  row text with a unique native ID for the Windows painter. The document
  body keeps this role across Save As. Accessibility IDs and the selection,
  hit-test and layout paths keep their existing roles.

- Wrapped source rows collect each logical line during the sequential Rope scan. Folded and unwrapped lines only consume their byte ranges. An optional `EditorTextAdvance` context lets the Windows workbench request the canvas engine's width without also laying out unused baselines and vertical extents. Both routes use identical font, grapheme, tab and subpixel rules.
- Lines containing only independently breaking Han characters, basic punctuation and ASCII take scalar offsets directly. Any combining mark, variation selector or other character sends the whole line through the Unicode grapheme iterator.
- Source soft wrap uses the plain-text break rules from [NSH #3169](https://github.com/longbridge/nsh/pull/3169) (merge `82028a9745fafddfe373ae97cf5c19328e0750bc`). ASCII neighbours retain whitespace breaks for code and URLs. On overflowing mixed rows the editor uses the locked `unicode-linebreak 0.1.5` opportunities at grapheme boundaries. Carried tabs are measured from the new row. Whitespace that would occupy a whole continuation row by itself hangs on the preceding row. The v0.7.1 editor keeps its own width cache and byte-offset mapping.

- Word movement and double-click selection use the shared `texzi-word` grapheme classification. Whole-word find uses the same CJK, kana, Hangul and Unicode 16 word runs. Language-specific editor word characters still extend the default classification.

- `EditorDecoration::outline_color` adds a pointer-transparent stroke to each displayed row of an external range. The row captures its endpoints during normal grapheme and tab layout. A zero-width range draws a narrow marker at its own position.
- `ExternalDocument::request_history` returns an immediate update for resident history. A disk-backed history owner returns a pending result, then notifies the editor after the restored revision has been published. The buffer keeps the current revision and selection while it waits.
- `editor/external.rs`, `buffer.rs`, `commands.rs`, `controller.rs` and `mod.rs` connect a mounted editor to texzi's versioned document owner. Both editor modes share the owner's history. The view consumes incremental changes and publishes composition transitions without serializing the full rope on each change.
- `editor/hooks.rs` and `view.rs` expose viewport and caret positioning, preserve an anchor during reflow and report the visible logical range when the source minimap subscribes. The source sink sizes itself to the remainder of the caret row so multiline RichEdit can position IME candidates. For large external documents, its additional accessibility value follows the caret with a byte cap. The rows retain their own accessible semantics.
- The read-only large-file preview opts into four-digit, zero-padded page-local line numbers. The gutter reserves the padded width, and the default editor keeps its regular numbering.
- `editor/languages.rs` exposes the existing language classifier for texzi's word-wrap preference. Focus and native input selection use the v0.7.1 field's own handling.

### Source token colors (#175)

The built-in syntax mapper recognizes Java type and annotation scopes and
retains symbolic operators for the optional editor-syntax-operator color.
Unstyled operators keep the default foreground. Language lookup, parse
budgets, editing rules and the Markdown model stay unchanged. Check
java_emits_distinct_source_tokens and source_syntax_contrast_over_workbench_backgrounds.

### Windowed source highlighting

Texzi selects the locked native grammar by file type. The color override preserves the editor's indentation, bracket handling and existing editing language. Unrecognized file types use plain text. The native two-face Oniguruma dataset includes the PowerShell grammar and uses the existing locked Oniguruma dependency.

The override reuses the NSH syntect grammar, keeps tokens for the requested viewport, and saves sparse exact line-start checkpoints. A distant viewport can display a short provisional parse while the exact parse catches up. The grammar receives at most 16 KiB per logical line. If a line is skipped, no exact tokens or checkpoints beyond that line are produced until an edit makes the context verifiable. Coloring immediately after the uncertain line is withheld. Wrapped display rows visit only their intersecting tokens. The current theme supplies the editor's token colors, with the system foreground in high contrast.

The source-editor ref reports the first line at which its windowed highlighter lost context. The workbench reads the existing parser receipt for its status hint. A palette can supply selected keyword ink. Only the portion inside the actual selection uses that ink.

The locked syntax library is [syntect 5.3.0](https://github.com/trishume/syntect/tree/v5.3.0). The embedded grammars come from [two-face 0.4.5](https://github.com/CosmicHorrorDev/two-face/tree/4f766bcb4499f6340e8d6dd715ab64f52c6e8ca4). [NOTICE-two-face-syntaxes.md](NOTICE-two-face-syntaxes.md) reproduces the generated acknowledgement at that commit, with line endings and trailing whitespace normalized. The source SHA-256 is 55be6f98f911df5cecc95275d95b75a916c3f4efb5f0dd322c7f835a60aedeab. The Windows package also carries two-face's README notice and the Oniguruma COPYING file from the locked onig_sys crate.

## Rich editor

- At equal-mark text seams, `Fragment::append` keeps the left markup and
  `add_node` keeps the right. Both reuse the checked sum of the two
  immutable UTF-16 lengths for nonempty runs. Empty pieces retain the
  existing identity check. See `rich_text_joins_keep_link_targets_and_utf16_coordinates`
  and `empty_surrogate_prefix_keeps_the_original_right_run_on_delete`.

- Text prefixes and suffixes in `rich_editor/model/node.rs` seek the cut
  point from the nearer end of the immutable run. An exact scalar boundary
  lets the slice inherit its UTF-16 length by subtraction. Cuts inside a
  surrogate pair retain the original rounding rule. See the application
  test `rich_text_cuts_match_utf16_slices_and_keep_marked_run_identity`.

- Character steps in `rich_editor/view/controller.rs` borrow a textblock's
  single text run and use its cached UTF-16 length to seek from the nearer
  end. The Unicode grapheme cursor can inspect the entire string. Mixed
  inline content and offsets inside a scalar or cluster retain the original
  boundary search. Word movement and input rules are unchanged. See
  `character_steps_match_full_segmentation_at_every_utf16_offset` and the
  mounted `mounted_long_paragraph_deletes_one_grapheme_from_either_edge`.

- The hidden input in `rich_editor/view/controller.rs` routes a single
  ordinary text change by extended grapheme. Replacing a selection cannot
  leave part of a combined character in the first undo entry. Separate
  keystrokes retain their input-rule boundaries and IME commits stay whole.

- Custom selections may opt in to text range drawing. Their collapsed carets
  and secondary selections follow the existing content geometry and clip.
  The default remains off for table cells and other custom selections.
  The opt-in also invalidates selection geometry when only a secondary
  position changes. Texzi owns gestures, validation and history in the app.

- Texzi reads GFM bare HTTP(S) URLs as plain text and retains other literal links and explicit Markdown links. View-only decorations share one noninteractive destination hint. The precise pointer hooks check the rendered text range and its clip. Ctrl-click opens only after a primary-button release within the original target and native drag threshold. Dragging keeps the usual editor gesture. Existing plugins keep their ordinary click callback. Ctrl+Enter activates once per hold.

- A view-local outline is drawn above the mounted textblock using its own layout and scroll clip. Complete visible lines reuse their measured spans. Partial lines use the native text geometry, including bidi fragments. Sorted zero-width hits draw position markers on the visible lines. Clearing the external decorations also clears these shapes.
- The native view exposes the visible document range and accepts transient, view-local decorations alongside plugin decorations. Texzi uses these for the active pane's rendered-text search. They have no effect on the document, selection or history.

- `rich_editor/view/mod.rs` and `controller.rs` give the host its configured application keystrokes. Binding equivalence uses the NSH platform parser, including for v0.7.1's selection-dependent Copy. Plain Escape reaches the host at an empty text caret or a gap only after editor composition, node views, plugins and selections have had their turn. The terminal keeps its native focus behavior.
- `view/session.rs` also notifies the document owner's mode guard of composition transitions. v0.7.1's public view event remains available after the view has finished processing composition.
- `extensions/extension.rs` and `input_rules.rs` let an external history owner preflight the original typed text and its automatic formatting together. Texzi publishes the typing and conversion as separate undo entries. Other NSH editors use the upstream two-callback input rule.
- `view/controller.rs` and `render.rs` expose scroll restoration, visible caret position and caret reveal across mode changes. A distant selection is brought into the upstream block window using the same measured or estimated heights as its spacers. A gap cursor uses its painted block edge for both viewport queries and reveal. The local sink-width adjustment keeps the Windows candidate window on the caret row.
- `rich_editor/view/table_anchor.rs` exposes revision-bound mounted cell bounds clipped to this view's table and editor viewports. The host's optional viewport layer can anchor tools without rebuilding the document or altering its scroll layout. Focus and explicit viewport navigation use the mounted view's own input and scroll handles.
- The block window indexes the intrinsic height of each mounted top-level row, including its margins. Its document position is used separately for caret and table geometry. Translating the viewport leaves measured heights and prefix sums stable. Scroll, resize and selection locate rows by binary search. Reordering preserves surviving measurements. Incremental Markdown uses v0.7.1.
- Core rounds the two edges of a row to physical pixels. Within the same layout and content revision, the height estimate keeps its last measurement across a one-pixel difference. Larger changes and the first measurement after invalidation update the index. Hit testing and caret placement use the current layout.
- `view/thumb.rs` holds the displayed and requested rich pages across a Windows indicator drag. A platform mount fence precedes the scroll command. Its native offset receipt releases the previous page and starts the latest queued request. Disjoint pages share one spacer, so intermediate paragraphs stay unmounted.
- Each handoff carries the mounted receiver, grab and request number. Editing, reflow and changes in viewport dimensions replace the receiver. Keyboard navigation and a superseding native gesture discard its outstanding destination.
- Preparing a thumb destination uses its fraction on the current track and the latest height prefix. Measuring shorter blocks keeps a mid-track grab near the middle and includes the complete final viewport at the new scroll limit.
- The windowed block flow has its own intrinsic-height, noninteractive scroll scope. Native content culling can therefore mount both bounded ranges ahead of the outer scroll. The outer scroll owns the scrollbar and input. `TEXZI_TRACE_RICH_THUMB=1` records monotonic request, range, mount and offset events for this editor without recording document text.
- Width, text scale, DPI and rich-style changes invalidate measured heights by generation. Content replacement invalidates its own block. Mounted blocks report fresh geometry, including the grid and clip for a scrollable table. A distant caret waits for its target's layout. Unmounting releases the old positional and text geometry.
- A selection scroll request wakes the caret reveal even when the selection stays at the same document position. This lets Ctrl+Home return to the existing caret after scrolling away.

## Reproducing checks

The Command search input also reports query focus and composition transitions.
texzi uses these to scope the four Ctrl+K continuations to the initial search
field. The underlying editor's ordinary input shortcuts and search navigation
keep their own routing. The texzi Core regression is
`spotlight_k_only_arms_while_the_initial_search_input_has_focus`.

The workbench opts in to first-item focus when a controlled application menu opens. Its optional popup decoration sits behind the scrollable items for both levels, so the surrounding shadow stays visible while the item list remains clipped and usable at the window edges.

Menu items expose a named accessibility action that selects the addressed item through the same open and disabled checks as pointer activation. Rich-editor atoms can provide separate display text while preserving the original text for the document model and clipboard. Texzi's formula atom uses this to display supported TeX symbols through NSH's existing Unicode conversion.

The source editor can separately color Markdown quote and emphasis tokens from the built-in grammar. The code block view retains its existing bold and italic styles.

Texzi's rich fence input rule accepts single ASCII language identifiers such as `c++`, `c#` and `objective-c`. Inside a top-level bullet list with a single paragraph in a single item, typing the complete checkbox and its space can promote that bullet to a task. Both rules originated in Texzi's Quiet input experiment. The application verifies the source projection and owns undo.

The application can style an editable paragraph that begins with an image and has following inline content as one card. Its unselected leading image uses the text layout's middle attachment alignment. A read-only page can set the width of its fold markers independently of its line height. Ordinary editor defaults still apply without these options.

From the workspace on Windows x64, run `cargo test --workspace --release --locked --target x86_64-pc-windows-msvc -- --test-threads=1`. Document/source/rich integration, mode switches, focus, Zen Escape, and shortcut arbitration are exercised by texzi's workspace tests. CI builds and packages the same checkout.

- `Command` 提供可选 `scope_page` 与 `on_scope_page`，用于同一 Spotlight 输入和真实结果间的 Tab／Shift+Tab 域切换。域变化选择首个可用结果并复用匹配计数，原有箭头与执行继续使用命令组件。输入法组合期间保留原生 Enter／Esc，并防止逃逸的 Tab 改焦。未传 scope 的 Command 保持既有行为。应用定向验证入口在 `app_shell/spotlight_tests.rs`。 窄客户区的 Spotlight 可选启用 `prefer_full_result_rows`。初开按实际列表布局显示完整首条结果，查询或域切换仅重建结果视口并丢弃旧列表的回执，上移选中时优先让该行完整可见；手动滚动和其它未启用选项的 Command 保持原有行为。

The optional Rust clipboard parser sees text, HTML and paste mode together. A claimed slice goes straight to the same paste transaction so subsequent markup rules cannot reinterpret its literals. Returning None retains the original parser and plugin chain. File and URI drops retain their own route.

The Markdown importer supplies an editable paragraph for an empty blockquote, matching the schema minimum and preserving the original quote marker through Texzi’s source map.

Markdown cell cuts retain the native clipboard payload and allow a structured editor to clear the copied cells without replacing their table grammar. The default cut deletion stays in use for other selections.

`RichEditor::outline_folding(true)` adds per-view controls to headings and list items with nested blocks. The visible rows keep their original model positions. Each split pane owns its own folds, while the full Markdown and its history remain in the document owner. A selection directed into a hidden block opens its ancestors. A destructive edit across hidden blocks must preserve them; when it cannot be mapped, the view reveals the affected text for review. The mounted Windows Core cases are in `rich_owner/quiet_edit/outline_fold_tests.rs`.

An inline atom with a superscript DOM tag and a text renderer uses a text-top attachment at three quarters of its inherited font size. The caret and selection span the whole label as one document position. Texzi uses this for Markdown footnote references.

The rich editor preserves the visual side of a wrapped row boundary when Shift+Home or Shift+End extends a text selection. This keeps repeated End on the same CJK row when its last position also starts the following row.

Mixed bitmap and rich text clipboard payloads can be resolved by an editor plugin before the existing file or content handler runs. File-manager URIs keep their separate route.

The optional RichEditor block_drag_handles property adds an editable block grip to paragraphs, headings, quoted blocks, list items, code, standalone images, tables and dividers. A short press selects the block and sends BlockMenuRequest with its position, revision and window-local anchor. A drag uses the existing editor drop cursor and transaction. The mounted tests in outline_fold_tests/drag_readonly.rs check cancellation, the editable gate, disk bytes and undo.

On an empty editable top-level paragraph the control displays a plus. It puts the caret inside the current blank and sends the same request with `insert_only` set. Empty paragraphs do not start a block drag.

List and quote children may have their own grip. Table cell content and callout internals never get one. A handle drop retains its whole-node selection and an origin marker so a source-owning editor can verify the exact sibling permutation.

A closed top-level heading grip moves its complete sibling section. Its node selection ends at the hidden boundary without expanding it. The source-owning editor validates the complete section, original node identities and Markdown source before publishing the transaction.

A list-item grip dropped on the lower, indented side of another item’s own text row can enter its child list. The left gutter of a last child can promote it alongside its parent. The drop carries its original target position and selects the moved item inside a newly required list wrapper. Folded items and a moved block’s own subtree cannot receive this first-child drop.

A table grip retains a selection covering complete rows or columns when pressed inside it. Shift-click extends that selection. A drop and a selecting move-row/column command within a grouped selection carry the picked range and destination so Markdown owners can move the authored cell spellings and delimiters in one transaction. Non-selecting index commands retain their original semantics.

An inline image with a registered NodeView caps its intrinsic attachment width at the measured text column and editor viewport. Resizing a pane changes image geometry without modifying its Markdown width or undo history.

The source and rich editor expose measured paragraph geometry to the Rust workbench for writing assistance. The rich editor also exposes a reading anchor from shaped visible rows. Zoom and tab handoff preserve the same model position, wrapped-row affinity and viewport offset without changing the selection. Model coordinates can be resolved again after a new view mounts.

The table view keeps its stripes and active-cell outline driven by the editor theme and actual cell selection. Deleting rows and columns still uses the existing source-owning transactions.

A schema may reserve display space for an action under a standalone inline atom via the node spec's standaloneActionSpace entry. Its boolean attribute gate and height apply only in editable graphical views, when the atom is the text block's sole child. Texzi uses this for display equations. The space adds no document node or caret position.

The optional Markdown table layout paints separate header and alternating body rows, centers cell text, exposes only reorder grips, and reveals the full fitting cell with its leading border when the caret returns to the first column. When a top-level Markdown table has a preferred display width, automatic tracks keep a readable minimum and overflow inside the table's horizontal viewport. Explicit track widths, GFM alignment metadata and Markdown source are unchanged.
The rich editor can reserve a leading folding and line-number gutter. An optional block number labels each projected row while its accessible description and tooltip retain the physical source line. Both gutter columns use measured first text rows, outside a table's horizontal clip. A same-document, same-source-revision mode handoff can restore the original group's folded model positions. The toolbar can invoke the existing block menu for the current block without a paragraph drag handle.

The opt-in rich code viewport keeps authored lines unwrapped inside the existing code card. Code text geometry follows its local horizontal offset for hit testing, the caret, selection and the native input anchor. Revealing a caret scrolls only that code block and never edits the document.

When list Delete joins adjacent items of the same type in a top-level list, at the end of the left item's only nonempty paragraph, it keeps soft line breaks already in the right paragraph as inline text. Existing hard-break nodes and other join commands retain their original behavior. The Markdown owner still verifies the full projected document before saving.

The editor keeps lexical tokens across layout-only changes to font, indentation and folding. A full buffer replacement still resets the highlighter in State::changed, and switching syntax still installs a new highlighter. The mounted java_token_ink_survives_settings_font_change_and_reset regression checks keyword, comment, string and number colors before and after changing and resetting the source font.

PERF3 only: a process-local observer reports display-map byte intervals or
selected rich block/cell and model offsets to the Windows synthetic recorder.
No text crosses this interface. Normal rendering retains its original ids.

PERF3 ten-step diagnostic only: opt-in inclusive work counters from Store
receipt to settlement. No text or paths are recorded. Extra COST1 records
exclude the run from the ordinary percentile report.

### Flat rich text sync (#129)

For one changed paragraph in an otherwise pointer-identical flat paragraph
sequence, keep block identity, geometry and height caches, moving suffix
offsets in place. All structural edits and ambiguous matches retain the full
walk. Compare both paths in flat_paragraph_patch_matches_full_walk_and_rejects_moves.

### Regular table placement (#129)

On a top-level table of 256 or more cells, verify that the immutable TableMap
matches every rendered cell in strictly increasing order. Reuse the same
map for binary search in placement and direct slot lookup in layout_of.
Stale documents, nested, merged or irregular grids retain the previous paths.
See regular_table_lookup_agrees_with_resolution_and_skips_spans.

### Block marker lookup (#129)

The block walk records whether the document parent marks its children.
For table cells this is the actual row, even though the rendered parent is
the grid. Building an unmarked block no longer resolves its position from
the document root. Actual markers still compute their label, numbering,
depth and terminal width through the existing live selection-independent
path. See marker_presence_matches_document_parents_including_flattened_rows.

After an edit all of them are looked up again. The positions ascend, so one
walk over the document finds them, and only a row in view asks for its folding
button. Check `a_walk_finds_the_node_at_each_position`.

### Large table layout notifications (#129)

For large tables without saved column widths, the view can use the
validated map width without resolving every cell from the first row.
Explicit widths and malformed maps retain the original width lookup.
The gutter can use the existing current-document RegularGrid for an
exact cell or first block, with ordinary lookup elsewhere. Large grids
publish decoration revisions after the event batch under the original
owner. Frame, line and hit-test geometry still updates immediately.
See marker_lookup_preserves_table_and_document_boundaries and
large_grid_tracks_keep_explicit_widths_and_spans.

### System UI combining marks

Expose the existing extended-grapheme iterator as a hidden text helper
for the Windows adapter. It uses the editor's locked unicode-segmentation
dependency. No editor model, history, or offset conversion changes.

## Rich list presentation (#114, #236)

The optional RichEditorClasses fields ordered_list_style and loose_list_items
affect only the view. An ordered marker can cycle, show the numeric ancestor
path, or use decimal digits at each depth. Unordered ancestors are skipped.
The application supplies sorted item positions from the visible projection
for extra spacing after authored blank lines. No transaction, import, or
serialization code changes. Check numbered_marker_preserves_ordered_ancestors,
blank_list_gaps and rich_editor_trigger_and_reading_width on updates.

## Spotlight horizontal navigation (#235)

`command.rs` reports explicit vertical result navigation, binds non-repeating Right only when requested outside IME composition, and routes nested sheet keys while retaining the parent list and query. While a child is active the bound field stays read-only and ignores delayed edits, so returning keeps the original query, highlight and scroll position. See `spotlight_horizontal_*` and `spotlight_applies_arrow_and_enter_to_real_scoped_results`.

## Synthetic wheel attribution (#226)

On Windows the synthetic wheel sink can arm one bound scroll node. The source paint layer reports the exact offset consumed by its top expression to engine-thread state for that mount batch. No text, input, layout or event changes. See the Windows bound-scroll batch test.

## Markdown source delimiters

The source editor extends an adjacent backtick run without auto-inserting another closer. The mounted markdown_source_double_ticks tests cover typing, caret positions, history and persisted bytes. Selection wrapping and stepping over an existing closer retain precedence.

### Heading levels (#338)

`Token::Heading(level)` marks the text of a Markdown heading with its level,
1 to 6. Its color is `editor-syntax-heading-{level}`; a theme without it keeps
the keyword color, as before. Seven hashes, hashes without a blank behind
them, escaped hashes and code never get this token. The bundled grammar calls
heading text a keyword or knows the first two levels only, so the level comes
from the marker, also while the block context is not known yet. Selected
headings still use `editor-syntax-selected-keyword`. Check
`editor::highlight::markdown_source_tests`.

## Flat paragraph position updates (#129)

After the existing single-paragraph identity and shape checks, shift the
unchanged suffix by the exact node-size delta. When the prefix is shorter,
clear the reverse index and restore the prefix before adding the suffix.
This avoids one removal and one size query per trailing block on early edits.
No model, layout, selection or public API changes. Compare against full walk
with flat_paragraph_patch_matches_full_walk_and_rejects_moves and exercise
mounted RichEditor edits on a long document.

## Spotlight source-number slot (#260)

RichEditorApi::paragraph_number_slot exposes the mounted document inset only
when the current paragraph owns a projected number. It reuses the existing
anchor, source marks and first-text placement, including container blocks.
No new numbering, model changes, or editor writes. Exercise the mounted
writing_modes spotlight tests with wrapping, quotes and disabled numbers.

## Large unwrapped source files (#279)

When an unfolded, unwrapped buffer exceeds the eager measurement limit and
Ropey's line index agrees with the buffer, DisplayMap obtains line starts
from the rope. Only widths already measured need remapping on line edits.
Unicode line separators that Ropey treats differently, folds and wrapping
use explicit rows. Count non-LF separators by UTF-8 chunk during full
snapshot installation. Check the display tests and opt-in mounted
large_source_mount_resize_and_edit with the same build before and after.

## Markdown table hover

Share the hovered table/row lookup between an editor's cell backgrounds.
The memo belongs to the editor, so removing the first cell cannot detach
its observers. It follows the hovered cell, document and selection like
the grip overlay. No change to selection, geometry or pointer targeting.
Check table_header_fill_tests and large_table_hover_tracks_the_current_row.

## Horizontal document paint windows (#282)

An unwrapped, long, plain source row can paint a bounded fragment when
its script and its word boundaries permit it. The editor keeps the full
rope, coordinates, accessible row name and scroll width. Fragments are
positioned from the same cumulative advances used by hit testing and
selection. An active IME composition, bidi text, grapheme extensions,
tabs, syntax and decorated spans retain whole-row rendering. Check End,
type, delete and Home using single_line_reaches_last_word_and_returns_home,
and the overlap / hit tests in editor::display.

## Source link completion guard (#210)

EditorApi::present_guarded_completions pairs an application validity check
with a completion request ID. Recheck it before accepting any custom range
(mouse or keyboard). A stale response cannot replace a newer guard. The
ordinary completion API, selection mapping and undo transaction are unchanged.
Exercise the mounted reading_link_completion tests on changes to this path.

## Per-view reading position (#208)

EditorApi::observe_reading_top subscribes to the source viewport and
startup scroll acknowledgement, and to displayed text changes below the
top. RichEditorApi::observe_reading_top watches startup and scroll without
looking up visible geometry at the top. Neither operation changes a
selection or content.
The app follows edits with the Store's receipt mapping.

## Width feedback on ordinary source documents (#279)

An initial layout is mandatory. When the viewport feedback effect runs
again, preserve an existing explicit line table only if both states are
unwrapped, the current rope is the identical snapshot, no setting has
dirtied the layout, there are no folds and the row count agrees. Preserve
the reflow anchor and existing notifications. The direct index used above
20,000 lines keeps its original update path. Exercise both sides with
source_width_feedback_around_eager_threshold and the offscreen tail test.

For very long unbroken tokens the host may additionally provide
EditorTextWindow. The same unwrapped single-span rules apply. Require the
host's whole-row shape witness and an exact check of each paint fragment,
including both overscan margins. A rejected check returns the original
full row. The checker is scoped to one row and font. No data moves to the
buffer, input sink, selection, accessibility name or save path.

Revealing a source position or the primary caret only advances the text
revision when the reveal actually unfolds a row. Keep scrolling, anchoring
and selection handling as before. Check the source reveal and folded-row
workbench tests after rebasing.

## Restored Markdown table caret (#298)

The first layout of a mounted Markdown editor may already have a collapsed
text selection in a wide table. Use the measured cell and horizontal viewport
for one reveal. Only oversized cells require shaped caret geometry.
Preserve the document's vertical reading position. Selection changes, edits,
composition, an explicit reveal or a nonzero table offset supersede this
initial request. No session transaction or Markdown mapping changes.
See restored_table_caret_reveals_only_its_column_once_before_input.

When only the bottom of a final wrapped continuation remains, preserve the
following source line's viewport offset through font or width changes. This
keeps the visible break stable without persisting a scroll target (#208).

Expose the signed viewport row top from current editor layout and scroll
for source reading anchors. A newly transferred tab can receive its initial
scroll offset after the pointer geometry was measured (#309).

Measure the pending rich reading destination in the existing secondary block
window or a single offscreen text scope without moving the caret (#310).

## Rich editor input guard (#149, #330)

`EditorSession::set_input_guard` lets the application see each key, committed
text, paste, press and release before the mounted view reads the state for
it, and `Done` when the input is complete. The guard may change that state or
take the input. Without a guard nothing changes. A taken second click keeps
the caret of the first, because the first may have changed what is drawn
below the pointer. Texzi writes structural keys, text and pastes to its one
Markdown source there, so no rich document is built and mapped back. Exercise
`quiet_input_tests` on changes to `Rv::key`, `Rv::text`, `Rv::paste` and
`Rv::release`.

`PluginSpec::transform_copied_html` runs after the clipboard HTML of a copied
slice is written. Texzi adds the authored Markdown of the selection, so that
a paste into another draft keeps its spelling (#326, #328, #334, #335).

## Import of parsed Markdown (#129, #149)

`MarkdownFormat::import_mdast` reads blocks that the application parsed
already, with the same reader as `parse`. Each block is no longer written out
and parsed again, which lost the context that decides tab-indented items.

## Checks of a changed document (#129, #226)

`EditorState` checks a new document against the schema for every transaction.
Nodes never change, so `Node::check_since` takes the ones that the document
before has as well and checks only the new ones, with everything above them.
Before, each key read all nodes of the document, and once more where the
application makes a state of its own beside the one in the view: that one can
say with `EditorStateConfig::doc_like` where its nodes come from. Check
`a_check_beside_a_valid_document_finds_what_a_complete_one_finds`.

## Source shown at the caret (#330)

Decorations can draw what a Markdown source shows around the caret without
changing the document: `data-draw` on an inline decoration draws one UTF-16
unit in place of each character, a widget's spec may have a `text`, and a
node decoration may carry `data-marker` for a list item and `data-bar`,
`data-bar-gap` and `data-label` for a textblock. Bar and label are absolute
and take no pointer events, so the text keeps its place. Offsets in the
shaped text are mapped by the existing runs. Check
`quiet_input_tests::live_blocks` and `reading_column_tests::mark_reach`.

The pieces of a text are cut in one pass. Before, each one was counted from the
start of the text, which is the square of a long text with many decorations.
Check `many_cuts_give_the_same_pieces_as_one_at_a_time`.

Each mounted block hears of its own decorations only (`Rv::watch_marks`), and
the decorations of its text count from its own start. Before, a single
decoration made every block look at all of them after every edit, which is one
view per cell in a table. A composition still uses document positions. The
decorations are handed out when the view is made, after each change and when a
fold opens, because folded text has no place until then. Check
`reading_column_tests::mark_reach`.

`EditorSession::folded` tells the application what the view has folded, as
positions of the current document. The view keeps folded text out of the edits
that it makes, or unfolds first. An application that writes an edit itself has
to look here before. Check
`outline_fold_tests::an_edit_of_the_source_never_takes_folded_text_along`.

`EditorSession::set_block_footer` gives the application the value of a node
decoration's `data-footer` and draws what it returns below the block's text.
It takes room in the block and passes pointers through. The view stays while
the value does, so typing beside it does not load a picture again. Without the
attribute nothing changes. Check
`a_picture_stays_in_view_below_its_open_source`.

## Pointer during a composition (#330)

What an input method composes goes where it was begun. Until it is done, a
press, a drag, a long press, dropped text, a block handle and a check box
change neither the selection nor the document (`Rv::pointer_rests`), and a
gesture that was under way when it began is dropped, with the line that showed
where a dragged row or column would go. The press still keeps the focus. Before,
a press in another paragraph moved the caret, and the committed text went there.
Check `composing::a_press_while_an_input_method_composes_moves_nothing` and
`composing::a_table_drag_that_an_input_method_ends_leaves_no_line_behind`.

## A cut waits for the clipboard (#330)

Another program can hold the clipboard, which then refuses a text. `Rv::cut`
deletes the selection when the clipboard answered that it has it, as the source
editor does on Windows. A platform that cannot tell counts as one that took it.
`InputEvent::Cut` and `InputEvent::CutWritten` let the host say whether the same
is still selected, because it can show that place in another way by then. Without
a host the document and the selection are compared. Before, the text was deleted
at once. A host that also cuts by itself has to tell its own answers from these.
Check `outline_fold_tests::a_cut_deletes_nothing_until_the_clipboard_has_it` and
`a_cut_never_goes_by_the_answer_to_another_one`.
