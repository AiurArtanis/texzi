//! #330: a paragraph whose source is open keeps its pictures in view below.
use super::*;
use nsh_core::{EventKind, EventPayload, geometry::DevicePixels};
use nsh_platform_windows::DWriteTextEngine;
use std::fs;

const TEXT: &str = "Above\n\nBefore ![one](one.png) after\n\nBelow\n";

#[component]
fn PreviewFixture() -> impl IntoElement {
    let shell = Shell::new();
    let path = PREVIEWED.with_borrow(Clone::clone);
    let source = NativeView::open_file(&path).unwrap();
    let doc = shell.add_with_mode(source, Some(path), Some(true));
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

thread_local! {
    static PREVIEWED: RefCell<std::path::PathBuf> = RefCell::default();
}

/// The parents of all mounted views, and the pictures by their file name.
#[derive(Default)]
struct Views {
    parents: HashMap<NodeId, NodeId>,
    previews: Vec<NodeId>,
    pictures: HashMap<NodeId, String>,
    texts: HashMap<NodeId, String>,
}

impl Views {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        settle_layout(core, |item| match item {
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                self.parents.remove(&id);
            }
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some(crate::rich_images::PREVIEW) =>
            {
                self.previews.push(id);
            }
            MountItem::Image {
                id,
                source: Some(source),
                ..
            } => {
                let name = source.uri.rsplit(['/', '\\']).next().unwrap().to_owned();
                self.pictures.insert(id, name);
            }
            MountItem::Text { id, text, .. } => {
                self.texts.insert(id, text.text.to_string());
            }
            _ => {}
        });
    }

    fn below(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        while let Some(&parent) = self.parents.get(&id) {
            if parent == ancestor {
                return true;
            }
            id = parent;
        }
        false
    }

    /// The preview that is still mounted, with the pictures and texts in it.
    fn preview(&self) -> Option<(NodeId, Vec<&str>, Vec<&str>)> {
        let root = *self.previews.last()?;
        self.parents.get(&root)?;
        let within = |items: &'_ HashMap<NodeId, String>| -> Vec<NodeId> {
            items
                .keys()
                .copied()
                .filter(|&id| self.below(id, root))
                .collect()
        };
        let pictures = within(&self.pictures);
        let texts = within(&self.texts);
        Some((
            root,
            pictures.iter().map(|id| &*self.pictures[id]).collect(),
            texts.iter().map(|id| &*self.texts[id]).collect(),
        ))
    }
}

#[test]
fn a_picture_stays_in_view_below_its_open_source() {
    let dir = std::env::temp_dir().join(format!("texzi-preview-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.md");
    fs::write(&path, TEXT).unwrap();
    PREVIEWED.set(path.clone());
    let window = Size::new(px(960.), px(720.));
    let mut core = Core::new(DWriteTextEngine::default(), window);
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
    core.mount_root(&Root::new::<PreviewFixture>(|| ()));
    let mut views = Views::default();
    views.settle(&mut core);
    let (_shell, doc) = MOUNTED.with(|slot| slot.take().unwrap());
    assert!(views.preview().is_none(), "no source is open yet");

    let place = |core: &mut Core<DWriteTextEngine>, text: &str| {
        let (doc, at) = (doc.clone(), TEXT.find(text).unwrap() + 1);
        inspect(core, move || {
            let revision = doc.source.snapshot().unwrap().revision;
            doc.gate
                .command(|| doc.gate.go_to_source(revision, at, true))
                .unwrap();
        });
    };
    place(&mut core, "Before");
    views.settle(&mut core);
    let (root, pictures, texts) = views.preview().expect("the preview below the source");
    assert_eq!((pictures, texts), (vec!["one.png"], vec![]));
    let source = views
        .texts
        .iter()
        .find(|(_, text)| text.contains("Before ![one](one.png) after"))
        .map(|(&id, _)| id)
        .expect("the source above");
    let image = views
        .pictures
        .keys()
        .copied()
        .find(|&id| views.below(id, root))
        .unwrap();
    let loaded = Size::new(DevicePixels(1200), DevicePixels(600));
    core.component_event(image, EventKind::Load, &EventPayload::Image(loaded));
    views.settle(&mut core);
    let above = core.measure(source).unwrap();
    let below = core.measure(image).unwrap();
    assert!(below.page.y >= above.page.y + above.frame.size.height);
    let shown = below.frame.size;
    assert_eq!((shown.width, shown.height), (px(300.), px(150.)));

    // Typing beside the address does not touch the picture.
    let mounted = views.previews.len();
    let file = doc.clone();
    inspect(&mut core, move || {
        file.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .insert_text("x".into())
    });
    views.settle(&mut core);
    assert_eq!(views.previews.len(), mounted);
    assert_eq!(views.preview().unwrap().1, ["one.png"]);

    // A picture that is not there says what the source refers to.
    core.component_event(
        image,
        EventKind::Error,
        &EventPayload::Error {
            message: "missing".into(),
        },
    );
    views.settle(&mut core);
    let (_, pictures, texts) = views.preview().unwrap();
    assert!(pictures.is_empty());
    assert!(texts[0].contains("one.png"), "{texts:?}");

    place(&mut core, "Below");
    views.settle(&mut core);
    assert!(views.preview().is_none(), "the source is closed again");
    let file = doc.clone();
    let text = inspect(&mut core, move || file.source.text().unwrap());
    assert_eq!(text, TEXT.replacen("B", "Bx", 1));
    drop(doc);
    let _ = fs::remove_dir_all(&dir);
}
