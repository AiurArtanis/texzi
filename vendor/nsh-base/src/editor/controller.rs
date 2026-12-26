//! The editor's controller: the state, the revisions bindings subscribe
//! to, and what keys, typing, presses, props and the ref do to them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use nsh_core::{element::Os, keymap::When, prelude::*};

use super::{
    EditorCommand, EditorContextMenuEvent, EditorEvent, EditorFoldRange, EditorProps,
    EditorSelection,
    commands::{Case, Command, EditOptions, Outcome},
    diagnostics,
    fold::FoldRange,
    highlight::{GUESS_CONTEXT, GUESS_DISTANCE, Highlighter, LOOKAHEAD, SLICE, off_thread},
    keymap,
    layout::{self, AutoScroll},
    search,
    select::{ExpandStack, SelectionHistory},
    state::{Font, State},
    types::{Selection, Selections},
};
use crate::{
    initial_scroll::InitialScroll,
    sink_text::{sink_edit, utf16_to_byte},
};

/// The sink is emptied once it holds this many bytes (and no composition
/// is in progress).
const SINK_LIMIT: usize = 256;

/// How long a forward move of the sink's own caret waits for the text it
/// may belong to (`sink_selection`).
const SINK_TEXT_WAIT: Duration = Duration::from_millis(50);

/// How long the carets blink on Linux after the last edit, caret move or
/// focus change: GTK's `gtk-cursor-blink-timeout`.
const BLINK_TIMEOUT: Duration = Duration::from_secs(10);

/// A press being dragged: where it started and what it selects by.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The selection the press made (a word or a line for double and
    /// triple presses), which the drag extends from.
    origin: Selection,
    /// 1: characters, 2: words, 3: lines.
    clicks: u32,
    /// The press in the rows' box less the press in the root view: what
    /// turns the pointer's root position into the rows' while it drags.
    shift: Point<Points>,
    /// The scroll offsets at the press (the rows move under the pointer as
    /// they scroll).
    scroll: Point<Points>,
    /// Where the rectangle gesture began in the rows' box.
    block: Option<Point<Points>>,
    middle: Option<MiddleRectangle>,
}

#[derive(Debug, Clone, Copy)]
struct MiddleRectangle {
    revision: u64,
    epoch: u64,
    viewport: Size<Points>,
    started: bool,
}

/// What the native input that takes typed text holds.
#[derive(Debug, Default)]
struct Sink {
    /// The text it holds, as last reported.
    text: String,
    /// Where the editor's caret stands in `text` (bytes), when not at its
    /// end: the platform moved the sink's own caret (an input method that
    /// types a pair of brackets and puts its caret between them).
    caret: Option<usize>,
    /// The sink's own caret as the platform last reported it (UTF-16), to
    /// be read against the text it belongs to (`follow_sink_caret`).
    reported: Option<u32>,
    /// The editor's caret is following the sink's: the move keeps what
    /// the sink holds.
    following: bool,
    /// What it held before the editor emptied it, until the platform shows
    /// it took the empty value (a change that does not extend this text).
    emptied: Option<String>,
    /// An input method is composing.
    composing: bool,
    /// What the sink reported while composing: the text takes it when the
    /// composition ends.
    held: Option<String>,
}

/// The editor's controller. Cloned into the closures that need it.
#[derive(Clone)]
pub(crate) struct Ed {
    pub(crate) st: Rc<RefCell<State>>,
    pub(crate) props: EditorProps,
    pub(crate) cx: Scope<EditorEvent>,
    /// The text or its layout changed: rows' content and positions.
    pub(crate) text_rev: Signal<u64>,
    /// Highlighting progressed (tokens of rows changed).
    pub(crate) hl_rev: Signal<u64>,
    /// The selections changed.
    pub(crate) sel_rev: Signal<u64>,
    /// Diagnostics, decorations or search matches changed.
    pub(crate) marks_rev: Signal<u64>,
    /// The vertical scroll view's offset.
    pub(crate) scroll_y: Signal<Points>,
    /// The horizontal scroll view's offset.
    pub(crate) scroll_x: Signal<Points>,
    pub(crate) initial_x: Signal<InitialScroll>,
    pub(crate) initial_y: Signal<InitialScroll>,
    /// The vertical scroll view's size.
    pub(crate) viewport: Signal<Size<Points>>,
    /// The width the text area shows (wrapping and horizontal scrolling).
    pub(crate) text_width: Signal<Points>,
    /// Horizontal bounds of the text area, excluding the gutter.
    pub(crate) text_viewport_span: Signal<(f32, f32)>,
    /// Where the rows' box is in the vertical scroll view's content.
    pub(crate) rows_top: Signal<Points>,
    /// The editor has the keyboard focus.
    pub(crate) focused: Signal<bool>,
    /// The carets show (they blink while the editor has the focus).
    pub(crate) blink: Signal<bool>,
    /// What the sink input holds (its controlled value).
    pub(crate) sink_value: Signal<String>,
    sink: Rc<RefCell<Sink>>,
    drag: Rc<Cell<Option<Drag>>>,
    /// The last text copied from carets (whole lines), to paste it as
    /// lines again.
    line_copy: Rc<RefCell<Option<String>>>,
    // Clipboard text alone cannot distinguish a line cut from a later
    // linear copy of the same bytes.
    clipboard_serial: Rc<Cell<u64>>,
    /// Whether a highlighting pass is scheduled.
    highlighting: Rc<Cell<bool>>,
    pub(crate) vscroll: ElementRef,
    pub(crate) hscroll: ElementRef,
    pub(crate) input: ElementRef,
    blink_task: Rc<RefCell<Option<Spawned<()>>>>,
    /// Linux: stops the blinking ten seconds after the last edit, caret
    /// move or focus change.
    blink_stop: Rc<RefCell<Option<Spawned<()>>>>,
    /// What language features are built on (`hooks.rs`).
    pub(crate) hooks: super::hooks::Hooks,
    /// The selections moves left, for `undoSelection`.
    pub(crate) sel_history: Rc<RefCell<SelectionHistory>>,
    /// What `expandSelection` grew from, for `shrinkSelection`.
    pub(crate) expansions: Rc<RefCell<ExpandStack>>,
    /// Where the rows' box starts in the text area (the content's padding):
    /// what turns an x of the rows into the horizontal scroll view's.
    pub(crate) rows_left: Signal<Points>,
    /// The height of the vertical scroll view's content.
    pub(crate) content_height: Signal<Points>,
    /// Scrolling while a drag selects past the viewport's edge.
    autoscroll: Rc<RefCell<AutoScroll>>,
    /// The selection a touch made, its handles and their drag.
    pub(crate) touch: super::touch::Touch,
    /// The rows made last.
    rows_window: crate::window::RowWindow,
    /// Completion: the session, the list, inline completion.
    pub(crate) completion: super::completion::Completion,
    /// The definition link: the hover request out, the range underlined.
    pub(crate) definition: super::definition::Definition,
}

impl Ed {
    pub(crate) fn new(props: EditorProps, cx: Scope<EditorEvent>) -> Ed {
        // Untracked as the props: the font effect measures again on a change.
        let font = untracked(|| {
            drawn_font(
                font_family(props.font_family.get_untracked()),
                props.font_size.get_untracked(),
                props.line_height.get_untracked(),
            )
        });
        let measure = measurer(&font);
        let text = props
            .value
            .get_untracked()
            .or_else(|| props.default_value.get_untracked())
            .unwrap_or_default();
        let name = props.language.get_untracked();
        let override_name = props.highlight_language.get_untracked();
        let (language, syntax) = untracked(|| {
            super::languages::resolve_editor(name.as_deref(), override_name.as_deref())
        });
        let options = options_of(&props, language);
        let mut state = State::new(&text, language, options, font, measure);
        if let Some(external) = use_context::<super::ExternalBuffer>() {
            let snapshot = external
                .0
                .snapshot()
                .expect("texzi initial document snapshot");
            state.buffer.external = Some(external);
            state.buffer.install_external(super::ExternalUpdate {
                snapshot,
                edits: None,
            });
            state.selections = state.buffer.take_external_selection().unwrap();
        }
        state.set_language(language, syntax);
        state.reported = Some((state.buffer.version(), text));
        let sel_history = SelectionHistory::new(&state.selections);
        let mut initial_scroll = props
            .initial_scroll_offset
            .get_untracked()
            .unwrap_or_default();
        // Seed the very first scroll command from the new typography. A
        // restored session or a same-size switch keeps its exact pixel offset.
        let mut initial_width = px(0.0);
        if let Some(anchor) = props.initial_scroll_anchor.get_untracked()
            && anchor.offset == initial_scroll
            && anchor.line_height != state.line_height()
        {
            if props.soft_wrap.get_untracked() && anchor.width > px(0.0) {
                initial_width = anchor.width;
                state.display.set_wrap_width(Some(initial_width));
            }
            state.display.rebuild(&state.buffer);
            let h = state.line_height();
            let y = match anchor.caret {
                Some(old_y) => {
                    let y = old_y.min((anchor.height - h).max(px(0.0)));
                    state.primary_caret_point().y - y
                }
                None => state.caret_point(state.offset_of(anchor.first)).y + anchor.delta.min(h),
            };
            initial_scroll.y = (anchor.rows_top + y).max(px(0.0));
        }
        let initial_x = if props.soft_wrap.get_untracked() {
            InitialScroll::Settled
        } else {
            InitialScroll::new(initial_scroll.x)
        };
        let initial_y = InitialScroll::new(initial_scroll.y);
        let ed = Ed {
            st: Rc::new(RefCell::new(state)),
            props,
            cx,
            text_rev: signal(0),
            hl_rev: signal(0),
            sel_rev: signal(0),
            marks_rev: signal(0),
            scroll_y: signal(initial_y.offset().unwrap_or_default()),
            scroll_x: signal(initial_x.offset().unwrap_or_default()),
            initial_x: signal(initial_x),
            initial_y: signal(initial_y),
            viewport: signal(Size::default()),
            text_width: signal(initial_width),
            text_viewport_span: signal((0.0, 0.0)),
            rows_top: signal(px(0.0)),
            focused: signal(false),
            blink: signal(true),
            sink_value: signal(String::new()),
            sink: Rc::default(),
            drag: Rc::default(),
            line_copy: Rc::default(),
            clipboard_serial: Rc::default(),
            highlighting: Rc::default(),
            vscroll: element_ref(),
            hscroll: element_ref(),
            input: element_ref(),
            blink_task: Rc::default(),
            blink_stop: Rc::default(),
            hooks: super::hooks::Hooks::new(),
            sel_history: Rc::new(RefCell::new(sel_history)),
            expansions: Rc::default(),
            rows_left: signal(px(0.0)),
            content_height: signal(px(0.0)),
            autoscroll: Rc::default(),
            touch: super::touch::Touch::new(),
            rows_window: Default::default(),
            completion: super::completion::Completion::new(),
            definition: super::definition::Definition::new(),
        };
        ed.follow_external();
        ed.follow_props();
        ed.follow_hooks();
        ed.follow_completion();
        ed.follow_definition();
        ed.bind_keys();
        ed.load_syntaxes();
        ed
    }

