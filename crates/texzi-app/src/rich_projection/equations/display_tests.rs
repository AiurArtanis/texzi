use super::NODE;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::rich_editor::{
    formats::{DocFormat, HtmlFormat, PlainTextFormat},
    view::rich_editor,
};
use nsh_core::{
    ApproxTextEngine, Core, MountItem, Size,
    element::{Environment, Root},
    platform::Os,
    prelude::*,
};

const INLINE: &str = r"p \times q";
const BLOCK: &str = r"s = v \times t + s_{0}";
const RAW: &str = concat!(
    "Inline $p \\times q$ end.\r\n\r\n",
    "$$\r\ns = v \\times t + s_{0}\r\n$$\r\n\n",
    "Guard $u \\timesfoo w$ tail.\n",
);

#[component]
fn EquationReadingFixture() -> impl IntoElement {
    let source = NativeView::fixture(RAW);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let state = gate.session().state();
    let mut found = Vec::new();
    state.doc().descendants(&mut |node, _, _, _| {
        if node.ty().name() == NODE {
            assert_eq!(
                node.node_size(),
                1,
                "a glyph preview is still one rich atom"
            );
            found.push(node.attrs()["latex"].as_str().unwrap().to_owned());
        }
        true
    });
    assert_eq!(found, [INLINE, BLOCK, r"u \timesfoo w"]);
    let plain = PlainTextFormat::default().serialize(state.doc()).unwrap();
    assert!(plain.contains(INLINE) && plain.contains(BLOCK));
    assert!(!plain.contains(['×', '₀']));
    let html = HtmlFormat::default().serialize(state.doc()).unwrap();
    assert!(html.contains(INLINE) && html.contains(BLOCK));
    assert!(!html.contains(['×', '₀']));
    let reopened = HtmlFormat::default().parse(state.schema(), &html).unwrap();
    assert_eq!(reopened.to_json(), state.doc().to_json());
    assert_eq!(source.current_body().unwrap().to_utf8(), RAW.as_bytes());
    rich_editor().editor(gate.session())
}

#[test]
fn mounted_equation_ink_shows_glyphs_while_html_and_plain_text_keep_latex() {
    let size = Size::new(px(800.0), px(540.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<EquationReadingFixture>(|| ()));
    let mut drawn = Vec::new();
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::Text { text, .. } = item {
                    drawn.push(text.visible_text().to_string());
                }
            }
        }
    }
    assert!(drawn.iter().any(|text| text.contains("p × q")), "{drawn:?}");
    assert!(
        drawn.iter().any(|text| text.contains("s = v × t + s₀")),
        "{drawn:?}"
    );
    assert!(
        drawn.iter().any(|text| text.contains(r"u \timesfoo w")),
        "{drawn:?}"
    );
}
