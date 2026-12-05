# Quiet Markdown input experiment

**Archived branch.** Use [Texzi main](https://github.com/AiurArtanis/texzi/tree/main) for maintained builds and Quiet Markdown editing. The final standalone experiment is [v0.5.0-exp](https://github.com/AiurArtanis/texzi/releases/tag/v0.5.0-exp) at [d30c1d0](https://github.com/AiurArtanis/texzi/commit/d30c1d0eb4489ec22e92724aa45df34f74538471). The cases and commands below document the historical comparison.

The [v0.4.3 comparison and v0.5.0 integration boundaries](v050-sync.md) cover heading limits and literal closing fences inside code.

The shared cases in [cases.json](cases.json) exercise opening Markdown, placing a caret or selection, editing, saving, reopening and undoing. The two runners use the same source bytes in both LF and CRLF. The `|` and `‹…›` characters in the case definitions mark caret and selection positions. They are removed before creating the files.

## Texzi on Windows x64

The Windows Rust test mounts a RichEditor and opens a temporary file through NativeView. It focuses the editor sink, delivers text or composition events to that node, and matches Enter and Backspace against the mounted editor's focused Windows keymap. A paste delivers a PasteEvent to that same sink. Every change passes through the application's real RichOwner and document Store.

With the project's Rust toolchain configured, run the following commands from the workspace.

```powershell
cargo test --release --locked -j1 -p texzi-app --bin texzi-app quiet_input_tests -- --test-threads=1 --nocapture
```

The tests check the source/rich round-trip, the complete saved file, and the parsed document in a fresh NativeView. For a format trigger they also undo just the formatting, save and reopen the literal intermediate state, then undo the typing and check the original file byte for byte. The GFM case checks the intermediate bullet containing a literal checkbox. The composition case checks cancel, commit, Backspace, and Undo following a save.

For repeated timing, pass the optimized test executable printed by Cargo to `sample-events.ps1`, along with a fresh output directory. Use a machine with an available measurement slot. The script retains the warm-up separately, checks for compiler processes throughout each round, and saves the raw per-event durations. The summary describes the final input event in each sequence. Dispatch ends when the component event returns. The second interval ends after one component-task drain and Core commit. File setup, save and reload are outside these intervals. Neither interval measures Win32 TSF, a swap-chain Present or display latency.

## Quiet reference

The comparison uses the unmodified `fdl_core` from [quiet.md at 5c2b787](https://github.com/s1dashu/quiet-md/tree/5c2b7875bf888d6fa41d6b8306cd0bb0a640e296). Its MIT license accompanies the external test copy. No Quiet code or runtime dependency is linked into Texzi.

On Python 3.12 or newer, use a checkout containing that Git object and a new external directory. Set any host-specific Cargo/linker environment first. A populated Cargo cache permits an offline build.

```powershell
python experiments/quiet-input/run_quiet_oracle.py <quiet-checkout> <new-external-directory> --offline
```

The runner copies the pinned core and its required embedded guides and verifies the resolved dependency identities against upstream Cargo.lock. It constructs a Core for each input and uses the editor's shortcut, paste and history APIs. It passes the latest disk contents to the writer's `original` option at every save. `oracle.ndjson` contains the initial node kind, the actual edited file, the first Undo file and whether all Undo steps returned to the original. The committed-character case represents the final text only. The upstream GPUI host and the installed input method are outside this runner.

## Replaying a historical comparison

Record the exact stable and experiment commits, then run both suites on identical case definitions. Preserve separate results for the historical Texzi issue baseline `1cfe74e`, the v0.4.1 experiment start `8591acd`, and the replay. Record the specific caret, raw bytes and Undo stage for any behavior difference. The original migration gate also covered independent Windows keyboard and installed-IME evidence.
