# Android SAF and editing regression fixtures

Run the same JavaScript fixture against the release bundle at each source revision. The runner executes the unmodified bundle in Node with synthetic editor notifications and provider replies. It writes and rereads only the two synthetic Markdown files inside a new output directory.

| Source | Argument | Expected failing assertions out of 228 |
| --- | --- | ---: |
| `c85fe1c` or the matching unsigned `b8034347` APK | `baseline` | 32 |
| `fe9bc0e` | `pick` | 2 |
| `af4aebf` or a downstream checkout with the same mobile sources | `save` | 0 |

Use NSH 0.7.1 and Node with VM module support. In PowerShell 7, with the repository root as the working directory and `nsh` and `node` on the command path, run:

```powershell
$trialDir = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $trialDir | Out-Null
nsh build mobile/android/ui --release -o (Join-Path $trialDir 'assets')
if ($LASTEXITCODE) { throw 'NSH build failed' }
node --experimental-vm-modules mobile/android/tests/replay-saf.cjs (Join-Path $trialDir 'assets/bundle.js') save (Join-Path $trialDir 'result')
if ($LASTEXITCODE) { throw 'Unexpected regression result' }
```

For an older revision, pass the matching bundle, the argument in the table and a fresh result path to the same runner. The default seed is the exact 31-byte UTF-8 BOM, CRLF and `&amp;` fixture. An optional fourth argument supplies an independently saved copy and enforces its full SHA-256. Each run writes per-action observations and actual file SHA-256 values to `results.json`. A nonzero exit signals a mismatch with the specified revision's expectations.

`mixed_originals.rs` includes the production Android document core and adds a host disk case for two different formats, rejected input, a verified copy and restoration. Compile it as a Rust 2024 test against the matching `texzi-document` rlib and its dependency directory. Set `TEXZI_ANDROID_FIXTURE_DIR` to a new empty scratch directory before running the test executable. The Windows host does not execute the Android JNI entry points. The checked-in Rust cases and the Android Java, JNI and system-picker device paths still require v0.7.0 qualification.
