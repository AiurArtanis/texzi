# texzi Windows adapter

The baseline is [NSH v0.7.1](https://github.com/longbridge/nsh/tree/f78eace7af23a9c1c72605c7ee46204f57f3e8e6/crates/nsh-platform-windows). `UPSTREAM-MANIFEST.json` records SHA-256 for the original source files. The upstream crate manifest and Apache-2.0 license are retained. The workspace resolves this adapter through its pinned NSH dependency graph.

## Blitz editor identity

The native hotkey callback checks the registered foreground surface and captures its input identity. Pointer activation of texzi.blitz.launch retains the field until Press. TextMenuTarget verifies root, ancestry and receiver before restoring from the exact draft input, leaving ordinary menu restoration unchanged. A weak native focus witness expires before Blur is queued, on window focus loss, on detach or on stop. Inactive windows cannot issue a witness. The workbench checks it again after projection, even if the same receiver has since regained focus. See spotlight_tests::blitz_origin, the Blitz dispatch tests and the separate Surface focus check.

## Text drawing

- #266: Texzi registers its light/dark inline-code paper and edge pairs via
  `set_inline_code_edges` before mounting. The Windows renderer strokes the
  existing joined, padded background inside each rich-document line. Other
  fills, ordinary text, source rows and unregistered clients retain their
  existing paint. No geometry, input or text-engine contract changes.
  Check `inline_code_edge_on_warp` and `inline_code_contrast_over_five_reading_contexts`.

- In mixed-family text, DirectWrite resolves each span’s ordered font fallback using its UTF-16 range. Plain text, inline code and other marks still share a paragraph layout for wrapping, hit testing and baseline snapping.

- Opted-in editor row foregrounds draw Han clusters of the actual regular
  Microsoft YaHei face with grid fitting disabled at a rounded 16 device
  pixels per em. The painter uses the current axis-aligned uniform transform
  and DPI, preserves the monitor smoothing parameters, and restores the target
  after the cluster. The regression is `text::source_ink::tests`.

## Input and menus

- The UI-thread query `workbench_handle` in `lib.rs` returns only the unambiguous live main window used by the existing-window tab receiver. It reuses `app_window::workbench` and does not activate a window or route input.

- `richedit.rs` and `text_input.rs` schedule a deduplicated preedit observation when Windows TSF updates display text or caret geometry during composition. The host callback schedules work. The native field reads the composed span after the callback and publishes changes once. The v0.7.1 end/start ordering, programmatic-edit guard, and transparent glyph compositing remain active.
- `chrome.rs`, `input.rs` and `window.rs` route a chosen native edit role to the focused editor without re-entering the menu accelerator. Bare Alt can open the custom shell menu through its F10 binding. Synthetic events are marked untranslated so that they cannot remove another key's text from the queue. Physical keys use v0.7.1's translation-capture and release routing.
- A pointer press on an explicitly non-focusable trigger inside a semantic menu bar preserves the current field for native edit commands. Buttons and other keyboard stops retain v0.7.1 focus and Tab behavior.
- A native popup tracked by a declared app window dispatches its selected edit role inside that window's input root.
- The text toolbox resolves the focused native text role within the captured editor subtree in the same workbench. A focus change to another field or editor prevents that action from reaching it.

- `file_drop.rs` resolves OLE `CF_HDROP` destinations after the mount batch has placed them in their own window trees. Each native workbench HWND retains its own registration and current offer. Screen coordinates use that HWND's client origin and DPI, and hit testing uses its own input root. Hidden, disabled, or modal-covered windows reject the drop. Closing, hiding, and removing a destination revoke its registration and expire callbacks retained by OLE. `file_drop::tests::ole_drop_matches_the_workbench_hwnd_and_does_not_replay` addresses two actual AppWindows through the registered COM receivers and a standard shell file data object.
- A button that declares an OS-tracked popup preserves its window's current text field on a pointer press. This includes the Find query when the rich-format menu opens. Keyboard activation and in-tree popups with their own expanded state still use normal keyboard focus.
- Set `TEXZI_TRACE_CHORD=1` for key dispatch stages, modifier and composition flags and handled status in this app's window. The trace omits key values, characters, document data and paths. `TEXZI_TRACE_IME=1` enables host-update and composition-length diagnostics. Both are opt-in.

## Presentation and fonts

- A mounted workbench can supply prepared, premultiplied BGRA artwork for its own native caption buttons. The renderer centers the artwork inside the existing caption hit rectangles and uses the window's maximize and pointer states. If the window has no provider or a frame is unavailable, the system glyph renderer paints the button. The provider owns no input or accessibility controls.

- The workbench queries the owning AppWindow of its mounted root for transparent composition and the actual DWM tabbed-window backdrop, including before display. An unsupported backdrop or a node without an AppWindow uses the opaque workbench. The compact application menu captures that window's focused receiver before opening. Dismissal restores the still-mounted receiver, and stock text actions dispatch through the native role for that receiver.

- `window/zen.rs` resolves the live declared workbench for a typed full-screen session. It reuses the Win32 popup-frame transition and checks that the client covers its monitor. Leaving restores the native show state and placement. On an unchanged display, a separate saved outer rectangle also restores the visible geometry of a snapped window. Windows still owns Snap group membership. An existing ordinary full screen is retained, and a stale session cannot act on another workbench. The native regression is `window::zen::tests::zen_uses_the_monitor_and_restores_windowed_or_existing_full_screen`.
- Texzi turns off the standalone host's F11 shortcut through `AppOptions`. The host stays hidden while the app keymap routes F11 to the declared workbench's Zen session. Other NSH standalone apps retain the default full-screen shortcut.

- `text.rs` locates the overlapping DirectWrite lines by their logical text offsets before collecting range boxes. It also locates a caret's line by binary search with the original upstream/downstream affinity and empty-line rules. Glyphs, attachments and bidi order within each selected line use the original geometry routine.
- `render.rs`, `surface.rs`, and `lib.rs` expose `node_presentation` to the active engine task. It pairs mounted node geometry with the surface's successful swap-chain presentation counter. Texzi uses it to show the bounded first page before promoting a large document to its complete editable model. A return from Present records submission by the app.
- The declared workbench has its own swap chain. Its frame counter survives swap-chain recreation, its visible-content requests invalidate that HWND, and its successful draws contribute paint and present times when `NSH_FPS` is enabled.
- A declared window coalesces paints received while drawing or placing native children. A pending draw resumes after the active frame releases its swap chain, including when DXGI defers presentation. This keeps the workbench open when a focused byte-position field disappears with its paged document.
- `text.rs` exposes the installed font family selected by the platform's normal DirectWrite family lookup for the settings preview.
- A rich editor that virtualizes its blocks registers a direct scroll child for Windows indicator drags. The thumb reports its absolute position along the captured track. The editor mounts the destination, applies the offset, and releases the old page after the Windows scroll view reports its actual position. Wheels, small rich documents and other scroll views retain the v0.7.1 paths.
- `scroll/rich_thumb.rs` accepts a mounted target only for the same receiver and the most recent grab. Normal release permits the final target. Capture loss, subsequent wheel/keyboard/pointer input, an explicit scroll command, or a resize/DPI change cancels it. Core's relative layout corrections still adjust and report the current offset while the requested page mounts. Native thumb movement preserves Core's ordinary scroll-command sequence.
- On application, Windows resolves the requested fraction against the scroll view's current measured travel. Its receipt carries the actual offset in points.
- The recovery close confirmation opts in through a typed engine main-thread task after its mount batch. Windows binds that one request to the declared AppWindow that owns its still-mounted anchor and dismisses it if the owner is gone. It retains at most one client-area GPU capture's filtered outputs per dialog, releases them before answering, and falls back to a solid card for unsupported frames, contrast, reduced transparency, battery saver or device changes. Windows UI Automation projects the active recovery card and its buttons under the same workbench HWND. Instance-bound providers reuse the drawn bounds and actual focus and answers. Cached background providers cannot act in that workbench until it removes the modal. The recovery Save As action resolves the same visible workbench and validates that owner immediately before opening the STA file picker. The typed recovery content can include a warm status badge and an inset paper preview. Both remain within the capped description area, with the modal actions pinned. The same-window native message receiver prevents queued text and IME results from reaching a covered field. A live preedit is cancelled and the covered workbench is detached from the IME while the confirmation is active, with Win32 cleanup and logical focus preserved. Dismissal restores the association for the current eligible field. Regular dialogs keep the upstream appearance and behavior.
- A mounted local glass decoration opts in through the calling engine's live view and retains its own opaque background and border. In a full single-target AppWindow pass, the adapter reuses the Direct2D backdrop filter chain and linear gradient brushes. The clip limits the padded source. At most two copies totaling 3 MiB are requested per frame and window, excluding a full-window copy. Each device refreshes pressure at most once per second while a visible window's most recent successful presentation included an eligible card. A change from the displayed material repaints that window, including a stationary card using the opaque fallback. A clipped card, offscreen or split pass, unsupported device, exhausted budget, or failed filter or brush uses the opaque style in the same draw. The copy dimensions are available at trace level under `nsh::local_glass`.

- The recovery confirmation paints both filtered images from its one frozen capture before applying the common scrim. Its rounded card layers a translucent Direct2D gradient, a clipped three-color ribbon, an inset highlight, and two cached Gaussian shadows. The card selects its opaque face and stronger border when capture or the tint brush is unavailable. High contrast uses the system palette.
- The document save picker offers Markdown, plain text and all files in a fixed order. `file_requests/save_types.rs` sets the initial type and an empty default extension before showing the dialog. The Shell follows concrete types and restores the original empty default for All Files. The STA event sink updates a matching app suggestion when the type changes. `GetResult` remains the source of the destination path and the native overwrite prompt retains its default behavior.
- The workbench-close confirmation uses the same window-bound recovery card with a separate keep-drafts action. Continue remains the initial and Escape action. UI Automation exposes keep-drafts under the owning window with its own action ID.
- Single-tab draft confirmation places the document name between the title and explanation and includes it in the dialog's accessible description. The 420 × 190 DIP card can grow with the text. In a smaller workbench the body scrolls and the actions stay within the card.
- Rich-text paste reads the registered Windows HTML Format into the existing paste event. It copies only its selected UTF-8 fragment (8 MiB maximum, 64 KiB header), checks the clipboard sequence, and retains the original text fallback, image and file priority. The reader also accepts this backend's own multi-format clipboard writes, including internal ProseMirror slices.
- The Markdown image-paste adapter can validate local raster bytes with the existing first-frame decoder. It requests a 32-pixel preview and accepts at most 32 megapixels, without opening files, contacting a URL, or accessing the live clipboard.

- Windows retains a consumed one-shot key's physical hold across focus and
  keymap changes. A repeat from the same key cannot invoke the newly focused
  control's binding before key-up. A fresh key-down also clears stale state
  when release went to another application. The native regression uses real
  unsaved RichEdit text to verify hold, release, and normal undo.

The native scheduling regression is `app_window::tests::a_nested_workbench_paint_wakes_the_window_after_the_active_frame`. To run it on Windows, copy `examples/gallery/fonts/Pacifico-Regular.ttf` from the pinned NSH source to the same path in an isolated texzi checkout. Two upstream unit tests embed that gallery asset when compiling the platform test binary. Run `cargo test --locked -p nsh-platform-windows --lib app_window::tests::a_nested_workbench_paint_wakes_the_window_after_the_active_frame -- --exact --test-threads=1`.

A native bitmap and HTML can be advertised together. Read the HTML for the same clipboard sequence as the other formats on paste, keeping file-manager paths on their own route.

## Texzi: confirmed workspace recycling

file_requests::recycle_workspace_folder runs the explicitly approved workspace action on a dedicated STA. The caller pins the ordinary directory by Win32 file identity. The worker revalidates the queued path and the concrete IShellItem in PreDeleteItem. With FOFX_RECYCLEONDELETE, it reports success only when PostDeleteItem returns a successful result and a Recycle Bin item and the operation was not aborted. The generic NSH path request is unchanged. Tests simulate outcomes without sending a delete operation.

The window-bound confirmation exposes the target path, its initially focused Cancel action and a distinct Recycle action through the P3 accessibility provider. Escape and backdrop dismissal cannot produce Recycle. A checked menu radio item can advertise Invoke when it declares a named activation action, so an accessibility client can select the exact row and still read its checked state.

## Texzi: compare a conflicting save

A disk conflict has a dedicated validated action order in system.rs. Compare,
Reload, Overwrite and Cancel map to the UIA suffixes compare, reload, overwrite
and cancel under texzi.file.save-failure in access/uia/recovery.rs. The path
occupies its own wrapped monospace row between two paragraphs. Initial focus
and the default action both select Cancel, including Enter and Escape before
navigation. Reload and Overwrite require separate application confirmation.
The platform regression conflict_path_has_its_own_row_and_enter_and_escape_cancel
checks the geometry and both keys.

The ordinary workbench save-failure dialog accepts an optional fourth default action,
`compare` (UIA `texzi.file.save-failure.compare`). The original three positions
remain Retry, Save As and Cancel. Escape still selects Cancel. Only the dialog's
actual buttons can reply. Comparison grants no write permission. The application
revalidates the observed revision, file identity and bytes separately on confirmation.

## Texzi: confirmed file overwrite

The document Save As picker is owned by the declared AppWindow, so dismissing the picker returns to that workbench. For an existing destination, its P3 confirmation presents the complete file path and owns keyboard focus while the user reviews it. Cancel receives initial focus and has a distinct UI Automation action. Only the explicit Overwrite reply authorizes replacing the already verified destination. Generic and recovery copy pickers retain native overwrite confirmation.

Hidden-title-bar caption hit testing uses the same 46-DIP slot starts as painting. Each left edge belongs to its button, and the right client edge is outside. Native resize routing still runs before caption-button hit testing.

The workbench passes its UI family to its own surface on the engine main
thread. Custom dialog labels use that installed family, with the system
message family as fallback. Monospace paths and native file pickers keep
their independent typography.

### Blitz submit-key release (#164)

Only the opted-in `texzi.blitz.keyboard-input` in its own child window reports
Ctrl, Return and modifier edges directly to the listening `texzi.blitz` sheet.
The native text field does not use the custom-view release path. The notification
precedes keymap consumption, carries no text, and does not change capture, IME,
menu routing or the keymap's existing suppression of held shortcuts.

## Synthetic Windows performance trace

The input ancestor and rendered root must match the same weak view registered at
AppWindow open. Host frames, snapshots, Blitz and reused IDs cannot acknowledge a
sample. Run only_the_declared_workbench_can_pair_input_and_present for routing.

The optional trace in `src/performance.rs` observes committed ChangeText, the synthetic body, complete source heading and short first large-file row drawn by DirectWrite, successful Present calls on the first declared main AppWindow swap chain, and wheel-driven scroll changes. It does not change frame scheduling, input, document contents or drawing. Without the per-process test environment and matching isolated directories, each Surface keeps an empty option and does not allocate a recorder. An enabled run uses QPC and bounded stderr records (at most 16,384), including synchronous write overhead. No path, document text, input payload, handle or coordinates are emitted. Use `scripts/test_windows_performance.py` for correlation and exclusion controls and the same-package Windows startup check for the native path. Presentation means a successful DXGI submission, not panel scan-out.

The isolation is checked once, when the application calls
`remember_synthetic_launch` at process start: the root's parent is the
temporary folder, its name, the launch folder is its `fixtures`, and both
profile folders are inside. The application then leaves the launch folder
(#347), so a later look at the working directory would reject every valid
run. `Trace`, the calibration and the sequential edits all read the one
stored answer, a path without a handle. Before that call, or after a failed
check, they stay off. Their own further conditions are unchanged. See
performance::launch_tests.

The additional manual-wheel trial requires both the isolated trace and
`TEXZI_SYNTHETIC_WHEEL=1`. In `scroll.rs` it observes mouse notches and
vertical motion. In `render.rs` and `text.rs` the painted document row links
the synthetic marker to its editor's hit scroll and sibling paint layer.
Only a matching changed offset in a successful main-window submission
qualifies. Weak references do not retain the editor. Neither gestures nor
rendering are driven by this observer. See `scripts/windows-performance.md`
for the opt-in procedure and `src/performance/recorder.rs` for the
standalone generation and stale-frame tests.

Downward notches and frame deadlines use the same QPC samples as the
report. A bounded queue distinguishes delayed paints from coalesced
requests. Unmatched offsets, interrupted bursts and known competing scroll
routes reject the trial. The active sample uses the edited fixture digest.
The trace cannot establish exclusive physical input or continuous focus.

For isolated launchers without a stderr pipe, the additional opt-in file
mirror in `src/performance/file_sink.rs` pins the directory chain and creates
only a fresh events.txt under the guarded test root. A separate single-CJK
fixture pairs the original input view and its editor scope with the exact
updated document row. See `scripts/windows-performance.md` for validation,
including the terminal count and checksum. Run the platform `performance::`
tests for directory, control, scope and frame rejection cases.

The separate PERF3 sequential-edit fixture requires the same isolated
environment and opt-in file sink. It observes a single editor, application
revision receipts and updated text mounts, and checks the changed glyph
against the current frame clip and damage before counting a main-window
Present. For both editor modes it verifies a single expected append between
successive sink values, allowing a reset between keys. Source Backspace
can leave the previous insertion in the sink. The probe checks that exact
prefix against the fixed insertion sequence and retained length separately
from the document selection, revision and paint. Only the key path
can begin a deletion. It never dispatches input or stores text. See the protocol and
exclusions in `scripts/windows-performance.md` and the offline controls in
`scripts/test_windows_edit_trace.py`.

A separate opt-in diagnostic run checks the complete fixed fixture before
observing the main window. It writes only categorical thread layout and IMM
state, composition/commit presence, or vertical wheel receipt, bound routing
and motion to a new diagnostics.txt. No input text, keys or identifiers are
recorded. It does not activate an input service or qualify a timing sample.

## Workbench tab middle click (#180)

Only views opting in with `texzi.tab.middle-close` and a native listener receive
`texziMiddleClose`. A mouse press and release must hit the same attached view.
Motion beyond the click tolerance, changing targets, wheel input, another pointer,
loss of capture/focus or Escape cancels the candidate. Source editor rectangles
keep their separate capture. The app routes the event through its normal close
policy for the captured document, secondary view or settings tab.

## Win10 Blitz outline (#189)

Only the opted-in `texzi-blitz` AppWindow on builds 10240–21999 uses a
transparent frameless composition without the rectangular DWM shadow or
system backdrop. The client sheet supplies its border. The native style keeps
resizing, activation and the custom draggable title. See
`win10_blitz_region_has_no_rectangular_caption_backdrop_or_shadow`.
The window region matches its resting 12-DIP paper radius and follows
the client origin, size and monitor DPI. Windows owns it after a successful
transfer. A failed resize clears the stale clip. An inner 3-DIP rim keeps
the sides and bottom resizable when the invisible frame is clipped.
`app_window::tests::win10_blitz_region_tracks_client_corners_and_dpi`
checks GDI regions without opening windows. Native shadow, DPI transition
and focus-ring acceptance still require Windows 10.

## Workbench caption (#130)

The live window pick path recognizes both the title context-menu trigger
and the surrounding `texzi.frame.caption` drag boundary, including passive
layout descendants. Native handling owns left presses in the gap. Explicit
nested drag targets and active outside-click observers retain their own
gestures. Hit tests, non-client mouse events and the caption context menu
use the same signed screen-to-client conversion. Verify with
`native_caption_tracks_live_layout_and_signed_monitor_coordinates`,
`only_passive_texzi_caption_passes_its_left_press_to_windows` and mounted
`frame_menu_watches_a_caption_click_only_while_open`. These do not simulate
the Windows modal move loop, snapping or a physical double click.

## File and directory recycling (#178, #179)

The checked Shell action also accepts a pinned file. PreDeleteItem refuses a
transfer lacking TSF_DELETE_RECYCLE_IF_POSSIBLE. The original identity and
post-operation Recycle Bin item requirements still apply.

UI Automation exposes dismissible single-default-button Core alerts without input as a same-window notice and acknowledgement button. Cached background providers are unavailable until dismissal. The Core still owns the reply, including window closure. Test: ordinary_acknowledgement_shields_the_window_until_the_core_answer.

## Isolated calibration (#226)

Only the declared synthetic 20 MiB launch with explicit load-v1 or wheel-v1
can emit TEXZI_CAL1 to a new calibration.txt. The app reports the first
preview read, page installation and full document replacement. Only the
background page worker waits for a successful placeholder Present. A separate
wheel run delays one matched moving frame before Present. Both keep actual
QPC samples and never emit normal benchmark records. See
scripts/windows-performance.md and performance::calibration::tests.

PERF3 joins post-Store Text mounts, including newly virtualized rows, to
their source display range or rich selection coordinates after attachment.
The same live input owner, synthetic glyph in the damaged clip and successful
main-window Present remain mandatory. See performance::edits::tests.

PERF3 ten-step diagnostic only: opt-in inclusive work counters from Store
receipt to settlement. No text or paths are recorded. Extra COST1 records
exclude the run from the ordinary percentile report.

DirectWrite first_baseline computes the original first line ascent from
the same measured width and configured metrics without recording glyphs.
The layout and drawing paths still record runs. See the first_baseline tests.

### Tall DirectWrite layouts (#129)

Keep complete shaping, hit-testing and line boxes. For a translated window
paint of a tall text block, bound the submitted run slice using the visible
clip and conservative font, layer and glyph offset extents. Retain full
painting for decorations, shadow passes, transforms, offscreen rendering
and uncertain bounds. Exercise tall_layout_keeps_visible_glyphs_and_can_fall_back_to_all_runs
and the existing source-ink and selection suites.

Reuse line metrics only within the same Prepared DirectWrite layout after
successful size and metrics calls at the identical effective width. Cuts
retain separate metrics. See configured_width_follows_wrap_changes_and_return_to_previous_width.

### Synthetic wheel preflight (#226)

Optional pointer.txt is gated by the existing manual-wheel diagnostic
fixture, explicit pointer opt-in and bound main window. Uses the real client
hit test and downward scroll target on activation, paint and mouse events.
No timers, injection, coordinates or window identifiers. Stops on first wheel.
See pointer_receipts_stop_at_wheel_and_never_replace_a_leaf.

### Synthetic display metadata (#226)

With the synthetic file trace and TEXZI_SYNTHETIC_DISPLAY both enabled,
sample the original main window after show and on close. Compare monitor
identity in memory only. A topology, DPI or monitor transition invalidates
the sample. Report display mode separately in display.txt without changing
the trace protocol. See performance::display::tests and file_sink::tests.

### Manual wheel decision diagnostics (#226)

The optional wheel-verdicts sidecar requires the validated manual fixture,
diagnostics, the file mirror, a bound source body and an explicit opt-in.
It buffers fixed verdicts by PERF2 sequence and writes once on teardown.
The recorder retains exact-first, unique-pixel and rejection rules. Tests
cover ambiguous candidates, rejected requests, disabled modes and ledger
alignment. The standalone recorder test remains independent of Win32.

### System UI combining marks

The DirectWrite layout uses one covering fallback family for an ASCII
Latin base plus combining diacritics (U+0300..036F) when the system UI
face lacks a mark. Limit the override to a complete, uniformly styled
grapheme on an LTR, attachment-free, uncut layout. Retain native handling
for covered, custom, differently styled or unresolved ranges. No text
normalization or manual glyph positioning. See mixed_font_tests for
UTF-16 caret and selection edges, adjacent CJK, marks, and style boundaries.

### Workbench Open owner (#228)

The open-file and open-folder requests use the same live AppWindow check
as Save As on the dedicated COM apartment. Revalidate the owner after
dialog configuration and cancel on detachment. Generic Surface requests
keep their previous owner. See file_requests::tests for both picker types.

## Spotlight dismissal (#238)

The workbench requests a 120 ms ease-in delete. `transition.rs` confines that commit's removal animation to the marked sheet. Its live opacity also drives the exit transform in `view.rs`. The departing sheet is hidden in `access.rs` while the existing dying-view guards exclude it from pointer and keyboard routing. Reopening mounts independent IDs. Verify with the Spotlight scrim and immediate reopen tests, then check Windows UIA and reduced motion.

## Blitz foreground and input ownership (#164, v0.7.1)

The global hotkey is registered on the Surface host. The workbench lives
in the separately declared `main` AppWindow. Capture and resume now require
the unique live main HWND and the original attached receiver. On first show
or explicit focus, only a foreground `texzi-blitz` can receive the marked
keyboard Input from main or an empty focus slot. Other controls, dialogs
and background windows are excluded. This adds no permission or write path.
See `blitz_focus_only_hands_the_main_receiver_to_a_foreground_draft` and
the application's queued notice and mounted origin tests.

## Disabled image properties (#230)

Windows pointer-down keeps the current field when the non-focusable hit
belongs to the disabled `texzi.rich.image-properties` button. Normal
buttons and blank space keep their existing focus behavior. Covered by
`disabled_image_hit_keeps_the_field_only_inside_its_button` and the
workbench's `disabled_image_is_pickable_but_not_a_keyboard_stop`.

## Synthetic wheel attribution (#226)

The opt-in manual probe carries the editor paint offset on the matching engine batch. Only the bound scroll and a frame for its own paint layer can attest which queued request supplied a rounded pixel. Present, activity, direction and final queue checks stay in force. Test rounded_neighbours and only_the_bound_scroll.

For #297 a successful forward Present matching that batch can also settle
one remaining request exactly equal to the rounded-up painted endpoint.
It counts one movement frame regardless of whether the final tick arrived
before or after Present. Repaints, stale submissions, ambiguous offsets
and longer tails do not qualify. See exact_wheel_endpoint tests.

## Synthetic rich edit phase boundaries (#129, #226)

On the existing ten-edit rich COST1 gate only, carry an in-process batch stamp
from Surface submission through the Text mount on the witnessed row. Time
window_frame readiness, drawing and presentation on the original main pass.
Only a successful PERF3 edit emits numeric FLOW1 boundaries. Missing or
reentrant points are not estimated. No external identifiers, document text,
extra frame requests or callbacks are exported. No dependency or upstream
manifest change. Check edits::flow plus scripts/test_windows_edit_trace.py,
including stale packets, missing markers, overlap and ordinary-stream rejection.

## Explorer selection (#252)

The STA reveal request parses the checked DOS/UNC path once with
SHParseDisplayName and passes its absolute PIDL to SHOpenFolderAndSelectItems
with cidl=0, no children and no flags. The parent/child form opened the
right directory without selecting an item on Server 2025. The absolute
form also left both rows unselected. On the same STA, after an accepted
request from the foreground workbench, observe the resulting foreground
Shell view for up to 1.5 seconds between COM calls. Only a unique visible
active view of the exact immediate parent with an empty selection and the
same child present twice may receive one IShellView::SelectItem. Keep
both file and parent pinned and recheck their IDs, foreground and input
tick. No window activation, synthetic input, deselection or second attempt.
COM calls themselves can outlast the observation budget. Unavailable
observation preserves the original dispatch result. Neither API return
proves actual highlighting; verify in Explorer. Test coverage includes
reveal_passes_absolute_item_and_propagates_shell_failure and
replacement_at_the_same_name_or_in_a_replaced_folder_cancels_selection.

## Italic text leaf overhang (#271)

Read horizontal overhang on the final DirectWrite layout only when it
contains visible italic spans. Expand the leaf's paint clip, damage and
culling bounds together. Explicit overflow clips, ancestor scroll bounds,
advances, hit testing and line metrics stay unchanged. No API or dependency
change. See italic_ink_respects_native_edges_without_changing_text_positions
for regular/italic, CJK/Latin, sizes and explicit clipping controls. Native
DPI and screenshot comparisons require independent Windows checks.

### Texzi v0.7.2-build2 — draft keyboard handoff (#164)

Only the declared texzi-blitz draft arms a one-shot input handoff during
first show or explicit Focus. When activation completes asynchronously,
WM_SETFOCUS can finish that same request within 200 ms. Consume it before
input callbacks and drop registry borrows before re-entry. Require the real
foreground and attached draft input, retaining modal, keyboard and existing
input ownership checks. No retry, OS focus request or input synthesis from
the callback. NativeShortcutRegistration::draft_focus_snapshot reports only
whether a Focus request arrived, the draft is foreground and its own keyboard
input is active. Called for an explicitly enabled diagnostic on the UI thread.
Upstream revision and dependencies unchanged. Test with the draft focus
controls and external activation/selection scenarios in the workbench.

### Blitz build2 activation receipt

For the sole visible Draft, record the result of its existing foreground request alongside the focused input state. The ordinary shell, hidden or minimized windows and background mode keep their existing routes. No extra request or activation retry.

### Blitz build2 direct switch after denied activation

A failed foreground request clears the automatic handoff. Only the same
registered shortcut can arm the sole visible Draft from the pinned source.
A switch must match any reported outgoing thread and previous HWND.
If the already active queue has no second activation notification, require
a fresh observation of the unchanged source, the same sole registered Draft,
and simultaneous foreground, active HWND and keyboard focus there. A stale
observation or explicit conflict is terminal. The deadline is unchanged. Reject conflicting focus, deactivation,
other controls and dialogs. A background WM_SETFOCUS alone is insufficient
and may never repeat. On the UI thread, bind the draft's precise input once
after both the foreground and keyboard HWND agree. Neither a new foreground
request nor an extra button is needed. Text delivery remains a separate
user action. Keep fixed failure categories and initial focus bits only for
opt-in diagnostics. No dependency or upstream change.

### Blitz build2 denied activation visibility

Only the single waiting, unowned Normal draft may temporarily rise while
the verified source still has focus. Refuse an existing topmost level,
owned app windows or an enabled popup. Use nonactivating z-order changes
and release the temporary level on handoff, loss, cancellation, hide or
expiry. A window-local timer covers dropped engine tasks. No additional
activation, input, ticket or extension of the original deadline.

A null enabled-popup query cannot establish independence. Require a
complete current-UI-thread window enumeration containing the same enabled
draft, with valid ownership and no other enabled window rooted at that
draft. A positive popup result still vetoes a lift. For the existing
opt-in Blitz diagnostics only, report the first level
request outcome and first withdrawal reason as bounded categories. No
window identifiers, popup details, coordinates or text are recorded.

## Texzi v0.7.3 - Blitz first focus (#164)

The native registration retains a weak, single-use guard for the bound
draft. After first paint and nonactivating show, check the attached input
and original foreground before one ordinary focus request. An already
visible empty internal draft can consume the hotkey on the native stack.
Neither route grants writeback, retries activation or changes other windows.
Only the existing opt-in diagnostic reads the draft first-show stage.
It distinguishes a missing guard, input readiness, a declined guard and
the OS request without reading text or returning window identities.
For a guarded first show, defer reentrant state reports until the
original foreground check decides the sole request. Keep only a weak
reference during ShowWindow so cancellation cannot resurrect a guard.

### Long mixed-script DirectWrite cost (#129, #279)

Keep DirectWrite for all glyphs, wrapping and metrics. A long, single-style,
leading LTR leaf with a small independent-scalar alphabet may use bounded
native layouts from 768 Ki UTF-16 units. Include ASCII punctuation and a
bounded set of Chinese punctuation. Require at least 32 Ki units in each
accepted fragment, including the last. Short tails can resolve fallback
runs differently. Wrapped joins require a measured space break and matching
overlap. Skip impossible tails when there cannot be two lexical breaks
for the last probe. Keep recording the complete accepted fragments, but
limit temporary overlap recordings to those three lines, preserving the
running text offset even for discarded glyph runs.

Within a single call at a fixed width, only if the entire next non-final
probe (including overlap) equals the current probe in UTF-16, carry its
two DirectWrite layouts forward for that iteration. This uses the same
single span and native format. Recheck both joins, run positions and
widths as usual. The two temporary layouts do not escape this call.
Leave unwrapped text on its existing path, including long single
lines. Fall back to the whole layout for custom spacing, complex context,
clipping, uncertain joins and native call failures. Storage is confined to one prepared text. Never retain an
unrelated document, a previous revision or a previous soft-wrap width.

Check text::long_ltr against the native whole layout before changing these
limits. Compare the mounted single_markdown_paragraph_edit_and_undo and
single_line_source_scale opt-in fixtures under the same profile.

### Unbroken source paint windows (#282)

The editor can ask DWriteTextEngine::source_window to verify a plain
unwrapped row. Compare every scalar's native font face, size, cluster
index, glyph, advance and offsets against the complete native row.
Retain at most 256 distinct scalar shapes. Do not cache the text or its
full layout. Unknowns, substitutions, repeated clusters and direction
changes refuse the window. Keep the normal path for other editors.

Check native_source_end_hit_on_long_rows with the real canvas provider,
including End, insertion and deletion, middle hit, Home and first deletion.

## Registered chord for first draft presentation (#164)

Expose the registered virtual key and modifier mask from the existing native
registration. This keeps the application from remapping a key under a changed
keyboard layout. No change to registration, delivery, or window activation.

For #252 the request STA checks readiness for at most 1.5 seconds after Shell acceptance, capped at four seconds from capture, retaining the original input tick throughout.

For #297 the synthetic wheel recorder retains an advancing Present across
one fractional remainder only until the next observation. An immediate
exact endpoint on the same bound layer can finish that frame at its
original timestamp. No repaint, timeout or extra frame counts as motion.

For #252 verify membership using the active view's enumerated child PIDLs.
Details layouts need not expose coordinates. Require a unique matching
absolute PIDL in both snapshots, retain the original file and folder pins,
and select the fresh child once under the existing foreground/input guards.

For #252 recheck the first matching browser's active view immediately,
without sleeping or searching the global ShellWindows collection again.
Both listings, the view HWND, original file and folder, empty selection,
input, foreground and both existing deadlines remain mandatory.

## File dialogs keep the working directory (#347)

Set FOS_NOCHANGEDIR on the open, folder, image and save dialogs. A dialog
otherwise moves the process into the chosen folder, and Windows then blocks
renames of that folder and every folder above it until the process ends.
