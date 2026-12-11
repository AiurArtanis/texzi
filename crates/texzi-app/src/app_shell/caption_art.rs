use super::*;
use crate::origami_icons::caption::{CaptionPalette, prepare};
use nsh_core::{
    NodeId,
    element::{Tokens, tokens},
};
use nsh_platform_windows::{CaptionContrast, CaptionProvider, set_caption_provider};
use std::sync::atomic::AtomicU64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    node: NodeId,
    pixels: u32,
    palette: CaptionPalette,
    reduced: bool,
}

impl Request {
    fn contrast(self) -> Option<CaptionContrast> {
        let palette = self.palette;
        palette.high_contrast.then_some(CaptionContrast {
            foreground: palette.ink,
            selected_foreground: palette.selected_ink,
            selected_background: palette.selected_bg,
            disabled_foreground: palette.disabled_ink,
        })
    }
}

fn pixels(scale: f32) -> Option<u32> {
    (scale.is_finite() && scale > 0.0).then(|| (18.0 * scale).round().max(1.0) as u32)
}

fn palette(tokens: &Tokens, dark: bool) -> CaptionPalette {
    let resolve = |name| {
        let pair = tokens
            .color(name)
            .unwrap_or_else(|| crate::origami::sample_color(name));
        if dark {
            pair.dark.into()
        } else {
            pair.light.into()
        }
    };
    CaptionPalette {
        ink: resolve("ink-1"),
        muted: resolve("muted-readable"),
        hover_bg: resolve("pill-hover"),
        pressed_bg: resolve("pill-active"),
        danger: resolve("error-fg"),
        iris: resolve("iris"),
        iris_soft: resolve("iris-soft"),
        selected_ink: resolve("selected-text"),
        selected_bg: resolve("selected-bg"),
        disabled_ink: resolve("control-disabled"),
        high_contrast: tokens.number("workbench-high-contrast") == Some(1.0),
    }
}

#[derive(Default)]
struct Queue {
    wanted: Cell<Option<Request>>,
    working: Cell<bool>,
    awaiting_mount: Cell<bool>,
    // The native UI thread can run a queued install after the component has
    // changed theme, changed scale, or closed. Check again on that thread.
    generation: Arc<AtomicU64>,
}

