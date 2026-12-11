//! Opt-in artwork for the native buttons of one mounted AppWindow.
//! Button hit tests, commands and enabled state remain owned by the native chrome.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use nsh_core::{Color, NodeId};
use windows::Win32::{
    Foundation::HWND,
    Graphics::{
        Direct2D::{
            Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
            D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1, D2D1_INTERPOLATION_MODE_LINEAR,
            ID2D1Bitmap1, ID2D1DeviceContext,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
};

use crate::{
    app_window,
    render::{color_f, rect_f},
    shell::Shell,
    surface::Surface,
};

/// The native maximize slot also displays the restore button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

/// A transition starts on a native hover or maximize/restore state change.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CaptionMotion {
    Rest,
    Hover,
    Activate,
    Deactivate,
}

/// Snapshot of one native button immediately before drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionRequest {
    pub button: CaptionButton,
    pub maximized: bool,
    pub motion: CaptionMotion,
    pub elapsed_ms: u32,
    pub hovered: bool,
    pub pressed: bool,
    pub enabled: bool,
    pub inactive: bool,
    /// Side length in device pixels of the 18-DIP square image.
    pub pixels: u32,
}

/// A previously rasterized square of premultiplied BGRA8 pixels.
/// Reusing the same Arc reuses this slot's uploaded bitmap.
pub struct CaptionArtwork {
    pub bgra: Arc<[u8]>,
    pub background: Option<Color>,
    pub opacity: f32,
    /// Request another draw while this animation is active.
    pub animate: bool,
}

/// Native glyph colors while this window's high-contrast artwork is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionContrast {
    pub foreground: Color,
    pub selected_foreground: Color,
    pub selected_background: Color,
    pub disabled_foreground: Color,
}

impl CaptionContrast {
    pub(super) fn colors(self, request: CaptionRequest) -> (Option<Color>, Color) {
        if !request.enabled {
            (None, self.disabled_foreground)
        } else if request.hovered {
            (Some(self.selected_background), self.selected_foreground)
        } else {
            (None, self.foreground)
        }
    }
}

/// Called on the UI thread during painting. Returning None uses system artwork.
pub type CaptionProvider = Arc<dyn Fn(CaptionRequest) -> Option<CaptionArtwork> + Send + Sync>;

/// Registers artwork for the native AppWindow containing a mounted view.
/// Clearing the registration of an old owner leaves the current owner intact.
pub fn set_caption_provider(
    node: NodeId,
    provider: Option<CaptionProvider>,
    contrast: Option<CaptionContrast>,
) -> bool {
    let Some(surface) = crate::surface::task_surface() else {
        return false;
    };
    let Some(view) = surface.view(node) else {
        return false;
    };
    let clear = provider.is_none() && contrast.is_none();
    if clear {
        // This also releases cached bitmaps if the owner was already detached.
        view.state_mut().caption_art = None;
    }
    let root = app_window::window_of(&surface, &view);
    let Some(hwnd) = app_window::drop_hwnd(&surface, root) else {
        return false;
    };
    let Some(shell) = crate::window::shell(hwnd) else {
        return false;
    };
    if crate::window::app_window_root(hwnd) != Some(root) {
        return false;
    }
    let current = shell
        .caption_owner
        .borrow()
        .as_ref()
        .and_then(|v| v.upgrade());
    if !clear {
        if let Some(previous) = current
            && app_window::window_of(&surface, &previous) == root
        {
            previous.state_mut().caption_art = None;
        }
        view.state_mut().caption_art = Some(Rc::new(CaptionState::new(provider, contrast)));
        shell.caption_owner.replace(Some(view.downgrade()));
    } else if current.as_ref() == Some(&view) {
        shell.caption_owner.take();
    } else {
        return true;
    }
    app_window::presentation(&surface, root, true);
    true
}

pub(super) fn current(
    surface: &Surface,
    shell: &Shell,
    hwnd: HWND,
) -> Option<(NodeId, Rc<CaptionState>)> {
    let owner = shell.caption_owner.borrow().as_ref()?.upgrade()?;
    let root = crate::window::app_window_root(hwnd)?;
    // A detached, deleted or reparented owner cannot paint over another window.
    if surface.view(owner.id()).as_ref() != Some(&owner)
        || app_window::window_of(surface, &owner) != root
    {
        return None;
    }
    let state = owner.state().caption_art.clone()?;
    Some((root, state))
}

#[derive(Clone, Copy)]
struct Track {
    hovered: bool,
    maximized: bool,
    motion: CaptionMotion,
    started: f64,
}

struct CachedBitmap {
    generation: u64,
    pixels: u32,
    data: Arc<[u8]>,
    bitmap: ID2D1Bitmap1,
}

pub(crate) struct CaptionState {
    provider: Option<CaptionProvider>,
    pub(super) contrast: Option<CaptionContrast>,
    tracks: [Cell<Option<Track>>; 3],
    playing: [Cell<bool>; 3],
    bitmaps: RefCell<[Option<CachedBitmap>; 3]>,
    needs_paint: Cell<bool>,
    scheduled: Cell<bool>,
}