    fn follow_external(&self) {
        let ext = self.st.borrow().buffer.external.clone();
        if let Some(ext) = ext {
            let ed = self.clone();
            effect(move || {
                ext.0.track();
                let snapshot = match ext.0.snapshot() {
                    Ok(s) => s,
                    Err(e) => {
                        log::error!("texzi refresh: {e}");
                        return;
                    }
                };
                let text_changed;
                {
                    let mut st = ed.st.borrow_mut();
                    text_changed = st.buffer.version() != snapshot.revision;
                    if !text_changed && st.buffer.external_epoch == snapshot.view_epoch {
                        return;
                    }
                    if text_changed {
                        let changes = st.buffer.install_external(super::ExternalUpdate {
                            snapshot,
                            edits: None,
                        });
                        st.changed(&changes);
                        st.selections = st.buffer.take_external_selection().unwrap();
                    } else {
                        st.selections = snapshot.internal_selections();
                        st.buffer.external_epoch = snapshot.view_epoch;
                    }
                }
                ed.empty_sink();
                if text_changed {
                    ed.bump_text();
                    ed.marks_rev.update(|r| *r += 1);
                    ed.schedule_highlight();
                }
                ed.sel_rev.update(|r| *r += 1);
            });
        }
    }
    // Props.

    /// Effects carrying the props into the state, each read on its own so a
    /// prop's change does only its own work.
    fn follow_props(&self) {
        let ed = self.clone();
        effect(move || {
            let value = ed.props.value.get();
            if let Some(value) = value {
                ed.take_value(&value);
            }
        });
        let ed = self.clone();
        effect(move || {
            let name = ed.props.language.get();
            // The engine's languages too: a registration since finds the
            // language again.
            let override_name = ed.props.highlight_language.get();
            let (language, syntax) =
                super::languages::resolve_editor(name.as_deref(), override_name.as_deref());
            let changed = {
                let mut st = ed.st.borrow_mut();
                let changed = !std::ptr::eq(st.language, language) || !st.syntax.same(&syntax);
                st.set_language(language, syntax);
                st.options = options_of(&ed.props, language);
                changed
            };
            if changed {
                ed.load_syntaxes();
                ed.bump_text();
                ed.schedule_highlight();
            }
        });
        let ed = self.clone();
        effect(move || {
            // Every option that is not the text's.
            let _ = (
                ed.props.read_only.get(),
                ed.props.tab_size.get(),
                ed.props.hard_tabs.get(),
                ed.props.auto_close.get(),
                ed.props.auto_indent.get(),
            );
            let mut st = ed.st.borrow_mut();
            let options = options_of(&ed.props, st.language);
            let indent_changed = options.tab_size != st.options.tab_size;
            st.options = options;
            let stops = ed
                .props
                .tab_display_width
                .get()
                .unwrap_or(st.options.tab_size)
                .clamp(1, 16);
            if indent_changed || stops != st.display.tab_size() {
                let offset = ed.reflow_position(&mut st, true, |st| {
                    st.display.set_tab_size(stops);
                    if indent_changed {
                        st.relayout();
                    } else {
                        st.display.rebuild(&st.buffer);
                    }
                });
                drop(st);
                ed.finish_reflow(offset);
            }
        });
        let ed = self.clone();
        effect(move || {
            let folding = ed.props.folding.get();
            let mut st = ed.st.borrow_mut();
            if st.folding != folding {
                st.folding = folding;
                // Also forgets where folds could start while it was off.
                st.clear_folds();
                if !folding {
                    st.relayout();
                }
                drop(st);
                ed.bump_text();
                ed.report_folds();
            }
        });
        let ed = self.clone();
        effect(move || {
            let on = ed.props.highlighting.get();
            let changed = {
                let mut st = ed.st.borrow_mut();
                let changed = st.highlighting != on;
                st.highlighting = on;
                if changed && !on {
                    st.highlighter = None;
                }
                changed
            };
            if changed {
                if on {
                    ed.load_syntaxes();
                }
                ed.hl_rev.update(|r| *r += 1);
            }
        });
        let ed = self.clone();
        effect(move || {
            let ranges = ed.props.fold_ranges.get();
            ed.st
                .borrow_mut()
                .set_app_folds(ranges.map(|ranges| ranges.iter().map(fold_range).collect()));
            // The gutter's markers.
            ed.bump_text();
        });
        let ed = self.clone();
        effect(move || {
            // The user's text size (`fontScale`) too: the texts grow with it.
            let font = drawn_font(
                font_family(ed.props.font_family.get()),
                ed.props.font_size.get(),
                ed.props.line_height.get(),
            );
            let mut st = ed.st.borrow_mut();
            st.display.set_cells(crate::terminal::is_terminal());
            if st.font != font {
                // While settings owns focus, a visible caret in the inactive
                // editor must not displace the first row the user was reading.
                let editing = ed.focused.get_untracked();
                let offset = ed.reflow_position(&mut st, editing, |st| {
                    st.display.set_measure(measurer(&font));
                    st.font = font;
                    st.relayout();
                });
                drop(st);
                ed.finish_reflow(offset);
            }
        });
        let ed = self.clone();
        // The first effect installs the external snapshot, even if it is
        // unwrapped and the viewport has not reported its width yet.
        let was_unwrapped = Cell::new(false);
        effect(move || {
            let wrap = ed.props.soft_wrap.get();
            let width = ed.text_width.get();
            let feedback = was_unwrapped.replace(!wrap) && !wrap;
            let offset = ed.reflow_position(&mut ed.st.borrow_mut(), false, |st| {
                let wrap_width = (wrap && width.0 > 0.0).then_some(width);
                st.display.set_wrap_width(wrap_width);
                if !feedback || !st.display.has_fixed_rows_for(&st.buffer) {
                    st.display.rebuild(&st.buffer);
                }
            });
            ed.finish_reflow(offset);
        });
        let ed = self.clone();
        effect(move || {
            let search = ed.props.search.get();
            let result = {
                let mut st = ed.st.borrow_mut();
                st.set_search(search);
                st.search_result()
            };
            ed.marks_rev.update(|r| *r += 1);
            ed.cx.emit(EditorEvent::SearchChange(result));
        });
        let ed = self.clone();
        effect(move || {
            let items = ed.props.diagnostics.get();
            {
                let mut st = ed.st.borrow_mut();
                let marks = diagnostics::resolve(&st.buffer, &items, |d| d.range);
                st.set_diagnostics(marks);
            }
            ed.marks_rev.update(|r| *r += 1);
        });
        let ed = self.clone();
        effect(move || {
            let items = ed.props.decorations.get();
            {
                let mut st = ed.st.borrow_mut();
                let indexes: Vec<usize> = (0..items.len()).collect();
                let marks = diagnostics::resolve(&st.buffer, &indexes, |i| items[*i].range);
                st.set_decorations(marks, items);
            }
            ed.marks_rev.update(|r| *r += 1);
            ed.bump_text();
        });
    }

    /// The app's `value`: taken as an edit unless it is the text already
    /// (the app passing back what `onChange` reported).
    fn take_value(&self, value: &str) {
        let changes = {
            let mut st = self.st.borrow_mut();
            let version = st.buffer.version();
            if st
                .reported
                .as_ref()
                .is_some_and(|(v, text)| *v == version && text.as_ref() == value)
            {
                return;
            }
            let before = st.selections.clone();
            let changes = st.buffer.set_text(value, &before, &before);
            st.changed(&changes);
            st.reported = Some((st.buffer.version(), value.to_owned().into()));
            changes
        };
        if !changes.is_empty() {
            self.bump_text();
            self.bump_selection();
            self.schedule_highlight();
        }
    }

    // Revisions.

    pub(crate) fn bump_text(&self) {
        self.text_rev.update(|r| *r += 1);
    }

