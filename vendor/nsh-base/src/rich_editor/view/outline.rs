//! The displayed scroll offset belongs to Windows. Mount the destination in
//! parallel, then move to measured text without publishing an estimated offset.
use std::{cell::Cell, rc::Rc};

use nsh_core::{NodeId, prelude::*};
use serde_json::{Value, json};

use super::{RichEditorApi, Rv, render};

const COMMAND: &str = "texziOutlineScroll";

pub(super) struct Navigation {
    id: u64,
    node: NodeId,
    pub(super) head: usize,
    pub(super) measure: Option<u64>,
    pub(super) leaf: Cell<Option<ElementRef>>,
    origin: Points,
    current: Box<dyn Fn() -> bool>,
    selection: Cell<Option<u64>>,
    sent: Cell<Option<u32>>,
    settled: Cell<Option<u32>>,
}

impl PartialEq for Navigation {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl RichEditorApi {
    /// Only the automatic typewriter follow defers to an explicit heading.
    /// Ordinary reveal commands still supersede the navigation.
    pub fn outline_navigation_active(&self) -> bool {
        self.rv
            .outline
            .get_untracked()
            .is_some_and(|request| self.rv.valid_outline(&request))
    }

    /// The owner validates the source revision, selection and active pane.
    pub fn navigate_outline(&self, current: impl Fn() -> bool + 'static) {
        let rv = &self.rv;
        rv.cancel_outline();
        rv.cancel_thumb();
        let Some(node) = rv.scroll.node() else { return };
        let id = rv.outline_id.get() + 1;
        if id >= 1 << 53 {
            return;
        }
        rv.outline_id.set(id);
        let head = rv.session.state().selection().head();
        let request = Rc::new(Navigation {
            id,
            node,
            head,
            measure: render::unmeasured_text(rv, head),
            leaf: Cell::new(None),
            origin: rv.scroll_y.get_untracked(),
            current: Box::new(current),
            selection: Cell::new(None),
            sent: Cell::new(None),
            settled: Cell::new(None),
        });
        rv.outline.set(Some(request.clone()));
        rv.prepare_outline(request);
    }
}

impl Rv {
    fn valid_outline(&self, request: &Navigation) -> bool {
        let selection = self.sel_rev.get();
        self.scroll.node() == Some(request.node)
            && self.composition.get().is_none()
            // Until start is published the platform cannot revoke this request.
            && (request.sent.get().is_some() || self.scroll_y.get() == request.origin)
            && request.selection.get().is_none_or(|rev| rev == selection)
            && self.session.state().selection().head() == request.head
            && (request.current)()
    }

    pub(super) fn watch_outline(&self) {
        let rv = self.clone();
        effect(move || {
            if let Some(request) = rv.outline.get()
                && !rv.valid_outline(&request)
            {
                rv.cancel_outline();
            }
        });
    }

    pub(super) fn cancel_outline(&self) {
        if let Some(request) = self.outline.get_untracked() {
            self.outline.set(None);
            if request.sent.get().is_some() && self.scroll.node() == Some(request.node) {
                self.scroll.command(COMMAND, json!(["cancel", request.id]));
            }
        }
    }

    fn outline_target(&self, request: &Navigation) -> Option<f32> {
        if self.st.borrow().selection().head() != request.head
            || !render::outline_measured(self, request.head)
        {
            return None;
        }
        let caret = self.caret_rect()?;
        let (inset, size) = self.visible_viewport();
        let max = (self.content_height.get_untracked() - self.viewport.get_untracked().height)
            .0
            .max(0.0);
        let room = (size.height - caret.size.height).0.max(0.0);
        let y = (caret.origin.y - inset).0 - 18.0_f32.min(room);
        (size.height.0 > 0.0 && y.is_finite()).then(|| y.clamp(0.0, max))
    }

