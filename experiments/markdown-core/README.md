# Comparing Markdown edits and virtual pages

The probe runs the Windows rich editor and the real document Store in a test process. It does not open an application window. [Core ownership and rollback](../../docs/markdown-core/README.md) describes the production boundary.

## Repeating the comparison

Use a Windows x64 development shell with Rust 1.97.0, the repository's pinned dependencies already cached, Git and CPython 3.12 or newer. Run from the repository root with a new absolute scratch directory outside the checkout. Keep assertions enabled. Supply the same compiler, linker, environment and debug profile for both commits. Use stock Cargo and an isolated target directory. The two compilations run sequentially and each executable is frozen before the next build.

The `baseline` arm needs the public parent `a99d65b7160cd6e0489e83902a41ea43395f3bb6` locally (use a full clone). It applies the three-file test delta in `baseline.patch` to an isolated Git index and object directory. The historical label `9a3ae627` identifies the original measurement. The driver verifies its entire source tree `d3a1847860514dae33ca20d9c9f03a42a0c1fa18` before instrumentation, even when the private commit is absent. Archive metadata can differ from a commit archive. `overlay.json` records the reconstruction and patch digest. No branch or checkout is changed.

```powershell
$lab = Read-Host 'New absolute directory for this comparison'
$old = 'baseline'
$new = git rev-parse HEAD
$cargo = (Get-Command cargo.exe -CommandType Application).Source
if ((Test-Path -LiteralPath $lab) -or ![IO.Path]::IsPathFullyQualified($lab)) { throw 'Choose a new absolute directory' }
$env:TEMP = $env:TMP = $env:TMPDIR = Join-Path $lab 'temp'
$env:CARGO_TARGET_DIR = Join-Path $lab 'target'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
[void][IO.Directory]::CreateDirectory($env:TEMP)
$src = Join-Path $lab 'archives'
$out = Join-Path $lab 'receipts'
$probe = 'experiments/markdown-core'
foreach ($arm in @('old','new')) {
    $pin = if ($arm -eq 'old') { $old } else { $new }
    python -B "$probe/overlay.py" $pin "$src/$arm"
    if ($LASTEXITCODE) { throw "Could not instrument $arm" }
    python -B "$probe/freeze.py" $cargo "$src/$arm" "$out/$arm"
    if ($LASTEXITCODE) { throw "Could not build $arm" }
}
$env:TEXZI_MEASURE_SHAPES = 'long,prose,mixed,structured,containers,fence'
python -B "$probe/compare.py" "$out/old" "$out/new" "$out/edits" 2 100000
if ($LASTEXITCODE) { throw 'Inspect the failing edit log' }
python -B "$probe/summarize.py" --archives $src --probes $out --output "$out/summary" "$out/edits"
if ($LASTEXITCODE) { throw 'Inputs or receipts differ' }
python -B "$probe/viewport.py" "$out/old" "$out/new" "$out/viewport"
if ($LASTEXITCODE) { throw 'Inspect the failing viewport log' }
```

The baseline contains the original application with test probes. The overlay verifies every insertion point on a fresh Git archive. It aborts on an unexpected source shape. Production sources, distributed executables and ordinary CI tests receive no probes. The instrumented tests require explicit invocation. Keep each archive beside its receipt directory under the same arm name.

### What each run measures

The candidate-copy counters cover the instrumented paragraph and local-patch
sites reached by the four scripted edits. The overlay checks the literal
and code-indentation candidates plus the edge-space and underscore branches
when present. Copies in resource forms, including angle-link relabeling,
and allocations internal to the parser are outside these counters.