    pub(crate) fn bump_selection(&self) {
        self.st.borrow_mut().selections.clear_rectangle();
        self.sel_rev.update(|r| *r += 1);
    }

    // Keys.

    /// The editor's keys, bound while it has the focus (they would take
    /// arrows and Tab from every other input otherwise).
    fn bind_keys(&self) {
        let ed = self.clone();
        effect(move || {
            if !ed.focused.get() {
                return;
            }
            let apple = matches!(os(), Os::Ios | Os::MacOs);
            let reserved = ed.props.application_shortcuts.get();
            let owned = |stroke: &str| {
                use nsh_core::keymap::Keystroke;
                !reserved.is_empty()
                    && Keystroke::parse_with(stroke, apple).is_ok_and(|key| {
                        let canonical = key.to_string();
                        reserved.iter().any(|item| item.as_str() == canonical)
                    })
            };
            // Escape is bound below, only while it has carets or a
            // selection to collapse.
            for binding in keymap::default_bindings(apple)
                .into_iter()
                .filter(|b| b.command != Command::SingleSelection && !owned(b.keys))
            {
                let e = ed.clone();
                let command = binding.command;
                on_key_with(
                    binding.keys,
                    KeyOptions {
                        when: When::Always,
                        repeat: binding.repeat,
                        for_focus: true,
                        ..Default::default()
                    },
                    move |_| e.run(command),
                );
            }
            for binding in keymap::editor_bindings(apple) {
                if owned(binding.keys) {
                    continue;
                }
                let e = ed.clone();
                let command = binding.command;
                on_key_with(binding.keys, always(binding.repeat), move |_| {
                    e.run_public(command)
                });
            }
            let e = ed.clone();
            on_key_with("mod+c", always(false), move |_| e.copy());
            let e = ed.clone();
            on_key_with("mod+x", always(false), move |_| e.cut());
        });
        // Escape collapses several carets or a selection to one caret;
        // with nothing to collapse it is left to the page (a dialog closes,
        // the focus can leave the editor), so the editor is no trap.
        let collapsible = {
            let ed = self.clone();
            computed(move || {
                ed.sel_rev.get();
                let st = ed.st.borrow();
                let all = st.selections.all();
                st.selections.is_rectangular() || all.len() > 1 || all.iter().any(|s| !s.is_empty())
            })
        };
        let ed = self.clone();
        effect(move || {
            if !ed.focused.get() || !collapsible.get() {
                return;
            }
            let e = ed.clone();
            on_key_with("escape", always(false), move |_| {
                e.run(Command::SingleSelection)
            });
        });
    }

    // Running commands.

    /// Runs `command` at the selections.
    pub(crate) fn run(&self, command: Command) {
        if command == Command::SingleSelection
            && self.drag.get().is_some_and(|drag| drag.block.is_some())
        {
            self.release();
        }
        let rectangle = self.st.borrow().selections.is_rectangular();
        let outcome = {
            let mut st = self.st.borrow_mut();
            let page = st.page_rows(self.viewport.get_untracked().height);
            st.editing(page, |e| e.run(command))
        };
        if command == Command::SingleSelection && rectangle && outcome == Outcome::Nothing {
            self.bump_selection();
            self.report_selections();
        }
        self.after(outcome);
    }

    /// What follows a command: the state brought up to date, the view
    /// told, the app told, the caret shown.
    pub(crate) fn after(&self, outcome: Outcome) {
        self.after_selection(outcome, false);
    }

