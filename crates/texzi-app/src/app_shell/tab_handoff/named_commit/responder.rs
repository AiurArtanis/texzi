use super::*;
use nsh_core::{
    EventPayload, MountItem, NodeId, PointerType, ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
};
use std::collections::HashMap;

thread_local! {
    static TAB: Cell<Option<NodeId>> = const {Cell::new(None)};
    static STEP: Cell<u8> = const {Cell::new(0)};
}

pub(super) async fn detach(shell: &Shell, target: Target) {
    let tab = tab_drag::mounted_anchor(shell, target).node().unwrap();
    TAB.set(Some(tab));
    while TAB.get().is_some() {
        let _ = next_frame().await;
        if TAB.get().is_some() {
            assert!(!shell.handoff_pending.get());
            assert_eq!(tab_drag::mounted_anchor(shell, target).node(), Some(tab));
            assert_eq!(
                tab_drag::dragging(shell),
                (STEP.get() >= 3).then_some(target)
            );
        }
    }
    assert_eq!(tab_drag::dragging(shell), None);
}

#[derive(Default)]
pub(super) struct Pointer {
    parents: HashMap<NodeId, NodeId>,
    viewport: Option<NodeId>,
    previews: HashMap<NodeId, String>,
    center: Option<Point<Points>>,
}

impl Pointer {
    pub(super) fn observe(&mut self, item: &MountItem) {
        match item {
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(*child, *parent);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                self.parents.remove(id);
                self.previews.remove(id);
            }
            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                Some("named-window") => self.viewport = Some(*id),
                Some(
                    name @ ("texzi.tabs.detach-preview"
                    | "texzi.tabs.drop-order"
                    | "texzi.tabs.drop-split"),
                ) => {
                    self.previews.insert(*id, name.to_owned());
                }
                _ => {}
            },
            _ => {}
        }
    }
    pub(super) fn step(&mut self, core: &mut Core<ApproxTextEngine>) {
        let Some(target) = TAB.get() else { return };
        let stage = STEP.get();
        let host = self.viewport.unwrap();
        let window = core.measure(host).unwrap();
        let tab = core.measure(target).unwrap();
        let mut path = vec![target];
        while let Some(parent) = self.parents.get(path.last().unwrap()) {
            path.push(*parent);
        }
        assert!(path.contains(&host));
        let size = tab.frame.size;
        assert!(size.width.0 > 16. && size.height.0 > 0.);
        let center = *self.center.get_or_insert(point(
            tab.page.x + size.width * 0.5,
            tab.page.y + size.height * 0.5,
        ));
        let outside = window.page.x + window.frame.size.width + px(40.);
        if stage <= 2 {
            assert!(self.previews.is_empty());
        }
        let (phase, x) = match stage {
            0 => (TouchPhase::Start, center.x),
            1 => (TouchPhase::Move, center.x + px(3.)),
            2 => (TouchPhase::Move, center.x + px(8.)),
            3 => (TouchPhase::Move, outside),
            4 => {
                if self.previews.is_empty() {
                    return;
                }
                assert_eq!(self.previews.len(), 1);
                let (&id, kind) = self.previews.iter().next().unwrap();
                assert_eq!(kind, "texzi.tabs.detach-preview");
                let preview = core.measure(id).unwrap();
                assert!(
                    preview.frame.size.width.0 > 0.
                        && preview.page.x + preview.frame.size.width
                            <= window.page.x + window.frame.size.width
                );
                eprintln!("RESPONDER detach-preview=1 end");
                (TouchPhase::End, outside)
            }
            _ => unreachable!(),
        };
        let page = point(x, center.y);
        eprintln!(
            "stage={stage} tab={target:?} page={page:?} viewport={:?}",
            window.frame.size
        );
        core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp: stage as f64 * 16.,
                points: vec![TouchPoint {
                    id: 1,
                    target,
                    path,
                    page,
                    location: point(page.x - tab.page.x, page.y - tab.page.y),
                    changed: true,
                    pointer_type: PointerType::Mouse,
                    pressure: TouchPoint::default_pressure(phase, true),
                    tilt_x: 0.,
                    tilt_y: 0.,
                }],
                modifiers: Default::default(),
                activated: None,
            })),
        );
        STEP.set(stage + 1);
        if stage == 4 {
            TAB.set(None);
        }
    }
}
