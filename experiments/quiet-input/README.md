# Replaying Markdown input in Texzi

The current port uses Quiet’s Markdown editing code from [v0.2.1, `a3a866c4`](https://github.com/s1dashu/quiet-md/tree/a3a866c4aa0c1e43437369b64827ec8c6ae1c52e). The normal rich editor calls the vendored core for supported editing operations. Texzi maps the resulting edit to its document Store, which owns file writes and undo. Upstream copyright, MIT terms and selected dependencies are recorded in [vendor/quiet-core/NOTICE](../../vendor/quiet-core/NOTICE).

## Reproduce on Windows x64

Install the Windows x64 Rust, C++ and SDK prerequisites listed in the [repository build guide](../../README.md#从源码构建). The matrix uses Python 3.11 or newer. The historical Quiet comparison below uses Python 3.12 or newer. Run the following command at the repository root. The output directory must be new.

```powershell
python experiments/quiet-input/run-matrix.py --cases experiments/quiet-input/parity-input.json --out "$env:TEMP/texzi-priority-01"
```

The runner builds the locked, optimized `texzi-app` test binary and finds its exact path in Cargo’s JSON output. It opens each synthetic document through `NativeView`, drives the mounted rich editor and checks its live model, saved file, freshly reopened document and undo/redo stages. A recorded mixed-ending seed runs as authored. Other priority cases run once with LF and once with CRLF. Pass `--exe <test-executable>` to repeat against a fixed harness. The packaged GUI and CLI are separate executables.

The evidence directory contains the original fixture bytes, a `summary.json` with SHA-256 identities, `rows.ndjson` with per-stage digests, and a subdirectory for each case with both original process streams. Exit zero requires all selected rows to pass. The normal Windows CI test run executes the named priority regressions without this Python driver. To run those CI assertions directly, use `cargo test --release --locked -j1 -p texzi-app --bin texzi-app quiet_input_tests::parity -- --test-threads=1 --nocapture`.

For the larger comparison across Markdown constructs and actions, use the [checked-in syntax corpus](syntax-actions.json). This example tests typing inside bold text. Omit both filters for the complete action survey.

```powershell
python experiments/quiet-input/run-matrix.py --cases experiments/quiet-input/syntax-actions.json --out "$env:TEMP/texzi-syntax-01" --id MD03-bold-star --branch type
```

The syntax survey reports exact outcomes, rejected edits with unchanged state, unavailable bindings, unmapped positions and mismatches. Its exploratory fixture is ignored by default in Cargo; a nonzero result warrants inspection of the row and its original logs. In particular, the Enter and Shift+Enter survey rows check element editing, history and reopen consistency. The named priority tests use explicit expectations for structural transitions and original file bytes.

The harness delivers focused key commands, text, paste and composition events through NSH Core. Native keyboard dispatch, installed Windows IMEs, the OS clipboard, pointer targeting and time to display require their own app-level checks. The matrix excludes the `pointer-edit` action.

### Reproduce source-preservation regressions

Run these commands at the same repository root. Each filter runs named Windows component tests against the real editor and Store.

| What the check exercises | Cargo test filter |
| --- | --- |
| Enter and Shift+Enter inside a Wiki alias, exact authored link spelling after save and Undo/Redo, Markdown clipboard payload | `wiki_projection::spelling_tests` |
| Ordinary rich copy into a second document, including a partial Wiki alias and an explicitly authored link with the same destination | `wiki_transfer` |
| Resizing an existing or unsized regular or Wiki image, preserving the original PNG, authored title, height and neighboring images across Undo and Redo | `image_width` |
| A named document's ordinary, reference and Wiki PDF links, including a changed document path | `wiki::tests::relative_pdf` |
| Rendering relative Wiki images from two directories and dragging two image tokens without changing their spelling | `wiki_picture_tests` |
| Ctrl+drag to select complete blocks in either direction, add a paragraph at a valid gap, or reuse an existing trailing paragraph | `drag_readonly::pointer_contract` |
| Moving a folded section or a list item between lists and preserving source bytes | `drag_readonly::sections` |
| Moving selected whole table rows or columns in both directions, including authored cell padding, header markers, primary cell and undo history | `table_group_move` |
| Undoing a rectangle replacement and immediately editing the original cell selection again | `undo_after_typing_over_cells` |

For example, run `cargo test --locked -j1 -p texzi-app --bin texzi-app wiki_projection::spelling_tests -- --test-threads=1 --nocapture`. Check that Cargo reports at least one test run. The PDF fixture uses real local files and intercepts the platform open request inside the test Core. The image and drag fixtures use local bitmap decoding and mounted component geometry. Native-window pointer delivery and the system PDF viewer require separate evidence.

## Compare two mounted editors

Use the same checked-in corpus on each revision. Point `--exe` at each revision's Texzi test executable. The [text break cases](../../crates/texzi-app/src/rich_projection/text_breaks/cases.json) check the author's exact delimiters and line endings. The [divider history cases](../../crates/texzi-app/src/rich_owner/divider_history.json) also check the selection before the next edit. For either corpus, run the following at the repository root with fresh output directories.

```powershell
$cases = "crates/texzi-app/src/rich_owner/divider_history.json"
$root = Join-Path $env:TEMP "texzi-divider-comparison-01"
python experiments/quiet-input/run-matrix.py --cases $cases --exe $beforeExe --out "$root/before"
python experiments/quiet-input/run-matrix.py --cases $cases --exe $afterExe --out "$root/after"
python experiments/quiet-input/compare-matrix.py --before "$root/before" --after "$root/after" --out "$root/delta"
```

The comparison accepts complete runs with failing assertions. It checks the corpus hash, matching case, level, line ending and action sets, and each recorded file digest against the original process log. `summary.json` counts outcome transitions and changes in opening state, any state, disk checkpoints and exit codes separately. `pairs.ndjson` lists the changed stages and links each side to the original receipt by directory name. Inspect the corresponding `stderr.log` for the full editor state. The comparison exits successfully when it can pair and validate the evidence. Check each runner's exit status and inspect changed rows before accepting a fix.

## Historical experiment and timing

The archived **v0.5.0-exp** release used editing rules written in Texzi. At that revision Quiet ran as an external comparison. Markdown fixes, regression tests and Windows packages are now maintained on the main product line. The [25 historical scenarios](cases.json) and [v0.4.3 comparison](v050-sync.md) retain their original revisions and expected outputs. A `|` or `‹…›` in that historical corpus marks the caret or selection. The runner removes those markers before creating a file.

To replay those 25 scenarios against the current mounted editor and Store, run the following at the repository root:

```powershell
python experiments/quiet-input/run-matrix.py --cases experiments/quiet-input/cases.json --out "$env:TEMP/texzi-historical-01"
```

This runs each case with LF and CRLF. Each row records the disk bytes and SHA-256 for the seed, the edited save, the first Undo save and the fully restored save. Some input rules have two history entries. The first Undo then removes the structural conversion and the next removes the input. The test reopens the saved file at each edit or Undo checkpoint and compares its parsed document to the editor state.

For repeated timing, pass the optimized test executable printed by Cargo to `sample-events.ps1`, along with a fresh output directory. Use a machine with an available measurement slot. The script retains the warm-up separately, checks for compiler processes throughout each round, and saves the raw per-event durations. The summary describes the final input event in each sequence. Dispatch ends when the component event returns. The second interval ends after one component-task drain and Core commit. File setup, save and reload are outside these intervals. Neither interval measures Win32 TSF, a swap-chain Present or display latency.

## Replaying the historical Quiet comparison

`run_quiet_oracle.py` keeps its original Quiet revision, [`5c2b7875`](https://github.com/s1dashu/quiet-md/tree/5c2b7875bf888d6fa41d6b8306cd0bb0a640e296). Supply a Quiet checkout containing that Git object and a new external output directory. A populated Cargo cache permits an offline build.

```powershell
python experiments/quiet-input/run_quiet_oracle.py <quiet-checkout> <new-external-directory> --offline
```

The runner extracts the pinned core, verifies its dependencies against the upstream lockfile and writes `oracle.ndjson`. Each row records the initial block kind, the edited file, its first Undo file and whether undoing all steps restored the original. Those observations belong to that historical core. The new port uses the official v0.2.1 tag and preserves separate receipts for mounted Texzi, the upstream core and installed-app observations.