    fn after_selection(&self, outcome: Outcome, pointer: bool) {
        match outcome {
            Outcome::Nothing => {}
            Outcome::Moved => {
                let unfolded = {
                    let mut st = self.st.borrow_mut();
                    st.buffer.break_undo_group();
                    let head = st.primary_head();
                    let unfolded = st.reveal(head);
                    self.sel_history.borrow_mut().record(&st.selections);
                    unfolded
                };
                self.empty_sink();
                // Only an unfold changes the rows: a move bumping the text
                // made every row in view lay its text out again.
                if unfolded {
                    self.bump_text();
                }
                self.bump_selection();
                self.report_selection(pointer);
                self.report_search_position();
                self.report_folds();
                self.show_caret();
                self.completion_moved();
            }
            Outcome::Edited(changes) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.changed(&changes);
                    let head = st.primary_head();
                    st.reveal(head);
                    self.sel_history.borrow_mut().reset(&st.selections);
                }
                self.bump_text();
                self.sel_rev.update(|r| *r += 1);
                self.marks_rev.update(|r| *r += 1);
                self.report_text();
                self.report_selections();
                self.report_search();
                self.report_folds();
                self.schedule_highlight();
                self.show_caret();
                self.completion_edited(&changes);
            }
        }
        self.restart_blink();
        let ext = self.st.borrow().buffer.external.clone();
        if let Some(ext) = ext {
            ext.0.notify();
        }
    }

    /// Runs a public command.
    pub(crate) fn run_public(&self, command: EditorCommand) {
        use EditorCommand as E;
        let c = |c: Command| Some(c);
        let command = match command {
            E::MoveLeft => c(Command::Left { select: false }),
            E::MoveRight => c(Command::Right { select: false }),
            E::MoveUp => c(Command::Up { select: false }),
            E::MoveDown => c(Command::Down { select: false }),
            E::MoveWordLeft => c(Command::WordLeft { select: false }),
            E::MoveWordRight => c(Command::WordRight { select: false }),
            E::MoveLineStart => c(Command::LineStart { select: false }),
            E::MoveLineEnd => c(Command::LineEnd { select: false }),
            E::MovePageUp => c(Command::PageUp { select: false }),
            E::MovePageDown => c(Command::PageDown { select: false }),
            E::MoveDocumentStart => c(Command::DocumentStart { select: false }),
            E::MoveDocumentEnd => c(Command::DocumentEnd { select: false }),
            E::SelectLeft => c(Command::Left { select: true }),
            E::SelectRight => c(Command::Right { select: true }),
            E::SelectUp => c(Command::Up { select: true }),
            E::SelectDown => c(Command::Down { select: true }),
            E::SelectWordLeft => c(Command::WordLeft { select: true }),
            E::SelectWordRight => c(Command::WordRight { select: true }),
            E::SelectLineStart => c(Command::LineStart { select: true }),
            E::SelectLineEnd => c(Command::LineEnd { select: true }),
            E::SelectPageUp => c(Command::PageUp { select: true }),
            E::SelectPageDown => c(Command::PageDown { select: true }),
            E::SelectDocumentStart => c(Command::DocumentStart { select: true }),
            E::SelectDocumentEnd => c(Command::DocumentEnd { select: true }),
            E::MoveToMatchingBracket => c(Command::MatchingBracket),
            E::SelectAll => c(Command::SelectAll),
            E::SelectLine => c(Command::SelectLine),
            E::SelectWord => c(Command::SelectWord),
            E::SelectNextOccurrence => c(Command::SelectNextOccurrence),
            E::SelectAllOccurrences => c(Command::SelectAllOccurrences),
            E::AddCaretAbove => c(Command::AddCaretAbove),
            E::AddCaretBelow => c(Command::AddCaretBelow),
            E::SingleSelection => c(Command::SingleSelection),
            E::DeleteBackward => c(Command::Backspace),
            E::DeleteForward => c(Command::Delete),
            E::DeleteWordLeft => c(Command::DeleteWordLeft),
            E::DeleteWordRight => c(Command::DeleteWordRight),
            E::DeleteToLineStart => c(Command::DeleteToLineStart),
            E::DeleteToLineEnd => c(Command::DeleteToLineEnd),
            E::DeleteLine => c(Command::DeleteLine),
            E::Newline => c(Command::Newline),
            E::NewlineBelow => c(Command::NewlineBelow),
            E::NewlineAbove => c(Command::NewlineAbove),
            E::Indent => c(Command::Indent),
            E::Outdent => c(Command::Outdent),
            E::ToggleComment => c(Command::ToggleComment),
            E::MoveLinesUp => c(Command::MoveLinesUp),
            E::MoveLinesDown => c(Command::MoveLinesDown),
            E::DuplicateLinesUp => c(Command::DuplicateLinesUp),
            E::DuplicateLinesDown => c(Command::DuplicateLinesDown),
            E::JoinLines => c(Command::JoinLines),
            E::TransposeCharacters => c(Command::TransposeChars),
            E::Undo => c(Command::Undo),
            E::Redo => c(Command::Redo),
            E::Fold => {
                let line = self.primary_line();
                self.fold(line, Some(true));
                None
            }
            E::Unfold => {
                let line = self.primary_line();
                self.fold(line, Some(false));
                None
            }
            E::FoldAll => {
                self.fold_all(true);
                None
            }
            E::UnfoldAll => {
                self.fold_all(false);
                None
            }
            E::FoldRecursive => {
                let line = self.primary_line();
                self.fold_with(|st| st.fold_recursive(line));
                None
            }
            E::UnfoldRecursive => {
                let line = self.primary_line();
                self.fold_with(|st| st.unfold_recursive(line));
                None
            }
            E::FoldSelection => {
                self.fold_with(State::fold_selections);
                None
            }
            E::FindNext => {
                self.find(true);
                None
            }
            E::FindPrevious => {
                self.find(false);
                None
            }
            E::Copy => {
                self.copy();
                None
            }
            E::Cut => {
                self.cut();
                None
            }
            E::Paste => {
                self.paste_clipboard();
                None
            }
            E::SelectPreviousOccurrence => c(Command::SelectPreviousOccurrence),
            E::UndoSelection => {
                self.undo_selection(true);
                None
            }
            E::RedoSelection => {
                self.undo_selection(false);
                None
            }
            E::ExpandSelection => {
                self.expand_selection(true);
                None
            }
            E::ShrinkSelection => {
                self.expand_selection(false);
                None
            }
            E::SplitSelectionIntoLines => c(Command::SplitSelectionIntoLines),
            E::FindWithSelection => {
                self.find_with_selection();
                None
            }
            E::MoveSubwordLeft => c(Command::SubwordLeft { select: false }),
            E::MoveSubwordRight => c(Command::SubwordRight { select: false }),
            E::SelectSubwordLeft => c(Command::SubwordLeft { select: true }),
            E::SelectSubwordRight => c(Command::SubwordRight { select: true }),
            E::MoveParagraphUp => c(Command::ParagraphUp { select: false }),
            E::MoveParagraphDown => c(Command::ParagraphDown { select: false }),
            E::SelectParagraphUp => c(Command::ParagraphUp { select: true }),
            E::SelectParagraphDown => c(Command::ParagraphDown { select: true }),
            E::SortLinesAscending => c(Command::SortLines { descending: false }),
            E::SortLinesDescending => c(Command::SortLines { descending: true }),
            E::TransformToUppercase => c(Command::ChangeCase(Case::Upper)),
            E::TransformToLowercase => c(Command::ChangeCase(Case::Lower)),
            E::TransformToTitleCase => c(Command::ChangeCase(Case::Title)),
            E::TrimTrailingWhitespace => c(Command::TrimTrailingWhitespace),
            E::ToggleBlockComment => c(Command::ToggleBlockComment),
            E::ShowCompletions => {
                self.show_completions();
                None
            }
            E::GoToDefinition => {
                self.go_to_definition();
                None
            }
            E::ShowCodeActions => {
                self.show_code_actions();
                None
            }
        };
        if let Some(command) = command {
            self.run(command);
        }
    }

    fn primary_line(&self) -> usize {
        let st = self.st.borrow();
        st.buffer.line_of(st.primary_head())
    }

    // Typing.

    /// Typed text (the sink's), at every selection.
    pub(crate) fn type_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let outcome = {
            let mut st = self.st.borrow_mut();
            st.composition = None;
            st.editing(1, |e| e.insert(text))
        };
        let edited = matches!(outcome, Outcome::Edited(_));
        self.after_typing(outcome);
        if edited {
            self.completion_typed(text);
        }
    }

    /// [`Self::after`] for typing, which keeps the sink as it is (the text
    /// it holds is what was just typed, which an input method may still
    /// replace).
    fn after_typing(&self, outcome: Outcome) {
        if let Outcome::Edited(changes) = outcome {
            {
                let mut st = self.st.borrow_mut();
                st.changed(&changes);
                self.sel_history.borrow_mut().reset(&st.selections);
            }
            self.bump_text();
            self.bump_selection();
            self.marks_rev.update(|r| *r += 1);
            self.report_text();
            self.report_selections();
            self.report_search();
            self.schedule_highlight();
            self.show_caret();
            self.restart_blink();
        }
        // Also refresh after a version/epoch rejection. Never retry an old plan.
        let ext = self.st.borrow().buffer.external.clone();
        if let Some(ext) = ext {
            ext.0.notify();
        }
    }

    /// The sink's text changed to `text`: what was typed (or replaced by an
    /// input method, or autocorrected) at the caret.
    pub(crate) fn sink_changed(&self, text: &str) {
        // Platforms report the uncommitted text (pinyin, kana) as the sink's
        // while it lasts; the text takes only the commit.
        if self.sink.borrow().composing {
            self.sink.borrow_mut().held = Some(text.to_owned());
            self.sink_value.set(text.to_owned());
            return;
        }
        self.sink_edited(text);
    }

    /// Applies the sink's `text`: what was deleted and typed since, at the
    /// place in it the editor's caret stands for.
    fn sink_edited(&self, text: &str) {
        let edit = {
            let mut sink = self.sink.borrow_mut();
            let (base, caret) = match sink.emptied.take() {
                // The platform dropped the empty value: the text still extends
                // what it held. A text equal to what it held was typed again
                // into the emptied sink: platforms report each edit, so an
                // edit to the text the platform kept would show. Linux reports
                // the edits made before it is idle as one: there, the text
                // deleted and typed again before the empty value arrives reads
                // the same, and is inserted a second time.
                Some(old) if text != old && text.starts_with(old.as_str()) => {
                    let len = old.len();
                    (old, len)
                }
                Some(_) => (String::new(), 0),
                None => {
                    let caret = sink.caret.take();
                    let old = std::mem::take(&mut sink.text);
                    let caret = caret.unwrap_or(old.len());
                    (old, caret)
                }
            };
            let edit = sink_edit(&base, caret, text);
            sink.reported = None;
            sink.text = text.to_owned();
            sink.caret = (edit.caret < text.len()).then_some(edit.caret);
            edit
        };
        self.sink_value.set(text.to_owned());
        for _ in 0..edit.backspaces {
            self.run(Command::Backspace);
        }
        for _ in 0..edit.deletes {
            self.run(Command::Delete);
        }
        let inserted = edit.inserted;
        if inserted == "\n" {
            self.run(Command::Newline);
        } else if !inserted.is_empty() {
            // A line break typed on a soft keyboard comes as text.
            let mut parts = inserted.split('\n').peekable();
            while let Some(part) = parts.next() {
                self.type_text(part);
                if parts.peek().is_some() {
                    self.run(Command::Newline);
                }
            }
        }
        let long = self.sink.borrow().text.len() > SINK_LIMIT;
        if long {
            self.empty_sink();
        }
    }

    /// The sink's own caret moved to `selection` (UTF-16 offsets in its
    /// text): one the platform placed itself, without a key the editor
    /// hears (an input method that types "（）" and puts its caret between
    /// them). A single caret moves by as much, so what is typed next goes in
    /// where the caret is drawn. While an input method composes its caret
    /// is the composition's; a selection in the sink, a move past what the
    /// sink is known to hold (its text is reported after it), across text
    /// the editor does not hold the same way, or with several carets is
    /// left alone.
    pub(crate) fn sink_selection(&self, selection: &nsh_core::element::Selection) {
        let forward = {
            let mut sink = self.sink.borrow_mut();
            sink.reported = None;
            if sink.composing || selection.start != selection.end {
                return;
            }
            // Where the editor's caret already stands for (typing at it), or
            // past what the sink holds: nothing to follow.
            let Some(to) = utf16_to_byte(&sink.text, selection.end as usize) else {
                return;
            };
            let from = sink.caret.unwrap_or(sink.text.len());
            if to == from {
                return;
            }
            sink.reported = Some(selection.end);
            to > from
        };
        // AppKit reports the caret an insertion leaves before the insertion's
        // text, which may come a turn later: a change of the text drops the
        // report (it puts the caret there itself), and a move forward, as an
        // insertion's report reads, waits for one. A move back (an input
        // method stepping into the pair it typed) is read next turn.
        let delay = if forward {
            SINK_TEXT_WAIT
        } else {
            Duration::ZERO
        };
        let ed = self.clone();
        drop(set_timeout(delay, move || ed.follow_sink_caret()));
    }

    /// Moves the editor's caret to where the sink's own caret was last
    /// reported, read against the text the sink holds now.
    fn follow_sink_caret(&self) {
        let (from, to, moved) = {
            let mut sink = self.sink.borrow_mut();
            let Some(reported) = sink.reported.take() else {
                return;
            };
            if sink.composing {
                return;
            }
            let Some(to) = utf16_to_byte(&sink.text, reported as usize) else {
                return;
            };
            let from = sink.caret.unwrap_or(sink.text.len());
            (from, to, sink.text[from.min(to)..from.max(to)].to_owned())
        };
        if from == to {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            if st.selections.len() != 1 {
                return;
            }
            let caret = st.selections.primary();
            if caret.anchor != caret.head {
                return;
            }
            let head = caret.head;
            let (target, range) = if to < from {
                let Some(target) = head.checked_sub(moved.len()) else {
                    return;
                };
                (target, target..head)
            } else {
                (head + moved.len(), head..head + moved.len())
            };
            if range.end > st.buffer.len() || st.buffer.slice(range) != moved {
                return;
            }
            st.selections = Selections::new(vec![Selection::caret(target)], 0);
        }
        {
            let mut sink = self.sink.borrow_mut();
            sink.caret = (to < sink.text.len()).then_some(to);
            sink.following = true;
        }
        self.after(Outcome::Moved);
        self.sink.borrow_mut().following = false;
    }

    /// Empties the sink (the caret moved away from what it holds), unless
    /// an input method is composing there.
    pub(crate) fn empty_sink(&self) {
        let mut sink = self.sink.borrow_mut();
        if sink.composing || sink.following || sink.text.is_empty() {
            return;
        }
        sink.caret = None;
        sink.reported = None;
        sink.emptied = Some(std::mem::take(&mut sink.text));
        drop(sink);
        self.sink_value.set(String::new());
    }

    /// An input method's composition started, changed or ended: its text
    /// shows at the caret and the text waits for the commit, which asks for
    /// no completions (the input method offers its own candidates).
    pub(crate) fn composition(&self, composing: bool, text: &str) {
        if let Some(external) = self.st.borrow().buffer.external.clone() {
            external.0.composition_changed(composing);
        }
        if std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1")) {
            log::info!(
                "TX04_IME_EDITOR_EVENT composing={} preedit_utf16={} cached_revision={}",
                composing,
                text.encode_utf16().count(),
                self.st.borrow().buffer.version()
            );
        }
        let (started, held) = {
            let mut sink = self.sink.borrow_mut();
            let started = composing && !sink.composing;
            sink.composing = composing;
            (started, if composing { None } else { sink.held.take() })
        };
        if started {
            self.hide_completions();
            self.hide_inline_completion();
        }
        if let Some(held) = held {
            self.st.borrow_mut().buffer.external_ime = true;
            self.without_completions(|| self.sink_edited(&held));
            self.st.borrow_mut().buffer.external_ime = false;
        }
        {
            let mut st = self.st.borrow_mut();
            st.composition = (composing && !text.is_empty()).then(|| text.to_owned());
        }
        // A preedit repaints the caret but does not move the selection.
        // Keep the rectangle until the committed text has been planned.
        self.sel_rev.update(|r| *r += 1);
    }

    /// A key the sink reports (soft keyboards: Backspace in an empty
    /// sink, which changes nothing there).
    pub(crate) fn sink_key(&self, key: &str) {
        // A Backspace in a composition deletes what is composed.
        let sink = self.sink.borrow();
        let empty = sink.text.is_empty() && !sink.composing;
        drop(sink);
        if key == "Backspace" && empty {
            self.run(Command::Backspace);
        }
    }

    /// Text the app inserts (`insert`): plain, at every selection.
    pub(crate) fn insert_plain(&self, text: &str) {
        let outcome = {
            let mut st = self.st.borrow_mut();
            let ranges: Vec<_> = st
                .selections
                .replacement_groups()
                .map(|(_, selection)| (selection.range(), text.to_owned()))
                .collect();
            st.editing(1, |e| e.replace(ranges))
        };
        self.after(outcome);
    }

    // The clipboard.

    fn next_clipboard_write(&self) -> u64 {
        let serial = self.clipboard_serial.get().wrapping_add(1);
        self.clipboard_serial.set(serial);
        serial
    }

    pub(crate) fn copy(&self) {
        let (text, line_wise) = self.st.borrow_mut().editing(1, |e| e.copy_selections());
        if text.is_empty() {
            return;
        }
        let line = line_wise.then(|| text.clone());
        if os() == Os::Windows {
            let write = self.next_clipboard_write();
            let answer = set_clipboard(text);
            let ed = self.clone();
            spawn(async move {
                if answer.await == ClipboardWrite::Written && ed.clipboard_serial.get() == write {
                    *ed.line_copy.borrow_mut() = line;
                }
            });
        } else {
            *self.line_copy.borrow_mut() = line;
            drop(set_clipboard(text));
        }
    }

    pub(crate) fn cut(&self) {
        if os() == Os::Windows {
            self.cut_after_clipboard_write();
            return;
        }
        let (text, line_wise, outcome) = self.st.borrow_mut().editing(1, |e| e.cut_selections());
        if !text.is_empty() {
            *self.line_copy.borrow_mut() = line_wise.then(|| text.clone());
            drop(set_clipboard(text));
        }
        self.after(outcome);
    }

    // Windows can refuse a write while another process owns the clipboard.
    // Only a confirmed write for this mounted selection authorizes deletion.
    fn cut_after_clipboard_write(&self) {
        let Some(input) = self.input.node() else {
            return;
        };
        let (text, line_wise, version, epoch, selections, read_only) = {
            let mut st = self.st.borrow_mut();
            let (text, line_wise) = st.editing(1, |e| e.copy_selections());
            (
                text,
                line_wise,
                st.buffer.version(),
                st.buffer.external_epoch,
                st.selections.clone(),
                st.options.read_only,
            )
        };
        if text.is_empty() {
            return;
        }
        let serial = self.sel_rev.get_untracked();
        let line = line_wise.then(|| text.clone());
        let write = self.next_clipboard_write();
        let answer = set_clipboard(text);
        let ed = self.clone();
        spawn(async move {
            if answer.await != ClipboardWrite::Written
                || ed.clipboard_serial.get() != write
                || ed.input.node() != Some(input)
            {
                return;
            }
            *ed.line_copy.borrow_mut() = line;
            if read_only
                || ed.props.read_only.get_untracked()
                || ed.sel_rev.get_untracked() != serial
                || ed.sink.borrow().composing
            {
                return;
            }
            let outcome = {
                let mut st = ed.st.borrow_mut();
                if st.buffer.version() != version
                    || st.buffer.external_epoch != epoch
                    || st.selections != selections
                {
                    return;
                }
                st.editing(1, |e| e.delete_copied(line_wise))
            };
            ed.after(outcome);
        });
    }

    /// Pastes `text` (what the sink reports a paste of).
    pub(crate) fn paste(&self, text: &str) {
        let line_wise = self.line_copy.borrow().as_deref() == Some(text);
        let outcome = self
            .st
            .borrow_mut()
            .editing(1, |e| e.paste_selections(text, line_wise));
        self.after(outcome);
    }

    /// Pastes the clipboard's text (the `paste` command).
    pub(crate) fn paste_clipboard(&self) {
        let ed = self.clone();
        spawn(async move {
            let text = clipboard_string().await;
            ed.paste(&text);
        });
    }

    // Presses.

    /// A press at `at` in the rows' box.
    pub(crate) fn press(
        &self,
        at: Point<Points>,
        page: Point<Points>,
        modifiers: nsh_core::keymap::Modifiers,
        clicks: u32,
    ) {
        self.focus();
        {
            let mut st = self.st.borrow_mut();
            let offset = st.offset_at(at);
            let word_chars = st.language.word_chars;
            let selection = match clicks {
                2 => {
                    let range = super::movement::word_range(&st.buffer, offset, word_chars);
                    Selection::new(range.start, range.end)
                }
                n if n >= 3 => {
                    let line = st.buffer.line_of(offset);
                    let range = super::movement::lines_range(&st.buffer, line, line);
                    let end = if line + 1 < st.buffer.line_count() {
                        st.buffer.line_start(line + 1)
                    } else {
                        st.buffer.len()
                    };
                    Selection::new(range.start.min(st.buffer.line_start(line)), end)
                }
                _ => Selection::caret(offset),
            };
            let added = modifiers.alt;
            // Alt+Shift drags a block; Linux also takes Control+Alt, as
            // GPUI Kit does, where window managers keep Alt drags.
            let block = modifiers.alt
                && clicks <= 1
                && (modifiers.shift || (modifiers.ctrl && matches!(os(), Os::Linux)));
            if block {
                st.selections = Selections::single(Selection::caret(offset));
            } else if modifiers.shift && clicks <= 1 {
                let primary = st.selections.primary();
                let mut all = st.selections.all().to_vec();
                let index = st.selections.primary_index();
                all[index] = primary.extend_to(offset);
                st.selections = Selections::new(all, index);
            } else if added {
                st.selections.push(selection);
            } else {
                st.selections = Selections::single(selection);
            }
            st.buffer.break_undo_group();
            self.drag.set(Some(Drag {
                origin: if modifiers.shift {
                    st.selections.primary()
                } else {
                    selection
                },
                clicks: clicks.max(1),
                shift: at - page,
                scroll: self.scroll_offset(),
                block: block.then_some(at),
                middle: None,
            }));
        }
        self.after_selection(Outcome::Moved, true);
    }

    /// The scroll views' offsets.
    pub(crate) fn scroll_offset(&self) -> Point<Points> {
        Point::new(self.scroll_x.get_untracked(), self.scroll_y.get_untracked())
    }

    pub(crate) fn begin_middle_rectangle(&self, at: Point<Points>, page: Point<Points>) {
        let st = self.st.borrow();
        let viewport = self.viewport.get_untracked();
        if self.drag.get().is_some()
            || st.composition.is_some()
            || viewport.width <= Points::ZERO
            || viewport.height <= Points::ZERO
        {
            return;
        }
        self.drag.set(Some(Drag {
            origin: st.selections.primary(),
            clicks: 1,
            shift: at - page,
            scroll: self.scroll_offset(),
            block: Some(at),
            middle: Some(MiddleRectangle {
                revision: st.buffer.version(),
                epoch: st.buffer.external_epoch,
                viewport,
                started: false,
            }),
        }));
    }

    pub(crate) fn move_middle_rectangle(&self, page: Point<Points>) {
        if self.drag.get().is_some_and(|drag| drag.middle.is_some()) {
            self.drag_to(page);
        }
    }

    pub(crate) fn end_middle_rectangle(&self, page: Option<Point<Points>>) {
        if let Some(page) = page {
            self.move_middle_rectangle(page);
        }
        if let Some(drag) = self.drag.get()
            && let Some(middle) = drag.middle
        {
            if middle.started {
                self.release();
            } else {
                self.drag.set(None);
            }
        }
    }

    /// The pointer moved to `page` (in the root view) while pressed.
    pub(crate) fn drag_to(&self, page: Point<Points>) {
        let Some(mut drag) = self.drag.get() else {
            return;
        };
        let at = page + drag.shift + (self.scroll_offset() - drag.scroll);
        if let Some(from) = drag.block {
            if let Some(mut middle) = drag.middle {
                let current = {
                    let st = self.st.borrow();
                    st.composition.is_none()
                        && st.buffer.version() == middle.revision
                        && st.buffer.external_epoch == middle.epoch
                        && self.viewport.get_untracked() == middle.viewport
                };
                if !current {
                    self.autoscroll.borrow_mut().stop();
                    self.drag.set(None);
                    return;
                }
                if !middle.started {
                    let motion = page + drag.shift - from;
                    if motion.x.0.abs().max(motion.y.0.abs()) < 3.0 {
                        return;
                    }
                    self.focus();
                    self.st.borrow_mut().buffer.break_undo_group();
                    middle.started = true;
                    drag.middle = Some(middle);
                    self.drag.set(Some(drag));
                }
            }
            let mut st = self.st.borrow_mut();
            st.selections = st.block_selection(from, at);
            drop(st);
            self.sel_rev.update(|r| *r += 1);
            self.report_selection(true);
            if let Some(mut middle) = drag.middle
                && self.drag.get().is_some()
            {
                // Reporting a different selection advances the Store's view epoch.
                middle.epoch = self.st.borrow().buffer.external_epoch;
                drag.middle = Some(middle);
                self.drag.set(Some(drag));
            }
            // Keep the physical pointer at its column as both scroll views move.
            self.follow_drag_edge(page);
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            let offset = st.offset_at(at);
            let word_chars = st.language.word_chars;
            let origin = drag.origin;
            let selection = match drag.clicks {
                1 => origin.extend_to(offset),
                2 => {
                    let word = super::movement::word_range(&st.buffer, offset, word_chars);
                    extend_by(origin, word.start, word.end, offset)
                }
                _ => {
                    let line = st.buffer.line_of(offset);
                    let start = st.buffer.line_start(line);
                    let end = if line + 1 < st.buffer.line_count() {
                        st.buffer.line_start(line + 1)
                    } else {
                        st.buffer.len()
                    };
                    extend_by(origin, start, end, offset)
                }
            };
            let index = st.selections.primary_index();
            let mut all = st.selections.all().to_vec();
            all[index] = selection;
            st.selections = Selections::new(all, index);
        }
        self.bump_selection();
        self.report_selection(true);
        // Past the viewport's edge the view scrolls on its own, rather than
        // jumping to the caret.
        self.follow_drag_edge(page);
    }

    /// The press ended.
    pub(crate) fn release(&self) {
        self.autoscroll.borrow_mut().stop();
        if self.drag.take().is_some() {
            // What the drag selected is a step `undoSelection` goes back from.
            let st = self.st.borrow();
            self.sel_history.borrow_mut().record(&st.selections);
        }
    }

    /// A secondary press at `at` (in the rows' box), `page` in the root
    /// view.
    pub(crate) fn context_menu(&self, at: Point<Points>, page: Point<Points>) {
        let position = {
            let st = self.st.borrow();
            let offset = st.offset_at(at);
            st.position(offset)
        };
        let event = EditorContextMenuEvent {
            position,
            x: page.x,
            y: page.y,
            ..Default::default()
        };
        self.cx.emit(EditorEvent::ContextMenu(event));
    }

    /// A press on the gutter's row `row`: the number selects its line.
    pub(crate) fn line_number_press(&self, row: usize) {
        let line = {
            let st = self.st.borrow();
            st.display.row(row).line
        };
        self.cx.emit(EditorEvent::LineNumberPress(line as u32));
    }

    // Focus.

    pub(crate) fn focus(&self) {
        self.input.focus();
    }

    pub(crate) fn blur(&self) {
        self.input.blur();
    }

    pub(crate) fn focus_changed(&self, focused: bool) {
        if self.focused.get_untracked() == focused {
            return;
        }
        self.focused.set(focused);
        self.cx.emit(if focused {
            EditorEvent::Focus
        } else {
            EditorEvent::Blur
        });
        if !focused {
            self.drag.set(None);
            self.autoscroll.borrow_mut().stop();
            self.completion_blurred();
        }
        self.restart_blink();
    }

    /// Shows the carets and blinks them while the editor has the focus. On
    /// Linux they stop blinking, shown, after ten seconds with no edit, caret
    /// move or focus change (GTK's `gtk-cursor-blink-timeout`, as the text
    /// inputs do): each blink draws a frame, so an editor left focused would
    /// otherwise wake the app and the GPU twice a second for as long as its
    /// window stays open.
    fn restart_blink(&self) {
        for task in [&self.blink_task, &self.blink_stop] {
            if let Some(task) = task.borrow_mut().take() {
                task.cancel();
            }
        }
        self.blink.set(true);
        if !self.focused.get_untracked() {
            return;
        }
        let blink = self.blink;
        let task = set_interval(Duration::from_millis(530), move || {
            blink.update(|b| *b = !*b);
        });
        *self.blink_task.borrow_mut() = Some(task);
        if os() == Os::Linux {
            let blinking = self.blink_task.clone();
            let stop = set_timeout(BLINK_TIMEOUT, move || {
                if let Some(task) = blinking.borrow_mut().take() {
                    task.cancel();
                }
                blink.set(true);
            });
            *self.blink_stop.borrow_mut() = Some(stop);
        }
    }

    // The ref's other methods.

    pub(crate) fn text(&self) -> String {
        self.st.borrow().buffer.text()
    }

    pub(crate) fn set_text(&self, text: &str) {
        let changes = {
            let mut st = self.st.borrow_mut();
            let before = st.selections.clone();
            let changes = st.buffer.set_text(text, &before, &before);
            st.changed(&changes);
            changes
        };
        if !changes.is_empty() {
            self.bump_text();
            self.bump_selection();
            self.report_text();
            self.schedule_highlight();
        }
    }

    pub(crate) fn selections(&self) -> Vec<EditorSelection> {
        self.st.borrow().editor_selections()
    }

    pub(crate) fn set_selections(&self, selections: &[EditorSelection]) {
        if selections.is_empty() {
            return;
        }
        self.st.borrow_mut().set_editor_selections(selections);
        self.after(Outcome::Moved);
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.st.borrow().buffer.can_undo()
    }

    pub(crate) fn can_redo(&self) -> bool {
        self.st.borrow().buffer.can_redo()
    }

    // Search.

    /// Selects the next (or previous) match after the primary selection.
    pub(crate) fn find(&self, forward: bool) {
        {
            let mut st = self.st.borrow_mut();
            if st.matches.is_empty() {
                return;
            }
            let primary = st.selections.primary();
            let index = if forward {
                // From after the match the selection is on, else from the
                // selection.
                let from = if st.current_match().is_some() {
                    primary.end()
                } else {
                    primary.start()
                };
                search::next_match(&st.matches, from)
            } else {
                search::previous_match(&st.matches, primary.start())
            };
            let Some(index) = index else { return };
            let range = st.matches[index].clone();
            st.selections = Selections::single(Selection::new(range.start, range.end));
        }
        self.after(Outcome::Moved);
    }

    pub(crate) fn replace_current(&self, with: &str) {
        let outcome = {
            let mut st = self.st.borrow_mut();
            let Some(index) = st.current_match() else {
                drop(st);
                self.find(true);
                return;
            };
            let range = st.matches[index].clone();
            let Some(search) = st.search.clone() else {
                return;
            };
            let st = &mut *st;
            let text =
                search::replacement(&st.buffer, range.clone(), &search, &mut st.compiled, with);
            st.editing(1, |e| e.replace(vec![(range, text)]))
        };
        self.after(outcome);
        self.find(true);
    }

    pub(crate) fn replace_all(&self, with: &str) -> u32 {
        let (count, outcome) = {
            let mut st = self.st.borrow_mut();
            let Some(search) = st.search.clone() else {
                return 0;
            };
            let st = &mut *st;
            let ranges =
                search::replace_all(&st.buffer, &st.matches, &search, &mut st.compiled, with);
            let count = ranges.len() as u32;
            if ranges.is_empty() {
                return 0;
            }
            (count, st.editing(1, |e| e.replace(ranges)))
        };
        self.after(outcome);
        count
    }

    // Folding.

    pub(crate) fn fold(&self, line: usize, fold: Option<bool>) {
        self.fold_with(|st| st.set_fold(line, fold));
    }

    pub(crate) fn fold_all(&self, fold: bool) {
        self.st.borrow_mut().fold_all(fold);
        self.bump_text();
        self.bump_selection();
        self.report_selections();
        self.report_folds();
    }

    /// Runs `f`, a change of the folds, and tells the view and the app
    /// when it changed them.
    pub(crate) fn fold_with(&self, f: impl FnOnce(&mut State) -> bool) {
        let changed = f(&mut self.st.borrow_mut());
        if changed {
            self.bump_text();
            self.bump_selection();
            self.report_selections();
            self.report_folds();
        }
    }

    /// The folded ranges, nested ones included.
    pub(crate) fn folds(&self) -> Vec<EditorFoldRange> {
        self.st
            .borrow()
            .folded()
            .iter()
            .map(|f| EditorFoldRange::new(f.start as u32, f.end as u32))
            .collect()
    }

    /// Replaces the folded ranges.
    pub(crate) fn set_folds(&self, ranges: &[EditorFoldRange]) {
        let ranges = ranges.iter().map(fold_range).collect();
        self.fold_with(|st| st.set_folds(ranges));
    }

    /// Tells the app the folded ranges when they changed (`onFoldChange`).
    fn report_folds(&self) {
        {
            let mut st = self.st.borrow_mut();
            if st.reported_folds.as_slice() == st.folded() {
                return;
            }
            let folded = st.folded().to_vec();
            st.reported_folds = folded;
        }
        self.cx.emit(EditorEvent::FoldChange(self.folds()));
    }

    // Reports.

    fn report_text(&self) {
        // External-owner mode uses incremental document transactions, not full
        // onChange strings on each keystroke.
        if self.st.borrow().buffer.external.is_some() {
            return;
        }
        let text = {
            let mut st = self.st.borrow_mut();
            let version = st.buffer.version();
            if st.reported.as_ref().is_some_and(|(v, _)| *v == version) {
                return;
            }
            let text = SharedString::from(st.buffer.text());
            st.reported = Some((version, text.clone()));
            text
        };
        self.cx.emit(EditorEvent::Change(text));
    }

    pub(crate) fn report_selections(&self) {
        self.report_selection(false);
    }

    fn report_selection(&self, pointer: bool) {
        // The external document publishes its selection synchronously. Let
        // its observers read the editor after the selection is reconciled.
        batch(|| {
            let mut st = self.st.borrow_mut();
            if let Some(ext) = st.buffer.external.clone() {
                let revision = st.buffer.version();
                let epoch = st.buffer.external_epoch;
                let selections = super::ExternalSelections::from_internal(&st.selections);
                let rectangular = st.selections.is_rectangular();
                let wrap_ends = rectangular.then(|| {
                    st.selections
                        .all()
                        .iter()
                        .map(|s| s.ends_at_wrap)
                        .collect::<Vec<_>>()
                });
                let result = if let Some(ends) = &wrap_ends {
                    ext.0
                        .select_rectangle_with_wraps(revision, epoch, selections, pointer, ends)
                } else if pointer {
                    ext.0.select_from_pointer(revision, epoch, selections)
                } else {
                    ext.0.select(revision, epoch, selections)
                };
                match result {
                    Ok(snapshot) => {
                        st.buffer.external_epoch = snapshot.view_epoch;
                        if super::ExternalSelections::from_internal(&st.selections)
                            != snapshot.selections
                            || rectangular != snapshot.rectangular
                            || (!snapshot.wrap_ends.is_empty()
                                && wrap_ends.as_ref() != Some(&snapshot.wrap_ends))
                        {
                            st.selections = snapshot.internal_selections();
                        }
                    }
                    Err(error) => {
                        log::error!("texzi selection rejected: {error}");
                        if let Ok(snapshot) = ext.0.snapshot() {
                            st.buffer.external_epoch = snapshot.view_epoch;
                            st.selections = snapshot.internal_selections();
                        }
                    }
                }
            }
        });
        let selections = {
            let mut st = self.st.borrow_mut();
            let selections = st.editor_selections();
            if st.reported_selections == selections {
                return;
            }
            st.reported_selections = selections.clone();
            selections
        };
        self.cx.emit(EditorEvent::SelectionChange(selections));
    }

    fn report_search(&self) {
        let result = {
            let st = self.st.borrow();
            if st.search.is_none() {
                return;
            }
            st.search_result()
        };
        self.cx.emit(EditorEvent::SearchChange(result));
    }

    fn report_search_position(&self) {
        let has = self.st.borrow().search.is_some();
        if has {
            self.marks_rev.update(|r| *r += 1);
            self.report_search();
        }
    }

    // Scrolling.

    /// Scrolls the primary caret into view.
    pub(crate) fn show_caret(&self) {
        let (point, lh) = {
            let st = self.st.borrow();
            (st.primary_caret_point(), st.line_height())
        };
        self.scroll_into_view(point, lh);
    }

    /// Scrolls so that a caret at `point` of the rows' box (a line `lh`
    /// tall) shows, with a row of margin.
    pub(crate) fn scroll_into_view(&self, point: Point<Points>, lh: Points) {
        let viewport = self.viewport.get_untracked();
        if viewport.height.0 <= 0.0 {
            return;
        }
        let top = self.rows_top.get_untracked() + point.y;
        let y = self.scroll_y.get_untracked();
        let margin = layout::surrounding_margin(
            self.props.cursor_surrounding_lines.get_untracked(),
            viewport.height,
            lh,
        );
        let target_y = if top - margin < y {
            Some((top - margin).max(px(0.0)))
        } else if top + lh + margin > y + viewport.height {
            Some(top + lh + margin - viewport.height)
        } else {
            None
        }
        .filter(|&target| target != y);
        if let Some(target) = target_y {
            self.scroll_y.set(target);
            self.vscroll.scroll_to(Point::new(px(0.0), target), false);
            self.schedule_highlight();
        }
        if self.props.soft_wrap.get_untracked() {
            return;
        }
        let width = self.text_width.get_untracked();
        if width.0 <= 0.0 {
            return;
        }
        let x = self.scroll_x.get_untracked();
        let space = lh / 2.0;
        let target_x = if point.x - space < x {
            Some((point.x - space * 4.0).max(px(0.0)))
        } else if point.x + space > x + width {
            Some(point.x + space * 4.0 - width)
        } else {
            None
        }
        .filter(|&target| target != x);
        if let Some(target) = target_x {
            self.scroll_x.set(target);
            self.hscroll.scroll_to(Point::new(target, px(0.0)), false);
        }
    }

    fn reflow_position(
        &self,
        state: &mut State,
        keep_visible_caret: bool,
        reflow: impl FnOnce(&mut State),
    ) -> Option<Points> {
        let top = self.rows_top.get_untracked();
        let y = self.scroll_y.get_untracked();
        // The saved offset already belongs to the incoming layout. Before the
        // viewport acknowledges it, the old display can still have one empty row.
        let anchor = if self.initial_y.get_untracked().offset().is_none()
            && self.props.anchor_wrap_reflow.get_untracked()
            && y > top
        {
            let line_height = state.line_height().0.max(1.0);
            if keep_visible_caret {
                let caret_top = state.primary_caret_point().y + top;
                if caret_top >= y
                    && caret_top + px(line_height) <= y + self.viewport.get_untracked().height
                {
                    let offset = y - caret_top;
                    reflow(state);
                    return Some(state.primary_caret_point().y + top + offset);
                }
            }
            let row =
                (((y - top).0 / line_height).floor() as usize).min(state.display.row_count() - 1);
            let delta = ((y - top).0 - row as f32 * line_height).clamp(0.0, line_height);
            let first = state.display.row(row);
            // A clipped final continuation ends at a stable source line break.
            // Its soft start can move into an earlier wrap on every reflow.
            // Keep the next line at the same viewport y instead of rounding
            // back to another wrap start when the old size is restored.
            let remaining = px(line_height - delta);
            let mut position = (first.range.start, px(delta));
            if !keep_visible_caret
                && !first.first
                && delta > 0.0
                && remaining < self.viewport.get_untracked().height
                && row + 1 < state.display.row_count()
            {
                let next = state.display.row(row + 1);
                if next.first && next.line == first.line + 1 {
                    position = (next.range.start, px(0.0) - remaining);
                }
            }
            Some(position)
        } else {
            None
        };
        reflow(state);
        anchor.map(|(byte, offset)| state.caret_point(byte).y + top + offset)
    }

    fn finish_reflow(&self, offset: Option<Points>) {
        self.bump_text();
        if let Some(offset) = offset {
            self.set_scroll_offset(Point::new(self.scroll_x.get_untracked(), offset));
        }
    }

    pub(crate) fn scroll_to_line(&self, line: usize) {
        let (point, lh) = {
            let mut st = self.st.borrow_mut();
            let offset = st.buffer.line_start(line);
            st.reveal(offset);
            (st.caret_point(offset), st.line_height())
        };
        self.bump_text();
        self.report_folds();
        self.scroll_into_view(point, lh);
    }

    /// The display rows to make: those in view and a few around them.
    pub(crate) fn visible_rows(&self) -> std::ops::Range<usize> {
        let lh = self.st.borrow().line_height().0.max(1.0);
        let count = self.st.borrow().display.row_count();
        let y = (self.scroll_y.get() - self.rows_top.get()).0.max(0.0);
        let height = self.viewport.get().height.0.max(lh * 40.0);
        let last = (((y + height) / lh).ceil() as usize).min(count);
        let first = ((y / lh).floor() as usize).min(last);
        self.rows_window.rows(first..last, count)
    }

    // Highlighting.

    /// Makes the highlighter the language needs, then highlights: at once
    /// where there are threads (its first job loads the syntaxes off the
    /// engine thread); on the web after the syntaxes come from the page.
    fn load_syntaxes(&self) {
        let needs = {
            let st = self.st.borrow();
            st.highlighting && st.highlighter.is_none() && !st.syntax.is_plain()
        };
        if !needs {
            self.schedule_highlight();
            return;
        }
        if self.st.borrow().syntax.ready() {
            self.make_highlighter();
            return;
        }
        let ed = self.clone();
        spawn(async move {
            Highlighter::load_async().await;
            ed.make_highlighter();
        });
    }

    fn make_highlighter(&self) {
        {
            let mut st = self.st.borrow_mut();
            if st.highlighter.is_some() || !st.highlighting {
                return;
            }
            let st = &mut *st;
            st.highlighter = Highlighter::with(&st.syntax);
            if let Some(h) = &mut st.highlighter {
                h.reset(&st.buffer);
            }
        }
        self.schedule_highlight();
    }

    /// Highlights the lines up to the last one in view, a budget per
    /// frame, until they are current.
    pub(crate) fn schedule_highlight(&self) {
        if self.highlighting.replace(true) {
            return;
        }
        // The first pass starts now, while the engine thread goes on with
        // its turn (mounting the editor, the edit's other work), not when
        // the task first runs after it.
        let Some(mut pass) = self.highlight_pass() else {
            self.highlighting.set(false);
            return;
        };
        let ed = self.clone();
        spawn(async move {
            loop {
                pass.await;
                // Without threads the parse ran here: the frame goes on.
                #[cfg(target_arch = "wasm32")]
                next_frame().await;
                match ed.highlight_pass() {
                    Some(next) => pass = next,
                    None => break,
                }
            }
            ed.highlighting.set(false);
        });
    }

    /// One pass of highlighting, started off the engine thread: a guess
    /// of the lines in view when they are far past the parse from the
    /// start, and the parse on towards them. What it resolves to shows
    /// what they found. None when there is nothing to highlight.
    fn highlight_pass(&self) -> Option<impl Future<Output = ()> + use<>> {
        let (guess, job, version) = {
            let rows = untracked(|| self.visible_rows());
            let mut st = self.st.borrow_mut();
            let st = &mut *st;
            let count = st.display.row_count();
            if count == 0 {
                return None;
            }
            let first_line = st.display.row(rows.start.min(count - 1)).line;
            let last_line = st
                .display
                .row(rows.end.saturating_sub(1).min(count - 1))
                .line;
            let start = first_line.saturating_sub(GUESS_CONTEXT);
            let start_offset = st.buffer.line_start(start);
            let version = st.buffer.version();
            let h = st.highlighter.as_mut()?;
            let (guess, to) = if h.windowed() {
                let visible = rows.start.min(count - 1)..rows.end.max(rows.start + 1).min(count);
                let last = h.set_window(
                    visible.map(|row| st.display.row(row).line),
                    st.buffer.line_count(),
                );
                (h.guess_window(&st.buffer), last)
            } else {
                let guess = (first_line > h.frontier().saturating_add(GUESS_DISTANCE))
                    .then(|| h.guess(st.buffer.rope(), start, start_offset, last_line))
                    .flatten();
                // The lines in view first, shown as soon as they are done
                // (not a slice later), then on past them.
                let to = if h.frontier() <= last_line {
                    last_line
                } else {
                    last_line + LOOKAHEAD
                };
                (guess, to)
            };
            let job = h.job(st.buffer.rope(), to, SLICE);
            (guess, job, version)
        };
        if guess.is_none() && job.is_none() {
            return None;
        }
        let guess = guess.map(|guess| off_thread(move || guess.run()));
        let job = job.map(|job| off_thread(move || job.run()));
        let ed = self.clone();
        Some(async move {
            if let Some(guess) = guess {
                let guessed = guess.await;
                let changed = {
                    let mut st = ed.st.borrow_mut();
                    let current = st.buffer.version() == version;
                    match &mut st.highlighter {
                        Some(h) if current => !h.guessed(guessed).is_empty(),
                        _ => false,
                    }
                };
                if changed {
                    ed.hl_rev.update(|r| *r += 1);
                }
            }
            if let Some(job) = job {
                let done = job.await;
                let changed = match &mut ed.st.borrow_mut().highlighter {
                    Some(h) => {
                        let previous_limit = h.unknown_from;
                        !h.finish(done).0.is_empty() || previous_limit != h.unknown_from
                    }
                    None => false,
                };
                if changed {
                    ed.hl_rev.update(|r| *r += 1);
                }
            }
        })
    }

    // Scrolling while dragging.

    /// Starts, changes or stops scrolling on its own as a drag at `page`
    /// (in the root view) nears or leaves the viewport's edges.
    fn follow_drag_edge(&self, page: Point<Points>) {
        let Some(drag) = self.drag.get() else {
            self.autoscroll.borrow_mut().stop();
            return;
        };
        let at = page + drag.shift + (self.scroll_offset() - drag.scroll);
        let viewport = self.viewport.get_untracked();
        let y = at.y + self.rows_top.get_untracked() - self.scroll_y.get_untracked();
        let dy = layout::edge_speed(y, viewport.height, layout::AUTOSCROLL_INNER_ZONE);
        // Sideways only past the text area's edges: the gutter is left of
        // it, and the pointer often rests near its right edge.
        let dx = if self.props.soft_wrap.get_untracked() {
            px(0.0)
        } else {
            let x = at.x + self.rows_left.get_untracked() - self.scroll_x.get_untracked();
            layout::edge_speed(x, self.text_width.get_untracked(), px(0.0))
        };
        let mut auto = self.autoscroll.borrow_mut();
        auto.page = page;
        if dx.0 == 0.0 && dy.0 == 0.0 {
            auto.stop();
            return;
        }
        auto.speed = Point::new(dx, dy);
        if auto.task.is_none() {
            let ed = self.clone();
            let period = Duration::from_millis(layout::AUTOSCROLL_PERIOD_MS);
            auto.task = Some(set_interval(period, move || ed.autoscroll_tick()));
        }
    }

    /// A period of scrolling while dragging: the scroll views move by the
    /// speed (within their content) and the selection follows the pointer.
    fn autoscroll_tick(&self) {
        if self.drag.get().is_none() {
            self.autoscroll.borrow_mut().stop();
            return;
        }
        let (page, speed) = {
            let auto = self.autoscroll.borrow();
            (auto.page, auto.speed)
        };
        let viewport = self.viewport.get_untracked();
        let mut moved = false;
        if speed.y.0 != 0.0 {
            let max = (self.content_height.get_untracked() - viewport.height).max(px(0.0));
            let from = self.scroll_y.get_untracked();
            let to = (from + speed.y).min(max).max(px(0.0));
            if to != from {
                self.scroll_y.set(to);
                self.vscroll.scroll_to(Point::new(px(0.0), to), false);
                moved = true;
            }
        }
        if speed.x.0 != 0.0 {
            let width = self.st.borrow().content_size().width;
            let max = (self.rows_left.get_untracked() + width - self.text_width.get_untracked())
                .max(px(0.0));
            let from = self.scroll_x.get_untracked();
            let to = (from + speed.x).min(max).max(px(0.0));
            if to != from {
                self.scroll_x.set(to);
                self.hscroll.scroll_to(Point::new(to, px(0.0)), false);
                moved = true;
            }
        }
        if moved {
            self.drag_to(page);
        }
    }
}

