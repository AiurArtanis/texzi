# Maintaining the Markdown core

Texzi keeps the author's Markdown in the document Store. A rich view is an editable interpretation of a particular Store revision. The spelling of `A&amp;B`, `A&#38;B` and `A\&B` matters even when the view shows the same text. Replacing the final letter must leave all preceding bytes intact, including after save, Undo and Redo.

## Editing at several rich text positions

Place the first caret or select text normally. **Alt+click** adds a caret and makes it primary. **Alt+Shift+click** moves that primary range's other end. Repeat to mix carets and selections across paragraphs, headings and list items. **Esc** keeps the primary selection alone. The gestures apply to editable text in one rich pane. Table rectangles and the block-selection gesture retain their original bindings.

A text input replaces every selected range and inserts at every empty caret. Backspace and Delete remove selections or a single adjacent grapheme for each caret. The Store’s selection normalization collapses duplicate positions, joins overlapping selections and keeps adjacent nonempty selections separate. Each action has one history entry. Undo restores the directed ranges. A rich-to-source round trip can preserve the ranges while their source selection and revision still match.

The adapter takes all ranges from the same projection, checks the descending NSH steps, validates the complete Markdown interpretation and submits one set of original byte spans. If any member needs a block join, crosses a structural boundary or has no unambiguous spelling, the edit is rejected as a whole. This path covers text-only paragraphs and headings, including paragraphs within lists. Use a single selection for structural commands, rich paste and embedded objects.

For a focused regression run, filter the Windows workbench tests on `outline_fold_tests::multi_input` with `--test-threads=1 --nocapture`. Set `TEXZI_OUTLINE_RECEIPTS` to a new directory for the opening files and each saved, undone and redone file. These tests use the mounted Windows text layout and Core events. They do not send desktop input.

## Ownership

| Responsibility | Entry point | Invariant |
| --- | --- | --- |
| File encoding, BOM, line endings, dirty state, history and view epochs | [Document Store](../../crates/texzi-document/src/lib.rs) | The Store is the only component that publishes a document edit. |
| Immutable reads | [NativeView](../../crates/texzi-app/src/editor_owner.rs) and [AnalysisSnapshot](../../crates/texzi-markdown/src/analysis.rs) | Sibling views obtain one current snapshot from their owning Store. A worker can complete an older snapshot without replacing the current one. |
| Query dialects | [Facade](../../crates/texzi-markdown/src/lib.rs), [outline](../../crates/texzi-markdown/src/outline.rs), [Wiki](../../crates/texzi-markdown/src/wiki.rs) | Both allow GFM, front matter and display math. Wiki also recognizes inline math. Keep outline truncation and limits observable. |
| Coordinates and presentation | [Mapping](../../crates/texzi-markdown/src/mapping.rs), [rendered text](../../crates/texzi-markdown/src/rendered.rs) | Logical UTF-8 offsets are measured after decoding. UTF-16 offsets in a mapped block are local to that block. The host supplies structural positions and visible leaves. |
| Authored syntax | [Spelling](../../crates/texzi-markdown/src/spelling.rs), [lists](../../crates/texzi-markdown/src/list.rs), [definitions](../../crates/texzi-markdown/src/references.rs), [splice](../../crates/texzi-markdown/src/splice.rs) | Preserve original tokens and caller-specific key rules. Membership of a selected range and ownership of a paired HTML tag require separate evidence. |
| Structural editing | [Edit rules](../../crates/texzi-markdown/src/edit/mod.rs) for Enter, soft breaks, Backspace, Delete, indenting, blank lines, paste and copy | Each command reads the source and returns one plan of byte edits with the caret after them, or declines. It never writes a block that the command does not touch. |
| Typing and clipboard rules | [Line leaders and delimiters](../../crates/texzi-markdown/src/typing.rs), [CJK spacing](../../crates/texzi-markdown/src/spacing.rs), [formulas](../../crates/texzi-markdown/src/formula.rs), [clipboard HTML](../../crates/texzi-markdown/src/html.rs) | A line that was turned into Markdown must read back as the same text and styles. Otherwise the caller keeps its own way. |
| Source at the caret | [Focus in the projection](../../crates/texzi-app/src/rich_projection/focus.rs), [guard and placement](../../crates/texzi-app/src/rich_owner/live.rs), [marks](../../crates/texzi-app/src/rich_owner/live_marks.rs) | One leaf shows its source and every other block stays rendered. Moving the caret writes nothing and adds no history. |
| Editing | [NSH adapter](../../crates/texzi-app/src/markdown_adapter.rs), [proposal](../../crates/texzi-markdown/src/change.rs), [submission](../../crates/texzi-app/src/rich_owner/prepared.rs) | Bind proposals to the invoking instance, view, revision and view epoch. Compare the original source, the replacement, and the actual Store receipt. |