impl CaptionState {
    fn new(provider: Option<CaptionProvider>, contrast: Option<CaptionContrast>) -> Self {
        Self {
            provider,
            contrast,
            playing: Default::default(),
            tracks: Default::default(),
            bitmaps: Default::default(),
            needs_paint: Cell::new(false),
            scheduled: Cell::new(false),
        }
    }

    pub(super) fn sample(&self, mut request: CaptionRequest, now: f64) -> CaptionRequest {
        let slot = &self.tracks[request.button as usize];
        let last = slot.get();
        let edge = match last {
            Some(old)
                if request.button == CaptionButton::Maximize
                    && old.maximized != request.maximized =>
            {
                Some(if request.maximized {
                    CaptionMotion::Activate
                } else {
                    CaptionMotion::Deactivate
                })
            }
            Some(old) if !request.hovered && old.motion == CaptionMotion::Hover => {
                Some(CaptionMotion::Rest)
            }
            Some(old)
                if matches!(
                    old.motion,
                    CaptionMotion::Activate | CaptionMotion::Deactivate
                ) && self.playing[request.button as usize].get() =>
            {
                None
            }
            old if request.hovered && !old.is_some_and(|s| s.hovered) => Some(CaptionMotion::Hover),
            _ => None,
        };
        let (motion, started) = match (edge, last) {
            (Some(motion), _) => (motion, now),
            (None, Some(old)) => (old.motion, old.started),
            _ => (CaptionMotion::Rest, now),
        };
        slot.set(Some(Track {
            hovered: request.hovered,
            maximized: request.maximized,
            motion,
            started,
        }));
        request.motion = motion;
        request.elapsed_ms = if motion == CaptionMotion::Rest {
            0
        } else {
            ((now - started) * 1000.0).round() as u32
        };
        request
    }

    pub(super) fn schedule(self: &Rc<Self>, surface: &Rc<Surface>, root: NodeId, animate: bool) {
        self.needs_paint.set(animate);
        if !animate || self.scheduled.replace(true) {
            return;
        }
        let state = Rc::downgrade(self);
        surface.on_draw_frame(move |surface, _| {
            let Some(state) = state.upgrade() else {
                return false;
            };
            // Only a successfully drawn animated frame may request its successor.
            // If it never paints again, withdraw at the next tick. Returning true
            // keeps this subscription on the display clock (no fresh deadline).
            let continue_frames = state.needs_paint.replace(false)
                && app_window::drop_hwnd(surface, root)
                    .and_then(|hwnd| current(surface, crate::window::shell(hwnd)?, hwnd))
                    .is_some_and(|(_, owner)| Rc::ptr_eq(&owner, &state))
                && app_window::presentation(surface, root, true).is_some();
            if !continue_frames {
                state.scheduled.set(false);
            }
            continue_frames
        });
    }

    fn bitmap(
        &self,
        dc: &ID2D1DeviceContext,
        request: CaptionRequest,
        data: Arc<[u8]>,
    ) -> Option<ID2D1Bitmap1> {
        let p = request.pixels;
        let stride = p.checked_mul(4)?;
        if p == 0 || data.len() != (stride as usize).checked_mul(p as usize)? {
            return None;
        }
        let generation = crate::gfx::generation();
        let mut bitmaps = self.bitmaps.borrow_mut();
        let slot = &mut bitmaps[request.button as usize];
        if let Some(cached) = slot.as_ref()
            && cached.generation == generation
            && cached.pixels == p
            && Arc::ptr_eq(&cached.data, &data)
        {
            return Some(cached.bitmap.clone());
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        // SAFETY: data has exactly p rows and stride bytes per row.
        let bitmap = unsafe {
            dc.CreateBitmap(
                D2D_SIZE_U {
                    width: p,
                    height: p,
                },
                Some(data.as_ptr().cast()),
                stride,
                &props,
            )
        }
        .ok()?;
        *slot = Some(CachedBitmap {
            generation,
            pixels: p,
            data,
            bitmap: bitmap.clone(),
        });
        Some(bitmap)
    }

    pub(super) fn paint(
        &self,
        dc: &ID2D1DeviceContext,
        request: CaptionRequest,
        x: f32,
        height: f32,
    ) -> Option<bool> {
        let playing = &self.playing[request.button as usize];
        playing.set(false);
        let art = (self.provider.as_ref()?)(request)?;
        if !(0.0..=1.0).contains(&art.opacity) {
            return None;
        }
        let bitmap = self.bitmap(dc, request, art.bgra)?;
        // Acquire all resources before painting either the background or the image,
        // so a failure can fall back to the whole original system button.
        unsafe {
            if let Some(color) = art.background {
                let brush = dc.CreateSolidColorBrush(&color_f(color), None).ok()?;
                dc.FillRectangle(&rect_f(x, 0., super::BUTTON_WIDTH, height), &brush);
            }
            let dst = rect_f(
                x + (super::BUTTON_WIDTH - 18.) / 2.,
                (height - 18.) / 2.,
                18.,
                18.,
            );
            dc.DrawBitmap(
                &bitmap,
                Some(&dst),
                art.opacity,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
        playing.set(art.animate);
        Some(art.animate)
    }
}

#[cfg(test)]
mod tests;