/// The editing options of `props` for `language`.
fn options_of(
    props: &EditorProps,
    language: &'static super::language::LanguageConfig,
) -> EditOptions {
    EditOptions {
        tab_size: props
            .tab_size
            .get_untracked()
            .unwrap_or(language.tab_size)
            .clamp(1, 16),
        hard_tabs: props
            .hard_tabs
            .get_untracked()
            .unwrap_or(language.hard_tabs),
        auto_close: props.auto_close.get_untracked(),
        auto_indent: props.auto_indent.get_untracked(),
        read_only: props.read_only.get_untracked(),
    }
}

/// The font family to draw in: the app's, else the theme's monospaced one,
/// else the system's.
pub(crate) fn font_family(family: Option<SharedString>) -> SharedString {
    family
        .or_else(|| crate::theme().font_mono.clone())
        .unwrap_or_else(|| SharedString::from("monospace"))
}

/// The font as the platform draws a code view's texts: the app's size and
/// row height grown by the user's text size, as the core grows every
/// text's (`fontScale`; a terminal's Cells stay as they are). Columns, rows
/// and widths are measured in it, so a line fits where it is drawn.
pub(crate) fn drawn_font(family: SharedString, size: Points, line_height: Points) -> Font {
    let scale = match crate::terminal::is_terminal() {
        true => 1.0,
        false => nsh_core::element::font_scale(),
    };
    Font {
        family,
        size: size * scale,
        line_height: crate::terminal::row_height(line_height * scale),
    }
}

