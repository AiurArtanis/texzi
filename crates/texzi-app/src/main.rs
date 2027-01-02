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
mod i18n;
#[cfg(windows)]
mod native_menu;
#[cfg(windows)]
mod origami;
#[cfg(windows)]
mod origami_icons;
#[cfg(windows)]
mod palette_icons;
#[cfg(windows)]
mod rich_links;
#[cfg(windows)]
mod settings;
mod shortcuts;
#[cfg(windows)]
mod static_svg;
#[cfg(all(test, windows))]
mod syntax_matrix_tests;
#[cfg(windows)]
mod tab_transfer;
#[cfg(windows)]
mod update_deploy;
#[cfg(windows)]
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
#[cfg(windows)]
mod markdown_adapter;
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

    #[cfg(test)]
    pub(crate) fn rich_classes_for_editor(
        wide: bool,
        zen: bool,
        body_size: f32,
    ) -> nsh_base::rich_editor::view::RichEditorClasses {
        let inset = if zen {
            "pt-[24px]"
        } else if wide {
            "px-[44px] pt-[16px] pb-8"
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
        let typography = |size, leading, style: &str| {
            format!(
                "text-[{:.2}px] leading-[{:.2}px] {style}",
                size * scale,
                leading * scale
            )
        };
        let size_only = |size, style: &str| format!("text-[{:.2}px] {style}", size * scale);
        let space = |axis, value| format!("{axis}-[{:.2}px]", value * scale);
        let margins = |top, bottom| format!("{} {}", space("mt", top), space("mb", bottom));
        classes.content = Some(
            typography(
                default_body_size,
                default_body_size * 1.65,
                &format!("font-(family-name:--font-body) {inset}"),
            )
            .into(),
        );
        classes.image_paragraph = Some(size_only(
            12.0,
            &format!("max-w-[340px] min-h-[59px] justify-center rounded-[9px] bg-muted border border-(--chrome-edge) px-[12px] py-[8px] text-(--ink-2) {}", margins(12.0, 10.0)),
        ).into());
        let outer_list = format!("{} {}", space("pl", 22.0), margins(2.0, 12.0));
        let quote_edge = if zen {
            "border-(--iris)"
        } else {
            "border-(--active-paper-edge)"
        };
        let mut nodes = BTreeMap::from([
            // A rule is an empty block. Paint its own hairline independently
            // of the short, blinking gap caret at the block edge.
            (
                "horizontalRule".into(),
                format!("h-[1px] bg-(--muted-readable) {}", margins(8.0, 8.0)),
            ),
            ("paragraph".into(), space("mb", 10.0)),
            ("heading".into(), "font-semibold".into()),
            (
                "codeBlock".into(),
                typography(
                    13.0,
                    21.0,
                    &format!(
                        "font-mono max-w-[732px] rounded-lg bg-muted border border-(--chrome-edge) px-[14px] py-[10px] {}",
                        margins(12.0, 12.0)
                    ),
                ),
            ),
            (
                "blockquote".into(),
                format!(
                    "border-l-[3px] {quote_edge} rounded-r-lg bg-muted text-(--ink-2) px-[14px] py-[8px] {}",
                    margins(12.0, 14.0)
                ),
            ),
            ("bulletList".into(), outer_list.clone()),
            ("orderedList".into(), outer_list.clone()),
            ("taskList".into(), outer_list),
            ("listItem".into(), space("mb", 3.0)),
            ("taskItem".into(), space("mb", 3.0)),
            (
                "table".into(),
                format!(
                    "rounded-[10px] overflow-hidden border-(--active-paper-edge) {}",
                    margins(14.0, 12.0)
                ),
            ),
            (
                "tableCell".into(),
                size_only(14.0, "border-border px-[14px] py-1"),
            ),
            (
                "tableHeader".into(),
                size_only(14.0, "font-semibold border-border px-[14px] py-1"),
            ),
        ]);
        for (level, size, leading, top, bottom) in [
            (1, 26.0, 36.0, 24.0, 10.0),
            (2, 21.0, 30.0, 20.0, 8.0),
            (3, 18.0, 26.0, 16.0, 6.0),
            (4, 16.0, 26.0, 12.0, 4.0),
            (5, 15.0, 26.0, 12.0, 4.0),
            (6, 14.0, 24.0, 12.0, 4.0),
        ] {
            // Light H1 and H2 prose inks meet contrast at title size only.
            // Below that size they use the outline ink of the same level.
            let (large, small) = crate::origami::heading_tokens(level);
            let ink = if level > 2 || size * scale >= 21.0 {
                large
            } else {
                small
            };
            // H6 has the size of small body text; the tracking sets it apart.
            let shape = match level {
                1 | 2 => "font-bold ",
                6 => "tracking-[0.02em] ",
                _ => "",
            };
            nodes.insert(
                format!("heading[level={level}]"),
                typography(
                    size,
                    leading,
                    &format!("{shape}text-(--{ink}) {}", margins(top, bottom)),
                ),
            );
        }
        classes.nodes = Some(nodes);
        classes.block_contexts = Some(BTreeMap::from([
            ("imageParagraph".into(), margins(12.0, 10.0)),
            (
                "nestedList".into(),
                format!("{} {}", space("pl", 20.0), margins(3.0, 0.0)),
            ),
            ("listParagraph".into(), "mb-0".into()),
            ("subsequentListParagraph".into(), space("mt", 10.0)),
            ("afterBlankLine".into(), space("mt", 7.0)),
            ("lastListItem".into(), "mb-0".into()),
            ("headingTwoAfterOne".into(), space("mt", 12.0)),
            ("firstDocumentBlock".into(), "mt-0".into()),
            ("lastDocumentParagraph".into(), "mb-0".into()),
        ]));
        classes.marks = Some(BTreeMap::from([
            ("bold".into(), "font-bold".into()),
            ("italic".into(), "italic".into()),
            ("strike".into(), "line-through".into()),
            (
                "link".into(),
                "text-(--iris) underline underline-offset-3".into(),
            ),
            ("code".into(), "font-mono font-normal text-(--inline-code-ink) bg-(--inline-code-paper) rounded-[4px] px-[5px] py-[1px] border border-(--inline-code-edge)".into()),
        ]));
        classes.task_checkbox =
            Some("w-4 h-4 border border-foreground checked:bg-foreground".into());
        classes
    }

    // The native app has one immutable launch request per process.
    static STARTUP: std::sync::OnceLock<crate::app_shell::Launch> = std::sync::OnceLock::new();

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
                provide_context(nsh_base::editor::EditorTextWindow(
                    platform::DWriteTextEngine::source_window,
                ));
                crate::app_shell::view_shell(STARTUP.get().expect("startup request"))
            })
    }

    pub fn run(startup: crate::workspace::StartupMode) -> std::process::ExitCode {
        let launch = match crate::app_shell::Launch::prepare(startup) {
            Ok(Some(request)) => request,
            Ok(None) => return std::process::ExitCode::SUCCESS,
            Err(error) => {
                log::warn!("Automatic recovery skipped: {error}");
                return std::process::ExitCode::FAILURE;
            }
        };
        assert!(
            STARTUP.set(launch).is_ok(),
            "only one launch request per process"
        );
        platform::set_inline_code_edges(crate::origami::inline_code_edges());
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
                app_id: crate::app_shell::taskbar::app_id(),
                size: (960, 640),
                host_full_screen_shortcut: false,
                work_area_window: Some(crate::app_shell::WORK_AREA_WINDOW),
                uia_keyboard_sink_id: Some(crate::app_shell::BLITZ_KEYBOARD_INPUT_ID),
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
        let mut startup = if args.len() == 1 && args[0] == workspace::STARTUP_FAULT {
            if let Err(error) = startup_fault::arm() {
                log::error!("Cannot arm TX00 startup fixture (not an NSH failure result): {error}");
                return std::process::ExitCode::FAILURE;
            }
            workspace::StartupMode::RestoreAll
        } else if let Some(route) = app_shell::taskbar::startup(&args) {
            let Ok(route) = route else {
                log::error!("Stale or invalid taskbar shortcut");
                return std::process::ExitCode::from(2);
            };
            route
        } else {
            match workspace::parse_gui_args(args) {
                Ok(startup) => startup,
                Err(error) => {
                    log::error!("{error}");
                    return std::process::ExitCode::from(2);
                }
            }
        };
        // The performance probes accept only a launch in their own folder. They
        // start with the first window, when this process has left it.
        nsh_platform_windows::remember_synthetic_launch();
        if let Err(error) = std::env::current_exe()
            .and_then(|program| startup.leave_launch_folder(program.parent().unwrap_or(&program)))
        {
            log::warn!("Cannot leave the launch folder: {error}");
        }
        app::run(startup)
    }
    #[cfg(not(windows))]
    {
        eprintln!("texzi TX-00 requires Windows x64 MSVC.");
        std::process::ExitCode::FAILURE
    }
}
