//! Native editing checkpoint. File IO and rich-text integration follow separately.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{} {}] {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

static LOGGER: StderrLogger = StderrLogger;

#[cfg(windows)]
mod app_shell;
#[cfg(windows)]
mod block_controls;
#[cfg(windows)]
mod code_controls;
#[cfg(all(test, windows))]
mod code_controls_tests;
#[cfg(windows)]
mod code_highlight;
#[cfg(all(test, windows))]
mod cross_view_history_tests;
#[cfg(windows)]
mod native_menu;
#[cfg(windows)]
mod origami;
#[cfg(windows)]
mod palette_icons;
#[cfg(windows)]
mod rich_links;
#[cfg(windows)]
mod settings;
#[cfg(all(test, windows))]
mod syntax_matrix_tests;
#[cfg(windows)]
mod tab_transfer;
#[cfg(windows)]
mod zen_state;

#[cfg(windows)]
use texzi_app::{explorer_menu, quick_open, workspace};

#[cfg(windows)]
mod editor_owner;
#[cfg(all(test, windows))]
mod entity_position_tests;
#[cfg(all(test, windows))]
mod heading_input_regression_tests;
#[cfg(all(test, windows))]
mod list_structural_tests;
#[cfg(all(test, windows))]
mod quiet_input_tests;
#[cfg(windows)]
mod raw_block_controls;
#[cfg(all(test, windows))]
mod raw_block_delete_tests;
#[cfg(windows)]
mod rich_commands;
#[cfg(windows)]
mod rich_controls;
#[cfg(windows)]
mod rich_images;
#[cfg(windows)]
mod rich_owner;
#[cfg(windows)]
mod rich_projection;
#[cfg(all(test, windows))]
mod rich_thumb_tests;
#[cfg(windows)]
mod startup_fault;
#[cfg(windows)]
mod table_controls;
#[cfg(all(test, windows))]
mod table_controls_tests;
#[cfg(windows)]
mod table_navigation;
#[cfg(all(test, windows))]
mod table_navigation_tests;
mod text_transforms;

#[cfg(windows)]
mod app {
    use nsh_core::prelude::*;
    use nsh_platform_windows as platform;

    const WINDOW_TITLE: &str = "texzi — 原生编辑";

    fn source_text_advance(font: &nsh_core::canvas::CanvasFont, text: &str) -> Points {
        thread_local! {
            static ENGINE: platform::DWriteTextEngine = platform::DWriteTextEngine::default();
        }
        ENGINE.with(|engine| nsh_core::canvas::measure_line(engine, font, text))
    }