    fn prepare_outline(&self, request: Rc<Navigation>) {
        let rv = self.clone();
        self.owner.run(|| {
            spawn(async move {
                // Layout can arrive in several commits (spacer, row, text).
                // Never use an estimated offset if the target disappeared.
                let mut previous = None;
                let mut measured_node = None;
                for _ in 0..12 {
                    next_frame().await;
                    if rv.outline.get_untracked().as_ref() != Some(&request) {
                        return;
                    }
                    if !rv.valid_outline(&request) {
                        break;
                    }
                    if request.sent.get().is_none()
                        && rv.st.borrow().selection().head() == request.head
                        && let Some(leaf) = request.leaf.get()
                        && render::unmeasured_text(&rv, request.head) == request.measure
                        && let Some(node) = leaf.node()
                        && measured_node != Some(node)
                    {
                        // Core materializes a command's target before dispatch.
                        // Text has no native command handler. Wait for its real
                        // TextLayout without moving the viewport or focus.
                        measured_node = Some(node);
                        leaf.command("texziOutlineMeasure", Value::Null);
                    }
                    let target = rv.outline_target(&request);
                    if let Some(y) = target
                        && previous == target
                    {
                        // A layout adjustment may follow the settled event. Compare
                        // the latest displayed offset, not the requested destination.
                        if request.settled.get().is_some() && (rv.scrolled.get().0 - y).abs() <= 1.0
                        {
                            break;
                        }
                        let (operation, leg) = match request.sent.get() {
                            None => ("start", 0),
                            Some(0) => ("retarget", 1),
                            _ => break,
                        };
                        request.selection.set(Some(rv.sel_rev.get_untracked()));
                        request.sent.set(Some(leg));
                        // Remove + Insert can retain the ref but drop the Windows
                        // lease without a receipt. Release the spare page on silence.
                        // A timeout never publishes a position or starts another move.
                        let id = request.id;
                        let pending = rv.outline;
                        let scroll = rv.scroll;
                        drop(set_timeout(std::time::Duration::from_secs(3), move || {
                            if let Some(active) = pending.get_untracked()
                                && active.id == id
                                && active.sent.get() == Some(leg)
                                && active.settled.get() != Some(leg)
                            {
                                pending.set(None);
                                if scroll.node() == Some(active.node) {
                                    scroll.command(COMMAND, json!(["cancel", id]));
                                }
                            }
                        }));
                        rv.scroll.command(
                            COMMAND,
                            json!([
                                operation,
                                request.id,
                                leg,
                                y,
                                !nsh_core::element::reduce_motion()
                            ]),
                        );
                        return;
                    }
                    previous = target;
                }
                rv.cancel_outline();
            })
        });
    }

    pub(super) fn outline_receipt(&self, name: &str, data: &Value) {
        let Some(request) = self.outline.get_untracked() else {
            return;
        };
        let Some(leg) = request.sent.get() else {
            return;
        };
        let Some([id, step, actual]) = data.as_array().map(Vec::as_slice) else {
            return;
        };
        if id.as_u64() != Some(request.id) || self.scroll.node() != Some(request.node) {
            return;
        }
        let Some(y) = actual.as_f64().map(|y| y as f32).filter(|y| y.is_finite()) else {
            return;
        };
        let Some(step) = step.as_u64().and_then(|value| u32::try_from(value).ok()) else {
            return;
        };
        if name == "texziOutlineScrollCancelled" {
            // Retarget has no acceptance event. Until it settles, Windows can
            // still revoke the very lease we used to request that correction.
            if step == leg || Some(step) == request.settled.get() {
                self.outline.set(None);
            }
            return;
        }
        if name != "texziOutlineScrollSettled" || step != leg || request.settled.get() == Some(step)
        {
            return;
        }
        request.settled.set(Some(step));
        if !self.valid_outline(&request) {
            self.cancel_outline();
            return;
        }
        self.scroll_y.set(px(y));
        self.scrolled.set(px(y));
        if leg == 0 {
            self.prepare_outline(request);
        } else {
            self.cancel_outline();
        }
    }
}
