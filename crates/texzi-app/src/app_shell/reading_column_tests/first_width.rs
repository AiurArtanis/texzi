use super::*;
use nsh_core::{AttachmentAlignments, AttributedText, TextEngine, TextLayout, TextLine};
use nsh_platform_windows::DWriteTextEngine;

#[derive(Default)]
pub(super) struct ReadingEngine {
    pub(super) table: Rc<RefCell<Vec<(char, f32, u128)>>>,
    native: DWriteTextEngine,
    widths: Rc<RefCell<Vec<f32>>>,
}

impl TextEngine for ReadingEngine {
    type Prepared = (<DWriteTextEngine as TextEngine>::Prepared, bool, bool);

    fn prepare(&self, text: &AttributedText) -> Self::Prepared {
        self.prepare_aligned(text, &AttachmentAlignments::default())
    }
    fn prepare_aligned(&self, text: &AttributedText, a: &AttachmentAlignments) -> Self::Prepared {
        (
            self.native.prepare_aligned(text, a),
            text.text.contains("long reading line."),
            text.text.starts_with("中文 bold")
                || text.text.len() == 5 && text.text.bytes().all(|b| b.is_ascii_digit())
                || matches!(text.text.as_str(), "name" | "payload"),
        )
    }
    fn measure(&self, p: &Self::Prepared, width: Option<Points>) -> Size<Points> {
        if p.1
            && let Some(w) = width
        {
            self.widths.borrow_mut().push(w.0);
        }
        let started = Instant::now();
        let value = self.native.measure(&p.0, width);
        if p.2 {
            self.table.borrow_mut().push((
                'm',
                width.map_or(-1., |x| x.0),
                started.elapsed().as_micros(),
            ));
        }
        value
    }
    fn layout(&self, p: &Self::Prepared, size: Size<Points>) -> TextLayout {
        let started = Instant::now();
        let value = self.native.layout(&p.0, size);
        if p.2 {
            self.table
                .borrow_mut()
                .push(('l', size.width.0, started.elapsed().as_micros()));
        }
        value
    }
    fn first_baseline(&self, p: &Self::Prepared, width: Points) -> Option<Points> {
        self.native.first_baseline(&p.0, width)
    }
    fn draws_colors_from_text(&self) -> bool {
        self.native.draws_colors_from_text()
    }
    fn lines(&self, l: &TextLayout) -> Vec<TextLine> {
        self.native.lines(l)
    }
}

#[test]
fn first_rich_measure_uses_the_settled_column_and_new_edit_does_not_replay_a_stale_width() {
    START_RICH.set(true);
    MOUNTED.with(|f| f.take());
    let window = Size::new(px(960.), px(720.));
    let engine = ReadingEngine::default();
    let widths = engine.widths.clone();
    let mut core = Core::new(engine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::of::<ReadingColumnFixture>());
    settle_layout(&mut core, |_| {});
    let initial = widths.take();
    let (_shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    let file = doc.clone();
    inspect(&mut core, move || {
        let api = file.rich_reference.api::<RichEditorApi>().unwrap();
        let rev = file.source.snapshot().unwrap().revision;
        let pos = file
            .gate
            .with_visible_projection(rev, |p| p.rich_position("# 正文\n\nA ".len()))
            .flatten()
            .unwrap() as u32;
        api.set_selection(pos, pos);
        api.insert_text("X".into());
    });
    settle_layout(&mut core, |_| {});
    let edited = widths.take();
    eprintln!("DWrite initial={initial:?} edited={edited:?}");
    assert!(!initial.is_empty() && !edited.is_empty());
    let actual = *initial.last().unwrap();
    assert!(initial.iter().chain(&edited).all(|w| *w == actual));
    assert_eq!(
        inspect(&mut core, move || doc
            .source
            .snapshot()
            .unwrap()
            .rope
            .to_string()),
        "# 正文\n\nA Xlong reading line.\n"
    );
}
