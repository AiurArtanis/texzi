//! No HWND: use the Windows shaper, deliver Core's real layout callbacks, and
//! send the installed key commands to the mounted production RichEditor.
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::editor::ExternalDocument;
use nsh_base::rich_editor::{
    state::TextSelection,
    view::{EditorSession, rich_editor},
};
use nsh_core::{
    Core, EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, Size, ViewKind,
    element::{Environment, JsEvent, Root},
    geometry::px,
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use nsh_platform_windows::DWriteTextEngine;
use std::{cell::RefCell, rc::Rc, sync::Arc};

thread_local! {
    static TEXT: RefCell<String> = RefCell::default();
    static DOCUMENT: RefCell<Option<(Rc<NativeView>, Rc<ModeGate>)>> = RefCell::default();
    static PLACEMENT: RefCell<Option<(usize, usize)>> = RefCell::default();
}

#[component]
fn NavigationWorkbench() -> impl IntoElement {
    let source = TEXT.with(|text| NativeView::from_text(&text.borrow()));
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    let session = gate.session();
    DOCUMENT.with(|slot| *slot.borrow_mut() = Some((source, gate.clone())));
    view()
        .size_full()
        .child(rich_editor().editor(session.clone()))
        .child(
            view()
                .label("navigation placement")
                .on_press(move |_: &()| {
                    let Some((a, h)) = PLACEMENT.with(|slot| slot.take()) else {
                        assert!(gate.status.get_untracked().is_empty());
                        return;
                    };
                    let state = session.state();
                    let mut tr = state.tr();
                    tr.set_selection(TextSelection::create(state.doc(), a, Some(h)));
                    session.dispatch(tr).unwrap();
                }),
        )
}

#[derive(Default)]
struct Surface {
    sink: Option<u32>,
    placement: Option<u32>,
    keys: Option<Arc<Keymap>>,
    text_layouts: usize,
    content: Option<u32>,
    note_size: Option<f32>,
    surrounding_size: Option<f32>,
    note_width: Option<f32>,
}

impl Surface {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        for _ in 0..16 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.sink = Some(id),
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref()
                                == Some("navigation placement") =>
                        {
                            self.placement = Some(id)
                        }
                        MountItem::Events { id, events }
                            if events.contains(EventKind::PressDown)
                                && events.contains(EventKind::TextDrop) =>
                        {
                            self.content = Some(id)
                        }
                        MountItem::Text { text, .. } if text.text == "qa" => {
                            self.note_size = Some(text.spans[0].style.font_size.0);
                        }
                        MountItem::Text { text, .. }
                            if text.text.starts_with("A ") && text.attachments.len() == 1 =>
                        {
                            self.surrounding_size = Some(text.spans[0].style.font_size.0);
                            self.note_width = Some(text.attachments[0].width.0);
                        }
                        MountItem::Keymap(map) => self.keys = Some(map),
                        _ => (),
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
                        if kind == EventKind::TextLayout {
                            self.text_layouts += 1;
                        }
                        core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => core.component_layout(host, id, &listener, frame),
                    _ => (),
                }
            }
        }
    }

    fn place(&mut self, core: &mut Core<DWriteTextEngine>, anchor: usize, head: usize) {
        PLACEMENT.with(|slot| *slot.borrow_mut() = Some((anchor, head)));
        assert!(core.component_event(
            self.placement.unwrap(),
            EventKind::Press,
            &EventPayload::None
        ));
        self.settle(core);
    }

    fn key(&mut self, core: &mut Core<DWriteTextEngine>, key: &str) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let command = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(command as f64))
        ));
        self.settle(core);
    }
}

fn selection(session: &EditorSession) -> (usize, usize) {
    let selection = session.state().selection().clone();
    (selection.anchor(), selection.head())
}

