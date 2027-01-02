//! Windows backend for nsh: a Win32 window per surface, the views drawn
//! with Direct2D, text laid out with DirectWrite.
//!
//! - Each node is an [`view::NshView`], a retained view the core placed at
//!   its frame. A surface's window draws the whole tree with Direct2D into
//!   a flip-model swap chain ([`render`]): shadows and background, the
//!   content (text, image, canvas), the children, the border, then the
//!   items the view hosts (text editors, headers). nsh content needs no
//!   child windows. A window with web views composes them with
//!   DirectComposition between layers of what nsh draws before and after
//!   each one ([`compose`]), so nsh content drawn over a page covers it.
//! - The engine runs on its own thread ([`nsh_engine::Engine`]); each
//!   commit is one message posted to the window ([`surface`]).
//! - Text is shaped and broken into lines by DirectWrite on the engine
//!   thread; the main thread draws the layout it produced ([`text`]).
//! - Native animations and JS frame requests run on a frame ticker paced
//!   by the compositor (`DwmFlush`, [`window`]).
//!
//! [`AppView`] is one surface as a window (top-level or a child of the
//! embedding app's window); [`run_app`] opens one and runs the message
//! loop. Off Windows this crate is empty.

#![cfg(windows)]

mod access;
#[cfg(feature = "dev")]
mod agent;
mod animation;
mod app;
mod app_window;
#[cfg_attr(not(feature = "media"), path = "audio_off.rs")]
mod audio;
mod backdrop;
mod canvas;
mod chrome;
mod compose;
mod decor;
#[cfg(feature = "dev")]
pub mod dev;
mod file_drop;
mod file_requests;
mod fps;
mod geom;
mod gfx;
mod global_shortcut;
mod image;
mod input;
mod keyboard;
mod keymap;
mod linking;
mod login_item;
mod mount;
mod native;
mod navigation;
mod notifications;
mod performance;
#[doc(hidden)]
pub use performance::FirstPage as SyntheticFirstPage;
#[doc(hidden)]
pub use performance::edits as synthetic_edits;
#[doc(hidden)]
pub use performance::remember_launch as remember_synthetic_launch;
mod picker;
mod presence;
mod render;
mod richedit;
mod scroll;
mod selectable_view;
mod session;
mod shader;
mod shell;
mod surface;
#[cfg(feature = "dev")]
mod synth;
mod system;
mod text;
mod text_input;
mod transition;
mod tray;
mod view;
mod window;
mod window_close;
mod window_state;

pub use crate::access::set_node_accelerator_key;
pub use crate::app_window::draft_entry::DraftEntry;
pub use crate::app_window::node_has_mica_alt;

/// The one live main window in this UI task. Never the hidden registration
/// window, draft window, or a window inferred from its caption.
pub fn workbench_handle() -> Option<usize> {
    let surface = crate::surface::task_surface()?;
    crate::app_window::workbench(&surface).map(|(_, hwnd)| hwnd.0 as usize)
}
pub use crate::chrome::caption::{
    CaptionArtwork, CaptionButton, CaptionContrast, CaptionMotion, CaptionProvider, CaptionRequest,
    set_caption_provider,
};
pub use crate::chrome::{
    TextMenuTarget, finish_text_menu, focused_text_menu_target, focused_text_menu_target_in,
};
pub use crate::decor::local_glass::{
    LocalGlassStyle, refresh_local_glass_pressure, set_local_glass,
};
pub use crate::file_drop::{FileDropInspection, FileDropPolicy, set_file_drop_admission};
pub use crate::file_requests::{
    pick_recovered_draft_save_path, pick_workbench_paths, pick_workbench_save_path,
    recycle_workspace_folder, with_document_save_types, with_english_document_save_types,
};
pub use crate::global_shortcut::{
    NativeShortcutError, NativeShortcutOwner, NativeShortcutRegistration, register_native_shortcut,
    unregister_native_shortcut,
};
pub use crate::image::pasted_raster_mime;
pub use crate::scroll::overlay::auto_hide_scrollbars;
pub use crate::surface::node_presentation;
pub use crate::system::set_dialog_family;
pub use crate::system::{
    RecoveredDraftChoice, RecoveredDraftDetails, WorkspaceRecycleIcon,
    show_file_overwrite_confirmation, show_recovered_draft_dialog,
    show_recovered_draft_dialog_with_details, show_save_failure,
    show_workspace_recycle_confirmation,
};
pub use crate::text::set_inline_code_edges;
pub use crate::window::{
    ZenFullScreen, app_window_has_transparent_composition, enter_zen_full_screen,
    exit_zen_full_screen,
};
pub use crate::window_state::display_for_window;
pub use nsh_core::{
    Cursor, file_type,
    platform::{Appearance, Locale},
};
pub use nsh_engine::{
    App, Bundle, ByteSize, CacheLocation, CacheOptions, CachePolicy, Limits, Root,
};
pub use windows;

#[cfg(feature = "dev")]
pub use crate::app::set_root;
pub use crate::{
    app::{
        AppOptions, AppSource, AppView, WorkAreaWindow, debug_output, fatal_error, run_app,
        set_components, set_ui_sets,
    },
    compose::Placement,
    image::AssetBase,
    native::{
        ComponentContext, ComponentFactory, Components, NativeComponent, Pointer, PointerKind,
        Wheel,
    },
    text::{DWriteTextEngine, installed_font_family},
};