    #[test]
    fn source_text_advance_matches_the_native_canvas_width() {
        let comparison = platform::DWriteTextEngine::default();
        for css in ["14px monospace", "17px 'Segoe UI', sans-serif"] {
            let font = nsh_core::canvas::CanvasFont::parse(css).unwrap();
            for text in ["", " ", "A", "い", "字", "👩🏽‍💻", "e\u{301}", "正文 ", "مرحبا"]
            {
                let text = text.repeat(64);
                assert_eq!(
                    source_text_advance(&font, &text),
                    nsh_core::canvas::line_metrics(&comparison, &font, &text).width
                );
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn rich_classes() -> nsh_base::rich_editor::view::RichEditorClasses {
        rich_classes_for_editor(false, false, crate::origami::font_size("richBody"))
    }

    pub(crate) fn rich_classes_for_editor(
        wide: bool,
        zen: bool,
        body_size: f32,
    ) -> nsh_base::rich_editor::view::RichEditorClasses {
        let inset = if zen {
            "p-0"
        } else if wide {
            "px-[44px] pt-[24px] pb-8"
        } else {
            "p-4"
        };
        rich_classes_with_inset(body_size, inset, zen)
    }

    pub(crate) fn rich_classes_with_inset(
        body_size: f32,
        inset: &str,
        zen: bool,
    ) -> nsh_base::rich_editor::view::RichEditorClasses {
        use std::collections::BTreeMap;
        let mut classes = nsh_base::rich_editor::view::RichEditorClasses::default();
        let default_body_size = crate::origami::font_size("richBody");
        let scale = body_size / default_body_size;
        let typography = |size, leading, style| {
            format!(
                "text-[{:.2}px] leading-[{:.2}px] {style}",
                size * scale,
                leading * scale
            )
        };
        let size_only = |size, style| format!("text-[{:.2}px] {style}", size * scale);
        classes.content = Some(typography(default_body_size, 26.0, inset).into());
        classes.image_paragraph = Some(size_only(
            12.0,
            "max-w-[340px] min-h-[59px] justify-center rounded-[9px] bg-muted border border-(--chrome-edge) px-[12px] py-[8px] mt-[23px] text-(--ink-2)",
        ).into());
        classes.nodes = Some(BTreeMap::from([
            ("paragraph".into(), "mb-[10px]".into()),
            ("heading".into(), "font-semibold".into()),
            (
                "heading[level=1]".into(),
                typography(26.0, 40.0, "mt-[10px] mb-[12px] text-(--syn-h1)"),
            ),
            (
                "heading[level=2]".into(),
                typography(21.0, 32.0, "mt-[14px] mb-[10px] text-(--syn-h2)"),
            ),
            (
                "heading[level=3]".into(),
                typography(18.0, 28.0, "mt-[12px] mb-[8px] text-(--syn-h3)"),
            ),
            (
                "heading[level=4]".into(),
                typography(16.0, 26.0, "mt-[10px] mb-[6px] text-(--syn-h4)"),
            ),
            (
                "heading[level=5]".into(),
                typography(15.0, 26.0, "mt-[8px] mb-[4px] text-(--syn-h5)"),
            ),
            (
                "heading[level=6]".into(),
                typography(14.0, 24.0, "mt-[8px] mb-[4px] tracking-[0.02em] text-(--syn-h6)"),
            ),
            (
                "codeBlock".into(),
                typography(13.0, 21.0, "font-mono max-w-[732px] rounded-lg bg-muted border border-(--chrome-edge) px-[14px] py-[10px] my-[6px]"),
            ),
            (
                "blockquote".into(),
                if zen {
                    "border-l-[3px] border-(--iris) rounded-r-lg bg-muted text-(--ink-2) px-4 py-[6px] mt-[21px] mb-[10px]"
                } else {
                    "border-l-[3px] border-(--active-paper-edge) rounded-r-lg bg-muted text-(--ink-2) px-4 py-[6px] my-[10px]"
                }.into(),
            ),
            ("bulletList".into(), "pl-5 my-1".into()),
            ("orderedList".into(), "pl-5 my-1".into()),
            (
                "table".into(),
                "mt-[42px] mb-[10px] rounded-[10px] overflow-hidden border-(--active-paper-edge)".into(),
            ),
            (
                "tableCell".into(),
                size_only(14.0, "border-border px-[14px] py-1"),
            ),
            (
                "tableHeader".into(),
                size_only(14.0, "font-semibold bg-muted border-border px-[14px] py-1"),
            ),
        ]));
        classes.marks = Some(BTreeMap::from([
            ("bold".into(), "font-bold".into()),
            ("italic".into(), "italic".into()),
            ("strike".into(), "line-through".into()),
            (
                "link".into(),
                "text-(--iris) underline underline-offset-3".into(),
            ),
            ("code".into(), "font-mono bg-muted".into()),
        ]));
        classes.task_checkbox =
            Some("w-4 h-4 border border-foreground checked:bg-foreground".into());
        classes
    }

    // The native app has one immutable launch request per process.
    static STARTUP: std::sync::OnceLock<crate::workspace::StartupMode> = std::sync::OnceLock::new();

    fn workbench_minimum_client_size() -> Size<Points> {
        use crate::app_shell::window_metrics::{MIN_CLIENT_HEIGHT, MIN_CLIENT_WIDTH};
        size(px(MIN_CLIENT_WIDTH), px(MIN_CLIENT_HEIGHT))
    }

    #[component]
    fn Window() -> impl IntoElement {
        let mut attributes = crate::origami::VisualPreferences::window_attributes();
        attributes.min_size = Some(Some(workbench_minimum_client_size()));
        nsh_core::element::desktop::window()
            .id("main")
            .title(WINDOW_TITLE)
            .attributes(attributes)
            .default_size(size(px(960.0), px(640.0)))
            .content(move || {
                provide_context(nsh_base::editor::EditorTextAdvance(source_text_advance));
                crate::app_shell::view_shell(STARTUP.get().expect("startup request"))
            })
    }

    pub fn run(startup: crate::workspace::StartupMode) -> std::process::ExitCode {
        STARTUP
            .set(startup)
            .expect("only one launch request per process");
        let mut main_window = nsh_core::desktop::MainWindowOptions::default();
        main_window.attributes.min_size = Some(Some(workbench_minimum_client_size()));
        let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
        title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
        title_bar.height = Some(px(crate::origami::metric("title")));
        main_window.attributes.title_bar = Some(title_bar);
        platform::run_app(
            platform::AppSource::Rust(
                platform::Root::of::<Window>()
                    .tokens(crate::origami::initial_tokens())
                    .main_window(main_window),
            ),
            platform::AppOptions {
                title: WINDOW_TITLE.to_owned(),
                app_id: "dev.texzi.tx00".to_owned(),
                size: (960, 640),
                host_full_screen_shortcut: false,
                ..Default::default()
            },
        )
    }
}

fn main() -> std::process::ExitCode {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(texzi_search::pcre::WORKER_FLAG))
    {
        return std::process::ExitCode::from(texzi_search::pcre::worker_main() as u8);
    }
    if let Err(error) = log::set_logger(&LOGGER) {
        eprintln!("texzi: cannot initialize diagnostics: {error}");
        return std::process::ExitCode::FAILURE;
    }
    log::set_max_level(log::LevelFilter::Info);
    #[cfg(windows)]
    {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let startup = if args.len() == 1 && args[0] == workspace::STARTUP_FAULT {
            if let Err(error) = startup_fault::arm() {
                log::error!("Cannot arm TX00 startup fixture (not an NSH failure result): {error}");
                return std::process::ExitCode::FAILURE;
            }
            workspace::StartupMode::RestoreAll
        } else {
            match workspace::parse_gui_args(args) {
                Ok(startup) => startup,
                Err(error) => {
                    log::error!("{error}");
                    return std::process::ExitCode::from(2);
                }
            }
        };
        app::run(startup)
    }
    #[cfg(not(windows))]
    {
        eprintln!("texzi TX-00 requires Windows x64 MSVC.");
        std::process::ExitCode::FAILURE
    }
}
