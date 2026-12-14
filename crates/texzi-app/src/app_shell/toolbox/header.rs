use super::*;
use nsh_core::element::{font_scale, measure_text, tokens};

const FULL_PADDING: f32 = 16.0;
const SHORT_PADDING: f32 = 8.0;
const CLOSE_SIZE: f32 = 24.0;
const MIN_GAP: f32 = 4.0;

pub(in crate::app_shell) fn sidebar_header(shell: Rc<Shell>) -> AnyElement {
    let width = signal(0.0_f32);
    let title_widths = computed(|| {
        let palette = tokens();
        let family = palette
            .font("font-sans")
            .map_or("system-ui", |f| f.as_ref());
        let family = nsh_core::css_font_families(family);
        let size = font_size("meta") * font_scale();
        let font = format!("600 {size}px {family}");
        (
            measure_text(&font, crate::i18n::text("titlemenu.textToolbox")).0,
            measure_text(&font, crate::i18n::text("toolbox.toolbox")).0,
        )
    });
    let title = computed(move || {
        let (full, short) = title_widths.get();
        let available = width.get() - CLOSE_SIZE - MIN_GAP;
        if full + 2.0 * FULL_PADDING <= available {
            crate::i18n::text("titlemenu.textToolbox")
        } else if short + 2.0 * SHORT_PADDING <= available {
            crate::i18n::text("toolbox.toolbox")
        } else {
            ""
        }
    });

    view()
        .w_full()
        .min_w(px(0.0))
        .h(px(33.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(move || {
            px(
                if title.get() == crate::i18n::text("titlemenu.textToolbox") {
                    FULL_PADDING
                } else {
                    SHORT_PADDING
                },
            )
        })
        .gap(px(MIN_GAP))
        .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width.0))
        .child(
            view().flex_1().min_w(px(0.0)).child(
                text(move || title.get())
                    .accessible(false)
                    .number_of_lines(1)
                    .text_size(px(font_size("meta")))
                    .text_color(|| color("ink-2"))
                    .font_weight(FontWeight::SEMIBOLD),
            ),
        )
        .child(
            icon_button(
                CLOSE_ICON,
                crate::i18n::text("toolbox.closeTextToolbox"),
                CLOSE_SIZE,
                12.0,
            )
            .on_press(move |_: &()| shell.dismiss_toolbox()),
        )
        .into_element()
}