The core uses a read-only Rope snapshot and borrowed text. Windows, NSH, resource access, the system clipboard, IME, layout and focus remain in the application. Since 0.8.0 no part of Quiet.md is built. The [recorded comparison](../../experiments/quiet-input/README.md#replaying-the-historical-quiet-comparison) runs against an external checkout. The [component compatibility record](component-compatibility.md) documents the retained dependencies and port gates.

## The place at the caret

`Projection` holds the rendered document and, while live source is on, one `Focus`: the smallest leaf at the caret. A paragraph, a heading, one list item, one table cell, a code block with its fences, a whole table row on request, or a blank line can be shown this way. The leaf's text is its exact source range, so each shown character maps to its own bytes. Everything outside the leaf keeps its rendered nodes and its mapping.

1. An input guard sees each key, text, paste and pointer event before the rich editor does. It turns the event into a source edit through the rules in `edit`, or lets the editor handle it in the rendered state. After the event it chooses the leaf again.
2. Typed text in the leaf goes into the source as it is. Without a pause of 900 ms it is one history entry for each word, and a blank begins the next one, in the source view as well. A line leader, a closing pair or an added space is an entry of its own, so one Undo takes back only the change that was not typed. A copy is the rendered text with its styles where that stands for the selection. A part of an address, of a formula or of the markup exists only here and is copied as it is spelled. A cut deletes what the Backspace key deletes, but not before the clipboard has the text: another program can hold it. A paste goes to the byte at which a typed letter would go, inside of markup as plain characters. A request that waits for the clipboard is tied to the Store's selection, because the display can change until the answer comes. A list that is only shown as it is written, such as `- - a`, still follows the rules of items for Enter and Tab.
3. Commands that work on rendered text first put the leaf back, run, and then choose the leaf again. A selection over several blocks has no active leaf. A place that only this display has, such as inside a rule or on a spare blank line, lends its caret to a neighbour there. Keys and commands that would then change the neighbour are refused.
4. During composition the leaf stays fixed, and the pointer moves neither the caret nor a block ([guard in the view](../../vendor/nsh-base/TEXZI-PATCH.md)). The composition is committed once, where it was begun.
5. A position belongs either to the shown document or to the rendered one. Code that works on rendered positions, such as a list or table command, runs in `ModeGate::plain_context` or reads `Projection::plain_doc`. Do not mix the two.
6. A position that outlives a caret move counts in the rendered document. Find results, saved reading places, bookmarks and folds are stored that way. `Projection::shown_ranges` and `plain_ranges` convert them by their bytes when they are drawn, `shown_block` and `plain_block` do so for the start of a block.
7. An image or a formula alone in its paragraph is an object, and so is a [Mermaid diagram](../../crates/texzi-app/src/rich_owner/diagrams.rs). The first press or an arrow key selects it. Enter, a second press and the button of a diagram open the source in place, through one check of the revision and the block. Pictures of an open leaf stay in view below it ([previews](../../crates/texzi-app/src/rich_images.rs)). Nothing is fetched from a remote address for them.
8. A diagram with a mistake keeps its last good picture as long as it is the same block in the same colours and of the same kind. [Which block is which](../../crates/texzi-app/src/rich_projection/identity.rs) goes through every edit around it and inside of it. A deleted block, one that was written over as a whole or between its fences, and every doubtful case start anew.
9. A byte means nothing without the text that it counts. What the user opened by hand, a table row or an image, is therefore kept in the projection. The next projection finds it again in its own source, or drops it. A note beside the projection needs the Store's state token.
10. Two texts do not tell what happened between them: the next row can read like the one that went, and a new diagram can begin and end like the old one. Whatever has to stay the same thing is followed through the ranges that the Store's receipts name ([rewrites](../../crates/texzi-app/src/editor_owner/rewrites.rs)), one edit after the other, also for a view that missed some. That the text reads the same again is no proof: edits can lead back to it with another row where the old one was. All edits of one step count together, so a diagram is another one as soon as they leave nothing of it but blanks. A receipt has the selection that was written over as well, since an edit can be cut down to what differs. Only the user of the view itself can write a whole row anew and keep it open. What nobody can tell is closed.
11. A paragraph can have thousands of lines. Each sign drawn in it, such as the one for a line end, is a piece of its own for the text engine, which takes the square of their number. The [marks](../../crates/texzi-app/src/rich_owner/live_marks.rs) are therefore drawn around the caret, at least 128 on either side. Measure a new kind of mark in a paragraph of 4,000 lines.

## One table cell

Whatever is typed, composed, pasted or deleted in one cell goes through [cell](../../crates/texzi-markdown/src/edit/cell.rs). The backslashes in front of a bar decide whether the cell ends there, so it counts them on both sides of the edit:

- A bar becomes `\|`. A deletion key next to it takes both characters.
- A backslash at the end of the text gets a blank behind it, or it would take the closing bar along. A row without a bar at one of its ends gets one if its first or last cell needs it.
- The row is read again with the heading and the alignments. Every other cell and every bar has to be where it was. If no spelling does that, nothing is written, and the reader is offered the source of the row, where a bar is what it is. A paste ends in the same way, and no other handler gets to see it. The same offer follows a paste that wrote bars as text, whichever way it took and however many bars went. What was written decides: an HTML copy can come without any text, or with another one. An offer is for one row and one text: it opens that row from wherever the caret is, and nothing after another edit. It also belongs to one editor: going to another pane, tab, view or page withdraws it, and a press that comes too late changes neither text, history nor focus.
- A comment in front of a table says that it has no heading. Its first row comes behind that line.

`tests/cells.rs` tries every small row, range and text against the parser alone.

## Lines without text

[Blank lines](../../crates/texzi-markdown/src/edit/gap.rs) are places of their own. Each Enter there adds one and each Backspace takes one. On the last empty line of a quote, Enter leaves the innermost quote instead. Backspace on the first line of a quote takes its marker away.

Shift+Enter writes one line break ([split](../../crates/texzi-markdown/src/edit/split.rs)). Behind a text the new line has none yet, so the view notes it as open, by the Store's state token and the caret. What is typed or pasted there goes on with that text. Backspace takes the break back, and Enter acts as it does behind the text. A line of a paragraph whose last character went is open as well. The note is only a reading of the same bytes: another view or a reopened file sees a blank line.

An empty quote, a lone `#` or a rule has no text to find it by. `displayed` in the focus module takes the one with the same number among the blocks of its kind, and gives up if the numbers of both trees differ. A marker alone is shown as text until a space follows. This also holds below a list that it would continue, so that `---` and `**bold**` can be typed there.

## Selections over several blocks

Delete, typing, Enter, cutting and pasting over a selection from one text into another join both ends in one plan ([span](../../crates/texzi-markdown/src/edit/span.rs)). A line or an item without text can be an end as well. What was left of the last block's containers moves to where the joined text is. Between one-line blocks in the same kinds of containers the rendered text deletes first, because it knows whole items and keeps folded sections. Where it finds no way, the same rule follows.

The plan is used only if a new parse has the expected blocks, and every mark, link and code span on both sides is still there. An end inside a table, code, a diagram or a raw block refuses the command with a reason. Two things are never taken along: what the view has folded ([`EditorSession::folded`](../../vendor/nsh-base/TEXZI-PATCH.md)), and a raw block such as a link definition between the ends. The rendered text decides about those and says why.

A selection with an end on a row that only the live display has keeps that row in view. If the view cannot show a selection of the Store at all, Backspace, Delete and Enter are refused instead of working at the visible caret.

### One text and the next

Backspace at the start of a text and Delete at its end first take away what sets the text apart: an empty row, the marker of an item, the quote around it. Then both texts become one. The rendered text joins two paragraphs or two items by itself. Where it finds no way, as inside a quote, in a further paragraph of an item or beside a text of several lines, `edit::join` takes the range between both texts as a selection and applies the rule above. Blanks at the end of the upper text stay. The rendered text does not have them, so `run` joins there before it is asked.

## Copy and paste

An ordinary copy carries the exact Markdown of the selection in an attribute of its HTML. A paste in Texzi uses that, other programs ignore it. [clip](../../crates/texzi-markdown/src/edit/clip.rs) decides what the selection is worth on its own.

- A container around both ends stays behind with its prefix on every line. A quote, item, heading or fence that the selection begins in and leaves comes along with its markers.
- The clip is read again before it is used. If its first block is no longer what it was, or if it is code or rows without a header, the attribute is left out and the editor's own fragment is pasted.
- Plain text goes in like in the source view, so one line of it continues the line it lands in. Rendered content keeps its blocks apart: a single heading or item gets a line of its own, and code that was cut inside is closed. A whole heading beside other text is only its text.
- Ctrl+Shift+V pastes characters. Each line is a paragraph, an empty line an empty one, and blanks stay as they are. The first one is an entity where it would make another block: code in front of a paragraph, or an item or a heading behind a dash, a number or a hash. `edit::paste_letters` accepts nothing but paragraphs in the same containers, and every character has to be shown as text where it is. Otherwise the rendered text writes the paste, because it knows the whole paragraph. Only two places take characters without that check: a line without text, and a block that is shown as it is written, as long as all of it still shows.

## Adding a query

1. Choose the dialect and the owner of the result. The two fixed dialects have separate lazy results. A new configurable dialect will need an explicit configuration identity and invalidation tests before it can reuse either slot.
2. Distinguish unavailable, over-budget and failure from a valid empty result. Keep display-only interpretations such as folded content and literal footnotes in their corresponding view or projection. Resolve local resources using the current document path.
3. Simulate sibling edits, Undo and reopening an identical document. A pending Wiki jump also expires when the user leaves its pane and returns or directs focus elsewhere. An older completed query may still be read through its captured handle. It must never publish onto the new document.
4. Check the resolved dependency graph for every target. The document and search crates do not need a dependency on the editor or this core.

## Adding a write path

1. Preserve the origin, pre-edit selection direction, original source and any appended steps. An explicit command that claims an intent can reject it. Treat that rejection as final.
2. Derive the allowed source span independently of the proposed edits. A cursor can navigate an ambiguous edge even when that edge cannot authorize a write. Never round a split surrogate, a partial entity or an object interior into an editable range.
3. Propose sorted edits against the old text. Verify bytes between every pair of edits and after the last edit. For a plain mark operation only its opening and closing boundaries may be writable. A typed equation may also own a preceding dollar token when the input metadata witnesses its spelling and the target tree verifies.
4. Recheck the source and owner immediately before submission. If a receipt is unexpected, reread the accepted Store state without resubmitting. An edit that fails says whether the Store has it (`Unfinished` in [submission](../../crates/texzi-app/src/rich_owner/prepared.rs)): only what was never submitted may go to another handler. While composition is active, defer any rebuild that would replace the input object. Automatic formatting may fail after typing succeeded. Preserve the accepted characters, their history and any newer selection.
5. Reopen saved output in a separate projection. Check the exact file, selection endpoints, Undo/Redo and matching follower views. Include one unsupported or stale case whose body and history stay unchanged.

The generic preparation contract currently covers independently scoped text edits, plain mark insertion, specific rule input and witnessed typed equations. Special commands and structural operations continue to verify their own targets in [the projection adapter](../../crates/texzi-app/src/rich_projection.rs). Extending a scope requires a new acceptance case. A wider parse never grants a wider write.

## Invalidation and cost

[BlockEdit](../../crates/texzi-markdown/src/incremental.rs) accepts isolated literal paragraphs and word-interior edits in a restricted set of complete lists, block quotes and tables. The [adapter](../../crates/texzi-app/src/rich_projection/plain_insert.rs) imports the entire edited block, checks its caret and compares all sibling nodes to the actual requested tree. Unchanged following blocks can retain their [unit buffers](../../crates/texzi-markdown/src/mapping/shared.rs) across an offset shift. Consumers requesting an absolute slice can still cause materialization.

For a document consisting of one ordinary GFM table, a [word insertion](../../crates/texzi-app/src/rich_projection/plain_insert/table_word.rs) into an unmarked run beside other inline runs can use a [body row](../../crates/texzi-markdown/src/incremental/table_row.rs) as the import scope. This requires explicit outer pipes, the original header and alignment, and independent imports matching the old and new row. The old row's complete text mapping must match and every other row must agree with the requested tree. The adapter rebuilds the row mapping and translates the suffix in UTF-8 bytes and UTF-16 units. This still scans the table and copies the source and mapping buffer. Ambiguous positions, markup edits, references, escapes and other unsupported contexts retain the existing fallback.

For a container, both unchanged neighbours must be letters in one unmarked text paragraph. The word interior can also contain a single edit of an ASCII letter with combining diacritics (U+0300–U+036F except U+034F). Non-ASCII container changes require complete grapheme boundaries on both sides before and after the edit. The source keeps its original Unicode spelling. The local planner allows only the punctuation associated with that container. It checks the root kind, its entire byte extent, and the requested document. The old cell and list witnesses belong to the old block. Replace them with the edited block and preserve the local coordinates of all unchanged blocks. Empty list anchors are collected at import from the compatible tree. Only a list that has an empty paragraph and a formula or a footnote of its own is read once more, and alone. [Container comparisons](../../crates/texzi-app/src/rich_projection/plain_insert/container_tests.rs) warm the empty anchors first, alternate positive and negative shifts, then compare every position with a new projection.

A change touching container structure, syntax, global references or uncertain boundaries uses the established structural or full projection checks. The implementation makes no assumption that every use of a definition follows it in the file. The [global dependency fixture](../../crates/texzi-app/src/rich_projection/dependency_invalidation_tests.rs) checks an earlier paragraph, a table and a later paragraph after a source edit, then indents a list and reverses both operations from different views.

[Projection::follow](../../crates/texzi-app/src/rich_projection/local_parse.rs) serves every other change: typed source, structural keys, pastes, Undo and edits from another view. It gives the parser the changed blocks with one unchanged neighbour on each side. If both neighbours come out as they were, the remaining blocks keep their nodes and only move. Otherwise the window grows, and after four attempts the whole document is read. Footnotes, changed definitions and properties at the top always take the complete import. This relies on the parser reading a block the same way wherever it stands behind a blank line, which the [local parser corrections](../../vendor/markdown/TEXZI-PATCH.md) established. In tests each followed change up to 60,000 bytes is compared with a complete import. The ignored `many_generated_edits_agree_with_a_complete_import` does so for 48,000 generated documents and as many tables in two minutes. Run it after any change to the parser.

A local edit still checks the other blocks, builds a new edited block and can assemble the whole logical source. A document containing one very large paragraph incurs a full paragraph import. See the [replayable work probe](../../experiments/markdown-core/README.md) for the measured boundaries.

A table is one block. Its rows below the heading do not depend on each other, so a change inside one of them reads this row and the two lines at the top. The row has to come out as it was before the change. The other rows keep their nodes, their places and their known empty cells. The whole table is read again if the row has no pipe at one of its ends, if it contains a `[`, whose target can be defined elsewhere, or if the table has a text or an object without a known place. The place at the caret reads its own row in the same way. Empty cells are looked up only if the table has one.

What a view asks about the links of a text is kept [for each block](../../crates/texzi-app/src/rich_projection/block_links.rs). A block is read again only if its text, the definitions of the document or the line around it that decide its reading have changed. The definitions are one shared text for all blocks and for every projection in which they stay the same. A block only keeps their number, so that its memory does not grow with them. If a definition can be inside of another block, the complete text is read as before. The hints on links are kept in the same way, so a block that only moves is not looked through. In tests each answer up to 60,000 bytes is compared with a complete reading.

A paragraph beyond 65,536 characters without any markup is shown as it is written anyway. It has no place of its own, so that a key does not read it.

[markdown_editing_work.py](../../scripts/markdown_editing_work.py) measures what one key costs in the whole workbench: time, bytes read again, texts shaped again and changes sent to a window. It keeps every round with the hashes of the samples and compares two builds. See [Windows performance](../../scripts/windows-performance.md).

After parsing, a paragraph with one unmarked text run can [bind directly](../../crates/texzi-markdown/src/mapping.rs) when the parser span, decoded text and rendered run agree byte for byte. The mapper builds the final UTF-8 to UTF-16 ranges without a second range buffer. Possible escapes, entities, line breaks and split runs still use the general decoder. The general decoder goes through a leaf once, line by line, without a call for each line: a draft can have one paragraph of any length. A single leaf that it cannot read back leaves its whole block without positions, a complete list included, and no caret can be there. Test each new spelling in a quote and in an item, also at the start of a wrapped line (`every_spelling_of_a_text_has_its_places`). An edit whose caret could only be shown beside another text is refused before the write ([check](../../crates/texzi-app/src/rich_owner/structure.rs)). This does not change the import scope. The opt-in `single_paragraph_preserves_the_full_map_on_insert_and_erase` test compares every unit with the general decoder and checks Store history at three edit sites.

## Checks and rollback

Run the component tests in a Windows development environment with the locked toolchain and dependencies. The pure Rust library and its integration tests can also run independently.

```powershell
cargo test -p texzi-markdown --locked
cargo tree -p texzi-markdown --locked --all-features --target all -e normal,build,dev
cargo test -p texzi-app --bin texzi-app --locked -- core_contract_tests dependency_invalidation_tests rich_owner::prepared::tests rich_thumb_tests::markdown_composition --test-threads=1
cargo fmt --all -- --check
```

The unfiltered `cargo test --workspace --locked -- --test-threads=1` includes [Explorer integration tests](../../crates/texzi-app/src/explorer_menu.rs) that create and remove real registry entries under the current user's `HKEY_CURRENT_USER` (HKCU). Redirecting profile or temporary directories does not isolate that registry hive.

For the isolated Windows regression, use a private build target, profile and scratch paths with dependencies already cached. Run this PowerShell command to exclude the five registry cases. Report filtered and ignored tests separately. The filters apply only to this invocation.

```powershell
cargo test --workspace --no-fail-fast --offline --locked -j1 -- --test-threads=1 `
    --skip repairs_both_explorer_verbs_and_removes_only_owned_entries `
    --skip detects_hidden_explorer_verbs_and_repairs_only_the_current_package `
    --skip legacy_verbatim_commands_for_this_executable_need_repair `
    --skip missing_shell_target_at_install_leaves_existing_registrations_untouched `
    --skip registry_install_preflight_reports_the_first_native_read_error
```

The [mounted regression guide](../../experiments/markdown-core/qa-regression/README.md) and [coverage matrix](../../experiments/markdown-core/qa-regression/coverage.md) track syntax, editing, history and protected cases. On Windows, build the test executable from the same checkout as the fixtures. Run the following in PowerShell 7 from the repository root. Choose a new absolute output path outside the checkout.

```powershell
$events = cargo test -p texzi-app --bin texzi-app --no-run --locked -j1 --message-format=json-render-diagnostics
if ($LASTEXITCODE) { throw 'Workbench test build failed' }
$tests = @($events | ForEach-Object { $_ | ConvertFrom-Json -AsHashtable } |
    Where-Object { $_.reason -eq 'compiler-artifact' -and $_.profile.test -and
        $_.target.name -eq 'texzi-app' -and $_.target.kind -contains 'bin' -and $_.executable })
if ($tests.Count -ne 1) { throw 'Expected one workbench test executable' }
$exe = $tests[0].executable
$sha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
$out = Read-Host 'New absolute regression output directory'
if (![IO.Path]::IsPathFullyQualified($out) -or (Test-Path -LiteralPath $out)) { throw 'Choose a fresh path' }
python -I -B -X utf8 experiments/markdown-core/qa-regression/run.py --exe $exe --sha $sha --out $out
$LASTEXITCODE
```

Keep the digest with the report and read the exit code using the guide. Code 3 leaves historical observations open.

If an unselected byte changes, a stale reply publishes or a composition loses its input object, preserve the failing source, transaction and last accepted revision. Revert the affected layer with its dependent adapter changes on a separate branch and replay the failing vector. For a full comparison use the original application with the baseline probes in `9a3ae627`. For a coordinate or paragraph issue isolate the commits adding the local edit class and shared unit buffers before changing the importer. No file-format or history migration is required.