impl Queue {
    fn change(&self, next: Option<Request>) -> bool {
        if self.wanted.replace(next) == next {
            return false;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        true
    }

    fn scoped_provider(&self, ticket: u64, provider: CaptionProvider) -> CaptionProvider {
        let generation = self.generation.clone();
        Arc::new(move |frame| {
            if generation.load(Ordering::Acquire) == ticket {
                provider(frame)
            } else {
                None
            }
        })
    }

    fn start(self: &Rc<Self>, owner: Owner) {
        if self.wanted.get().is_some() && !self.working.replace(true) {
            self.awaiting_mount.set(false);
            let pending = self.clone();
            // An effect refresh must not cancel the worker that will service
            // the newest request. Actual workbench disposal cancels it.
            owner.run(|| spawn(async move { pending.drain().await }));
        }
    }

    async fn ready(&self, request: Request, ticket: u64) -> bool {
        // A first layout can precede the native host. Try once more after its
        // commit; later retries require an actual layout or environment change.
        for delay in [0, 100] {
            if delay != 0 {
                nsh_core::element::timer(std::time::Duration::from_millis(delay)).await;
            }
            if self.generation.load(Ordering::Acquire) != ticket {
                return false;
            }
            let generation = self.generation.clone();
            if matches!(
                run_on_main_thread(move || {
                    generation.load(Ordering::Acquire) == ticket
                        && set_caption_provider(request.node, None, request.contrast())
                })
                .await,
                Ok(true)
            ) {
                return true;
            }
        }
        false
    }

    async fn drain(&self) {
        while let Some(request) = self.wanted.get() {
            let ticket = self.generation.load(Ordering::Acquire);
            let attached = self.ready(request, ticket).await;
            if self.generation.load(Ordering::Acquire) != ticket {
                continue;
            }
            if !attached {
                self.awaiting_mount.set(true);
                break;
            }
            let provider =
                blocking(move || prepare(request.pixels, request.palette, request.reduced))
                    .await
                    .ok()
                    .flatten();
            if self.generation.load(Ordering::Acquire) != ticket {
                continue;
            }
            if let Some(provider) = provider {
                let generation = self.generation.clone();
                let current = self.scoped_provider(ticket, provider);
                let installed = run_on_main_thread(move || {
                    if generation.load(Ordering::Acquire) != ticket {
                        return false;
                    }
                    set_caption_provider(request.node, Some(current), request.contrast())
                })
                .await;
                if self.generation.load(Ordering::Acquire) == ticket
                    && !matches!(installed, Ok(true))
                {
                    self.awaiting_mount.set(true);
                }
            }
            if self.generation.load(Ordering::Acquire) == ticket {
                break;
            }
        }
        self.working.set(false);
    }
}

pub(super) fn bind(shell: &Shell) -> impl Fn(&Bounds<Points>) + use<> {
    let anchor = shell.draft_dialog_host;
    let mounted = signal(None);
    let window = shell.window.clone();
    let owner = Owner::current();
    let queue = Rc::new(Queue::default());
    let pending = queue.clone();
    effect(move || {
        let next = mounted.get().and_then(|node| {
            Some(Request {
                node,
                pixels: pixels(window.state()?.scale_factor)?,
                palette: palette(&tokens(), dark()),
                reduced: nsh_core::element::reduce_motion(),
            })
        });
        let previous = pending.wanted.get();
        let changed = pending.change(next);
        if !changed && !pending.awaiting_mount.get() {
            return;
        }
        if let Some(previous) = previous
            && next.is_none_or(|next| next.node != previous.node)
        {
            drop(run_on_main_thread(move || {
                set_caption_provider(previous.node, None, None)
            }));
        }
        if changed
            && pending.working.get()
            && let Some(request) = next
        {
            // The worker may still be rasterizing the previous palette. Send
            // the current native colors without waiting for that job to finish.
            let generation = pending.generation.clone();
            let ticket = generation.load(Ordering::Acquire);
            drop(run_on_main_thread(move || {
                if generation.load(Ordering::Acquire) == ticket {
                    set_caption_provider(request.node, None, request.contrast());
                }
            }));
        }
        pending.start(owner);
    });
    let on_layout = queue.clone();
    cleanup(move || {
        if let Some(request) = queue.wanted.get() {
            queue.change(None);
            drop(run_on_main_thread(move || {
                set_caption_provider(request.node, None, None)
            }));
        }
    });
    move |_| {
        let node = anchor.node();
        if mounted.get_untracked() != node {
            mounted.set(node);
        } else if on_layout.awaiting_mount.get() {
            on_layout.start(owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_high_contrast_requests_supply_the_native_fallback_colors() {
        let mut request = Request {
            node: 7,
            pixels: 18,
            palette: palette(&nsh_base::tokens_of(None).unwrap(), false),
            reduced: false,
        };
        assert!(request.contrast().is_none());
        request.palette.high_contrast = true;
        let contrast = request.contrast().unwrap();
        assert_eq!(contrast.foreground, request.palette.ink);
        assert_eq!(contrast.selected_foreground, request.palette.selected_ink);
        assert_eq!(contrast.selected_background, request.palette.selected_bg);
        assert_eq!(contrast.disabled_foreground, request.palette.disabled_ink);
    }

    #[test]
    fn identical_caption_inputs_keep_the_current_job_but_changed_or_removed_ones_expire_it() {
        assert_eq!([1.0, 1.25, 1.5].map(pixels), [Some(18), Some(23), Some(27)]);
        let initial = Request {
            node: 7,
            pixels: 18,
            palette: palette(&nsh_base::tokens_of(None).unwrap(), false),
            reduced: false,
        };
        let queue = Queue::default();
        assert!(queue.change(Some(initial)));
        let first = queue.generation.load(Ordering::Acquire);
        assert!(!queue.change(Some(initial)));
        assert_eq!(queue.generation.load(Ordering::Acquire), first);
        let frame = nsh_platform_windows::CaptionRequest {
            button: nsh_platform_windows::CaptionButton::Close,
            maximized: false,
            motion: nsh_platform_windows::CaptionMotion::Rest,
            elapsed_ms: 0,
            hovered: false,
            pressed: false,
            enabled: true,
            inactive: false,
            pixels: 18,
        };
        let art = prepare(18, initial.palette, true).unwrap();
        let held_by_native = queue.scoped_provider(first, art.clone());
        assert!(held_by_native(frame).is_some());
        let reduced = Request {
            reduced: true,
            ..initial
        };
        assert!(queue.change(Some(reduced)));
        assert!(held_by_native(frame).is_none());
        assert!(queue.change(Some(Request {
            pixels: 23,
            ..reduced
        })));
        assert_ne!(queue.generation.load(Ordering::Acquire), first);
        assert_eq!(queue.wanted.get().unwrap().pixels, 23);
        let latest = queue.generation.load(Ordering::Acquire);
        let newest = queue.scoped_provider(latest, art);
        assert!(queue.change(None));
        assert!(newest(frame).is_none());
        assert!(queue.wanted.get().is_none());
        assert_ne!(queue.generation.load(Ordering::Acquire), latest);
    }
}