fn row_geometry(session: &EditorSession, text: &str) -> Vec<Vec<(usize, f32)>> {
    let mut rows: Vec<(f32, Vec<(usize, f32)>)> = Vec::new();
    let mut pos = 1;
    for ch in text.chars() {
        let bounds = session
            .coords_at_pos(pos)
            .expect("mounted text has caret geometry");
        let y = bounds.origin.y.0;
        if !rows.last().is_some_and(|(prev, _)| (prev - y).abs() < 0.1) {
            rows.push((y, vec![]));
        }
        rows.last_mut().unwrap().1.push((pos, bounds.origin.x.0));
        pos += ch.len_utf16();
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

fn check(width: f32, text: &str, rtl: bool) -> usize {
    TEXT.with(|slot| *slot.borrow_mut() = text.to_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _enter = runtime.enter();
    let mut core = Core::new(DWriteTextEngine::default(), Size::new(px(width), px(650.)));
    let mut env = Environment::default();
    env.os = Os::Windows;
    core.set_environment(env);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<NavigationWorkbench>(|| ()));
    let mut surface = Surface::default();
    surface.settle(&mut core);
    assert!(core.component_event(surface.sink.unwrap(), EventKind::Focus, &EventPayload::None));
    surface.settle(&mut core);
    let (source, gate) = DOCUMENT.with(|slot| slot.take().unwrap());
    let session = gate.session();
    let revision = source.snapshot().unwrap().revision;
    let rows = row_geometry(&session, text);
    assert!(
        surface.text_layouts > 0 && rows.len() >= 4,
        "width={width}, measured {} lines, {} callbacks",
        rows.len(),
        surface.text_layouts
    );
    let r = 1;
    if rtl {
        assert!(
            rows[r].windows(2).filter(|p| p[1].1 < p[0].1).count() > rows[r].len() / 2,
            "logical Hebrew offsets must actually run right to left on the shaped line"
        );
    }
    let mid = rows[r][rows[r].len() / 2].0;
    surface.place(&mut core, mid, mid);
    assert_eq!(selection(&session), (mid, mid));
    let original = session.coords_at_pos(mid).unwrap();
    surface.key(&mut core, "shift+down");
    let (a, down) = selection(&session);
    let after = session.coords_at_pos(down).unwrap();
    eprintln!(
        "NAV width={width} rtl={rtl} rows={} start={mid} x={} y={} down={down} dx={} y={}",
        rows.len(),
        original.origin.x.0,
        original.origin.y.0,
        after.origin.x.0 - original.origin.x.0,
        after.origin.y.0
    );
    assert_eq!(a, mid);
    assert!(
        rows[r + 1].iter().any(|&(p, _)| p == down),
        "Shift+Down lands on the next shaped line"
    );
    let nearest = rows[r + 1]
        .iter()
        .map(|(_, x)| (x - original.origin.x.0).abs())
        .fold(f32::INFINITY, f32::min);
    assert!(
        (after.origin.x.0 - original.origin.x.0).abs() <= nearest + 1.,
        "down uses the closest caret stop on the next line (error {nearest})"
    );
    surface.key(&mut core, "shift+up");
    assert_eq!(
        selection(&session),
        (mid, mid),
        "up and down preserve the vertical target column"
    );
    surface.key(&mut core, "up");
    let above = selection(&session).1;
    assert!(rows[r - 1].iter().any(|&(p, _)| p == above));
    surface.key(&mut core, "down");
    assert_eq!(selection(&session), (mid, mid));
    surface.key(&mut core, "shift+up");
    assert_eq!(selection(&session), (mid, above));
    surface.key(&mut core, "shift+down");
    assert_eq!(selection(&session), (mid, mid));
    surface.key(&mut core, "shift+home");
    let (a, home) = selection(&session);
    assert_eq!(a, mid);
    assert_eq!(home, rows[r][0].0, "visual line start in document order");
    surface.key(&mut core, "shift+end");
    let (a, end) = selection(&session);
    assert_eq!(a, mid);
    let next_start = rows[r + 1][0].0;
    let utf16: Vec<_> = text.encode_utf16().collect();
    let trailing_spaces = utf16[home - 1..next_start - 1]
        .iter()
        .rev()
        .take_while(|&&c| c == u16::from(b' '))
        .count();
    assert_eq!(
        end,
        next_start - trailing_spaces,
        "End stops after the last visible word"
    );
    eprintln!(
        "NAV home={home} end={end} reversed={:?} forward={:?}",
        (mid, home),
        (mid, end)
    );
    surface.place(&mut core, mid, mid);
    surface.key(&mut core, "home");
    assert_eq!(selection(&session), (home, home));
    surface.place(&mut core, mid, mid);
    surface.key(&mut core, "end");
    assert_eq!(selection(&session), (end, end));
    assert!(core.component_event(
        surface.placement.unwrap(),
        EventKind::Press,
        &EventPayload::None
    ));
    assert_eq!(source.snapshot().unwrap().revision, revision);
    assert_eq!(source.snapshot().unwrap().rope.to_string(), text);
    assert_eq!(
        source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
        (0, 0)
    );
    rows.len()
}

#[test]
fn mixed_cjk_and_latin_follow_the_actual_wrapped_rows_at_two_widths() {
    let text = "中文 mixed 文本 alpha delta 快速 beta 短句 ".repeat(9);
    let narrow = check(210., text.trim_end(), false);
    let wide = check(410., text.trim_end(), false);
    assert!(narrow > wide);
}

#[test]
fn right_to_left_lines_extend_without_reversing_the_anchor() {
    let text = "שלום עולם כתיבה מימין לשמאל ובחזרה ".repeat(8);
    check(280., text.trim_end(), true);
}

#[test]
fn footnote_label_uses_a_smaller_one_position_attachment_and_clicks_the_definition() {
    let raw = "A [^qa] B\n\n[^qa]: beta";
    TEXT.with(|slot| *slot.borrow_mut() = raw.to_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _enter = runtime.enter();
    let size = Size::new(px(300.0), px(230.0));
    let mut core = Core::new(DWriteTextEngine::default(), size);
    let mut env = Environment::default();
    env.os = Os::Windows;
    env.window = size;
    core.set_environment(env);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<NavigationWorkbench>(|| ()));
    let mut surface = Surface::default();
    surface.settle(&mut core);
    assert!(core.component_event(surface.sink.unwrap(), EventKind::Focus, &EventPayload::None));
    surface.settle(&mut core);
    let (source, gate) = DOCUMENT.with(|slot| slot.take().unwrap());
    let session = gate.session();
    let projection =
        crate::rich_projection::Projection::parse(session.state().schema(), raw.into()).unwrap();
    let from = projection
        .rich_position(raw.find("[^qa]").unwrap())
        .unwrap();
    let target = projection.footnote_destination("qa").unwrap();
    let revision = source.snapshot().unwrap().revision;
    let left = session.coords_at_pos(from).unwrap();
    let right = session.coords_at_pos(from + 1).unwrap();
    let width = surface.note_width.unwrap();
    assert!(width > 0.0 && (right.origin.x.0 - left.origin.x.0 - width).abs() < 2.0);
    let body = surface.surrounding_size.unwrap();
    let note = surface.note_size.unwrap();
    assert!((body * 0.75 - note).abs() < 0.1, "{body} / {note}");
    let point = Point::new(
        left.origin.x + px(width * 0.4),
        left.origin.y + left.size.height * 0.4,
    );
    let page = session.page_coords_at_pos(from).unwrap().origin + (point - left.origin);
    let event = nsh_core::PressEvent {
        position: point,
        page_position: page,
        clicks: 1,
        ..Default::default()
    };
    let node = surface.content.expect("mounted rich pointer route");
    assert!(core.component_event(node, EventKind::PressDown, &EventPayload::Press(event)));
    surface.settle(&mut core);
    let up = nsh_core::MouseEvent::released(
        point,
        page,
        Default::default(),
        nsh_core::MouseButton::Left,
    );
    assert!(core.component_event(node, EventKind::MouseUp, &EventPayload::Mouse(up)));
    surface.settle(&mut core);
    assert!(core.component_event(node, EventKind::PressUp, &EventPayload::Press(event)));
    surface.settle(&mut core);
    assert_eq!(selection(&session), (target, target));
    assert_eq!(source.snapshot().unwrap().revision, revision);
    eprintln!("MD16 DWrite body={body} note={note} advance={width} selected={target}");
}

mod line_edges;