- `compare.py` accepts two frozen directories, a fresh result directory, a repeat count and one or more exact decimal byte budgets. Repeat 0 runs baseline then candidate. Repeat 1 reverses the order. Each process enters rich mode once and performs four successive edits. Insertion near the start, a reverse selection replacement in the middle, deletion near the end and punctuation each include one Undo and Redo. The harness checks the source, revision, selection and model against an independent full import. It preserves individual stdout, stderr, commands, hashes and work counters in `observations.jsonl`. The current probe also records before/after source digests and Store history charges.
- `long` is a single paragraph. `prose` is a series of isolated paragraphs. `mixed` alternates dense nested lists, tables, references, footnotes and fences. `structured` limits the number of repeated list owners and uses larger table, code and prose segments. `containers` directly edits a nested list, a table cell and a quote, then probes punctuation. `fence` edits one long code block. Keep each scale in its own comparison directory. Use 100000, 1000000, 5000000 and 20000000 for long and prose, 100000 to 5000000 for structured, and 100000 for the dense profile. Large runs can require several GiB of memory. The original dense-list path can parse the whole source many times per action.
- `summarize.py` rehashes the executables, build records, archives, inserted code and logs. It verifies paired inputs and keeps both execution orders separate. Pass further comparison directories after the first to audit a series of batches. Inspect raw timings and failed runs before drawing conclusions.
- `viewport.py` uses the mounted Windows component with an 800 × 600 DIP viewport and the deterministic text engine. For each large multi-block fixture it observes the first page, prepares the last page, supplies the normal mount fence and scroll receipt, and returns. It checks the endpoint boxes against the viewport, the input node, focus, selection, history and original bytes. Peak nodes count live mount IDs. The single long paragraph has no windowed thumb receiver. The driver uses its ordinary Core scroll offset, checks the same text box at the head and tail and returns to the original geometry.

### Counter boundaries

`dispatch_us` starts after selection and transaction preparation. `undo_us` measures the Store-backed history action. Source checks, full import and Redo are outside these intervals and contribute to process duration and peak working set. A new process can reuse operating system caches. The Store's history charge represents its retention budget. Process memory includes views, the verification copy and other allocations.

Full and local input bytes count data entering the indicated projection sites. The list counters separately cover seek, dispatch, verification and history. Mapping units built, units covered by a source shift, eager updates and materialized absolute offsets are distinct quantities. A shifted block may share its original units until an absolute slice is requested. Clone and assembly counters cover the named candidate sites only. A local edit may still assemble the entire final string.

These measurements support comparison of work under the same fixture. They do not set a latency budget. Real screen presentation, physical IME and Windows 10 operation require a separate device run.

## Reading the reference cases

The first comparison used `9a3ae627` and `21e8dc86`. In a 20,000,000-byte
document with 35,399 blocks, middle replacement built 16,814,268 mapping
units on the baseline and 474 on the candidate. The candidate still
assembled 20,000,004 bytes. At the same input size, a **single paragraph**
built 16,879,520 units on both versions. Each paragraph is an import unit.
The whole-process peak working set increased slightly on the multi-block
input. The reported counters cannot establish a memory reduction.

A second comparison used the same baseline and `17f3fa37`. For the
1,000,000-byte container fixture the four edits targeted a nested list,
a table cell, a block quote and the table cell again. The first three
edits touch the interior of an unmarked word. On the candidate their
local imports consumed 44, 49 and 21 bytes. The asterisk required full
validation. The baseline used four full projections. The table replacement
shifted 1,447 later blocks and assembled the entire 1,000,004-byte document.
The same four operations in one large code fence used full validation on
both versions. All four history charges matched pairwise across edits,
Undo and Redo.

These are individual Windows GNU test runs with correctness checks and
other host activity. Use them to locate work that still scales with document
or block size. Compare new timings in a controlled run before using them for
an interaction budget.

### Mounted scrolling reference

At 800 × 600 DIP, the baseline and the later candidate produced the same
endpoint boxes, peak live node counts and emitted text bytes on the four
fixtures. The peak includes transient overlap during mount batches. Payload
bytes sum all text updates, including updates to an existing node.

| Fixture | Top-level blocks | Peak live nodes | Text bytes emitted |
| --- | ---: | ---: | ---: |
| 100,000-byte dense Markdown | 838 | 1,045 | 20,381 |
| 1,000,000-byte prose | 1,771 | 458 | 86,108 |
| 1,000,000-byte structured Markdown | 489 | 4,818 | 259,962 |
| 1,000,000-byte single paragraph | 1 | 12 | 1,000,000 |

A large block can deliver the whole text through one mounted node. The
low node count says nothing about the cost of processing its contents.
These checks cover component geometry and input continuity. They do not
measure glyph rasterization, frame delivery or the OS candidate window.