/// The width of a string in `font`, by the platform's text engine.
fn measurer(font: &Font) -> Rc<dyn Fn(&str) -> Points> {
    let css = font.css();
    if let Some(super::EditorTextAdvance(measure)) = use_context() {
        let font = nsh_core::canvas::CanvasFont::parse(&css).unwrap_or_default();
        return Rc::new(move |text| subpixel_width(text, |text| measure(&font, text)));
    }
    Rc::new(move |text: &str| text_width(&css, text))
}

/// How many copies of a short text are measured at once.
const COPIES: usize = 64;

/// The width of `text` in `css` (a CSS `font`), exact enough to sum: text
/// engines round a measured width up to a whole point, so a char measured
/// alone is up to a point wider than it draws, and a row of them drifts
/// right of the text. A short text is measured as `COPIES` copies of it.
pub(crate) fn text_width(css: &str, text: &str) -> Points {
    subpixel_width(text, |text| measure_text(css, text))
}

fn subpixel_width(text: &str, measure: impl FnOnce(&str) -> Points) -> Points {
    if text.is_empty() || text.len() > 8 {
        return measure(text);
    }
    measure(&text.repeat(COPIES)) / COPIES as f32
}

/// The app's fold range as the editor's lines.
fn fold_range(range: &EditorFoldRange) -> FoldRange {
    FoldRange {
        start: range.start_line as usize,
        end: range.end_line as usize,
    }
}

/// Key options of a binding that works while the editor's sink has the
/// focus.
fn always(repeat: bool) -> KeyOptions {
    KeyOptions {
        when: When::Always,
        repeat,
        for_focus: true,
        ..Default::default()
    }
}

/// The selection a drag by words or lines makes: from `origin` to the unit
/// `start..end` the pointer is on, toward `at`.
fn extend_by(origin: Selection, start: usize, end: usize, at: usize) -> Selection {
    if at < origin.start() {
        Selection::new(origin.end(), start)
    } else {
        Selection::new(origin.start(), end.max(origin.end()))
    }
}
