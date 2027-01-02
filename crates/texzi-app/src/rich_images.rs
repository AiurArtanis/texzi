//! Application-owned image presentation. Loading/selection is local viewing
//! state; document image attributes remain untouched in the shared Store.
mod resize;
use crate::origami::{border_width, center_action, color, font_size};
use crate::rich_owner::image_resize;
use nsh_base::rich_editor::{
    model::{Attrs, Fragment, Node, Schema},
    state::NodeSelection,
    view::{EditorSession, NodeView, NodeViewCx, RichEditorClasses},
};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityRole, EllipsizeMode, element::ImageSrc};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImagePlan {
    original: String,
    resolved: Option<String>,
    alt: String,
    remote: bool,
    notice: String,
}
fn decoded_path(raw: &str) -> String {
    let mut bytes = Vec::new();
    let input = raw.as_bytes();
    let mut at = 0;
    while at < input.len() {
        if input[at] == b'%'
            && at + 2 < input.len()
            && input[at + 1].is_ascii_hexdigit()
            && input[at + 2].is_ascii_hexdigit()
        {
            if let Ok(value) = u8::from_str_radix(&raw[at + 1..at + 3], 16) {
                bytes.push(value);
                at += 3;
                continue;
            }
        }
        bytes.push(input[at]);
        at += 1;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| raw.into())
}
fn plan(src: &str, alt: &str, document: Option<&Path>) -> ImagePlan {
    let lower = src.to_ascii_lowercase();
    let file_authority = lower
        .strip_prefix("file://")
        .and_then(|tail| tail.split(['/', '\\']).next())
        .is_some_and(|host| !host.is_empty() && host != "localhost");
    let remote = lower.starts_with("https://")
        || lower.starts_with("http://")
        || file_authority
        || src.starts_with("//")
        || src.starts_with("\\\\");
    let (resolved, notice) = if src.is_empty() {
        (
            None,
            crate::i18n::text("image.missingImageAddressSelectTheItsProperties").into(),
        )
    } else if remote {
        (
            Some(if src.starts_with("//") {
                format!("https:{src}")
            } else {
                src.into()
            }),
            crate::i18n::text("image.remoteImageNotLoaded").into(),
        )
    } else if lower.starts_with("file:") || lower.starts_with("data:") {
        (
            Some(src.into()),
            crate::i18n::text("image.loadingImage").into(),
        )
    } else {
        let path = PathBuf::from(decoded_path(src));
        if path.is_absolute() {
            (
                Some(path.to_string_lossy().into_owned()),
                crate::i18n::text("image.loadingImage").into(),
            )
        } else if src.contains("://")
            || lower.starts_with("blob:")
            || lower.starts_with("javascript:")
        {
            (
                None,
                crate::i18n::text("image.unsupportedAddressSelectTheImageItsProperties").into(),
            )
        } else if let Some(parent) = document
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
        {
            (
                Some(parent.join(path).to_string_lossy().into_owned()),
                crate::i18n::text("image.loadingImage").into(),
            )
        } else {
            (
                None,
                crate::i18n::text("image.saveTheDocumentOrChangeImagePaths").into(),
            )
        }
    };
    ImagePlan {
        original: src.into(),
        resolved,
        alt: if alt.trim().is_empty() {
            crate::i18n::text("image.noAltText").into()
        } else {
            alt.into()
        },
        remote,
        notice,
    }
}
fn preview_size(width: f32, height: f32) -> (f32, f32) {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return (240.0, 160.0);
    }
    let scale = (300.0 / width).min(180.0 / height).min(1.0);
    ((width * scale).max(16.0), (height * scale).max(16.0))
}

pub fn select_image(session: &EditorSession, pos: usize) -> Result<(), String> {
    if session.composing() {
        return Err(crate::i18n::text("image.finishOrCancelCompositionBeforeAnImage").into());
    }
    let state = session.state();
    if !state
        .doc()
        .node_at(pos)
        .is_some_and(|node| node.ty().name() == "image")
    {
        return Err(crate::i18n::text("image.imagePositionChangedSelectItItAgain").into());
    }
    let mut tr = state.tr();
    tr.set_selection(NodeSelection::create(state.doc(), pos));
    session.dispatch(tr).map_err(|e| e.to_string())
}

/// The first press selects an image, a second one soon after opens its source.
struct Opening {
    owner: Option<u64>,
    last: Cell<Option<Instant>>,
}

impl Opening {
    const PAUSE: Duration = Duration::from_millis(500);

    fn of(owner: Option<u64>) -> Self {
        Self {
            owner,
            last: Cell::new(None),
        }
    }

    fn press(&self) {
        let last = self.last.replace(Some(Instant::now()));
        if last.is_some_and(|last| last.elapsed() < Self::PAUSE)
            && let Some(owner) = self.owner
        {
            self.last.set(None);
            crate::rich_owner::open_selected_image(owner);
        }
    }
}

/// The pictures of a paragraph whose source is open, below it. They only show
/// what the source says; nothing is loaded from a remote address.
fn previews(pictures: &str, schema: &Schema, document: Option<&Path>) -> AnyElement {
    let pictures: Vec<Attrs> = serde_json::from_str(pictures).unwrap_or_default();
    view()
        .test_id(PREVIEW)
        .flex_row()
        .flex_wrap()
        .gap(px(8.0))
        .pt(px(8.0))
        .pb(px(4.0))
        .children(
            pictures
                .into_iter()
                .map(|attrs| preview(attrs, schema, document)),
        )
        .into_element()
}

pub(crate) const PREVIEW: &str = "texzi.image.preview";

fn preview(attrs: Attrs, schema: &Schema, document: Option<&Path>) -> AnyElement {
    let address = attrs
        .get("src")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let wiki = attrs.contains_key(crate::rich_projection::wiki_images::SPELLING);
    let display = plan(&address, "", document);
    let size = signal((240.0, 160.0));
    let picture = signal(None::<ImageSrc>);
    // Why there is no picture, together with what the source refers to.
    let missing = move |reason: &str| Some(format!("{reason} · {address}"));
    let notice = signal(None::<String>);
    if wiki {
        let node = schema.node("image", Some(attrs), Fragment::empty(), vec![]);
        let asset = node
            .ok()
            .and_then(|node| crate::rich_projection::wiki_images::asset(&node, document));
        match asset {
            Some((asset, _)) => {
                let reason = missing(crate::i18n::text("image.previewMissing"));
                spawn(async move {
                    match blocking(move || asset.load()).await {
                        Ok(Some(src)) => picture.set(Some(ImageSrc::from(src))),
                        _ => notice.set(reason),
                    }
                });
            }
            None => notice.set(missing(crate::i18n::text("image.previewMissing"))),
        }
    } else {
        match display.resolved.filter(|_| !display.remote) {
            Some(src) => picture.set(Some(ImageSrc::from(src))),
            None => notice.set(missing(&display.notice)),
        }
    }
    dynamic(move || {
        if let Some(reason) = notice.get() {
            return text(reason)
                .text_size(px(font_size("meta")))
                .text_color(|| color("muted-readable"))
                .into_element();
        }
        let Some(src) = picture.get() else {
            return view().into_element();
        };
        let failed = missing.clone();
        image(src)
            .object_fit(ResizeMode::Contain)
            .w(move || px(size.get().0))
            .aspect_ratio(move || size.get().0 / size.get().1)
            .max_w(relative(1.0))
            .rounded(px(6.0))
            .on_load(move |actual: &Size<DevicePixels>| {
                size.set(preview_size(actual.width.0 as f32, actual.height.0 as f32));
            })
            .on_error(move |error: &str| {
                let reason = crate::i18n::format("image.failed", &[("error", &error)]);
                notice.set(failed(&reason));
            })
            .into_element()
    })
    .into_element()
}

struct ImageNodeView {
    owner_id: Option<u64>,
    document: Option<PathBuf>,
}
impl NodeView for ImageNodeView {
    fn create(&self, cx: &NodeViewCx, node: &Node) -> AnyElement {
        if let Some(raw) = node
            .attrs()
            .get(crate::rich_projection::wiki_images::SPELLING)
            .and_then(serde_json::Value::as_str)
        {
            return wiki_picture(cx, node, raw, self.document.as_deref(), self.owner_id);
        }
        let attr = |name: &str| {
            node.attrs()
                .get(name)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
        };
        let display = plan(attr("src"), attr("alt"), self.document.as_deref());
        let requested = signal(!display.remote && display.resolved.is_some());
        let failed = signal(false);
        let generation = signal(0u64);
        let notice = signal(display.notice.clone());
        let size = signal((240.0, 160.0));
        let source = display.resolved.clone();
        let accessible = display.alt.clone();
        let selected = cx.selected();
        let declared = self
            .owner_id
            .and_then(|id| image_resize::width(id, cx.pos()?))
            .flatten()
            .map(|w| w as f32);
        let loaded = signal(false);
        let (shares_paragraph_card, standalone) = cx
            .pos()
            .and_then(|position| {
                let state = cx.session.state();
                let resolved = state.doc().resolve(position).ok()?;
                if resolved.index(resolved.depth) != 0 {
                    return None;
                }
                let parent = resolved.parent();
                Some((
                    RichEditorClasses::is_image_paragraph(parent),
                    RichEditorClasses::is_standalone_image_paragraph(parent),
                ))
            })
            .unwrap_or_default();
        let preview = signal(None::<f32>);
        let column = cx.inline_image_column_width();
        let thumbnail_only = move || {
            declared.is_none()
                && shares_paragraph_card
                && !selected.get()
                && notice.with(String::is_empty)
        };
        let address = if display.original.is_empty() {
            crate::i18n::text("image.noAddress")
        } else {
            &display.original
        };
        let caption = format!("{} · {address}", display.alt);
        let edit_label = crate::i18n::format("image.edit", &[("caption", &caption)]);
        let can_load = display.resolved.is_some();
        let get_pos = cx.get_pos();
        let session = cx.session.clone();
        let opening = Opening::of(self.owner_id);
        let load_label = if display.remote {
            crate::i18n::text("image.loadRemoteImage")
        } else {
            crate::i18n::text("image.retry")
        };
        view()
            .w(move || {
                let desired = if thumbnail_only() {
                    32.0
                } else {
                    preview
                        .get()
                        .or(declared)
                        .map_or(340.0, |w| (w + 28.).max(340.))
                };
                column.map_or(px(desired), |limit| px(desired).min(limit.get()))
            })
            .max_w(relative(1.0))
            .mb(px(if shares_paragraph_card || standalone {
                0.0
            } else {
                16.0
            }))
            .p(px(1.0))
            .gap(px(2.0))
            .rounded(px(9.0))
            .bg(move || {
                if thumbnail_only() {
                    rgba(0).into()
                } else {
                    color("paper-subtle")
                }
            })
            .border(border_width)
            .border_color(move || {
                if thumbnail_only() {
                    return rgba(0).into();
                }
                color(if selected.get() {
                    "active-paper-edge"
                } else {
                    "chrome-edge"
                })
            })
            .child(
                view()
                    .min_h(move || px(if thumbnail_only() { 28.0 } else { 42.0 }))
                    .min_w(px(0.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .px(move || px(if thumbnail_only() { 0.0 } else { 10.0 }))
                    .py(move || px(if thumbnail_only() { 0.0 } else { 6.0 }))
                    .rounded(px(7.0))
                    .focusable(true)
                    .role(AccessibilityRole::Button)
                    .label(edit_label)
                    .app_class(crate::origami::CONTROL_STATES)
                    .child(resize::frame(
                        cx,
                        self.owner_id,
                        size,
                        loaded,
                        declared.is_none(),
                        preview,
                        dynamic(move || {
                            if !requested.get() || failed.get() {
                                return None;
                            }
                            let src = source.clone()?;
                            let alt = accessible.clone();
                            let key = generation.get();
                            Some(
                                image(src)
                                    .key(format!("preview-{key}"))
                                    .object_fit(ResizeMode::Contain)
                                    .label(alt)
                                    .w(relative(1.0))
                                    .aspect_ratio(move || {
                                        if declared.is_some() || selected.get() {
                                            size.get().0 / size.get().1
                                        } else {
                                            1.0
                                        }
                                    })
                                    .max_w(relative(1.0))
                                    .flex_shrink_0()
                                    .rounded(px(6.0))
                                    .on_load(move |actual: &Size<DevicePixels>| {
                                        let (w, h) =
                                            (actual.width.0 as f32, actual.height.0 as f32);
                                        size.set(match declared {
                                            Some(width) if w > 0. && h > 0. => {
                                                (width, width * h / w)
                                            }
                                            _ => preview_size(w, h),
                                        });
                                        loaded.set(w > 0. && h > 0.);
                                        failed.set(false);
                                        notice.set(String::new());
                                    })
                                    .on_error(move |error: &str| {
                                        loaded.set(false);
                                        failed.set(true);
                                        notice.set(crate::i18n::format(
                                            "image.failed",
                                            &[("error", &error)],
                                        ));
                                    })
                                    .into_element(),
                            )
                        })
                        .into_element(),
                    ))
                    .child(when(
                        move || !thumbnail_only(),
                        move || {
                            text(caption.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Middle)
                                .text_size(px(font_size("label")))
                                .text_color(|| color("muted-readable"))
                        },
                    ))
                    .on_press(move |_: &()| {
                        let result = get_pos()
                            .ok_or_else(|| {
                                crate::i18n::text("image.imagePositionChangedSelectItItAgain")
                                    .to_owned()
                            })
                            .and_then(|pos| select_image(&session, pos));
                        match result {
                            Ok(()) => opening.press(),
                            Err(error) => notice.set(error),
                        }
                    }),
            )
            .child(when(
                move || notice.with(|message| !message.is_empty()),
                move || {
                    text(move || notice.get())
                        .px(px(10.0))
                        .pb(px(4.0))
                        .text_size(px(font_size("meta")))
                        .text_color(|| color("muted-readable"))
                },
            ))
            .child(when(
                move || can_load && (!requested.get() || failed.get()),
                move || {
                    center_action(nsh_base::button())
                        .self_start()
                        .mx(px(8.0))
                        .mb(px(4.0))
                        .child(text(load_label))
                        .on_press(move |_: &()| {
                            failed.set(false);
                            notice.set(crate::i18n::text("image.loadingImage").into());
                            generation.update(|v| *v += 1);
                            requested.set(true);
                        })
                },
            ))
            .into_element()
    }
}

fn embed_card(label: String, link: bool) -> impl IntoElement {
    view()
        .max_w(relative(1.))
        .min_w(px(0.))
        .rounded(px(8.))
        .p(px(8.))
        .app_class("border-dashed")
        .border(border_width)
        .border_color(move || color(if link { "chrome-edge" } else { "warning-fg" }))
        .bg(move || color(if link { "paper-subtle" } else { "apricot-soft" }))
        .child(
            text(label)
                .max_w(relative(1.))
                .text_size(px(font_size("label")))
                .text_color(move || color(if link { "foreground" } else { "warning-fg" })),
        )
}

fn wiki_picture(
    cx: &NodeViewCx,
    node: &Node,
    raw: &str,
    document: Option<&Path>,
    owner_id: Option<u64>,
) -> AnyElement {
    let spelling = raw.to_owned();
    let Some((picture, width)) = crate::rich_projection::wiki_images::asset(node, document) else {
        let name = node
            .attrs()
            .get("src")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let link = crate::rich_projection::wiki_images::picture_mime(Path::new(name)).is_none();
        let label = crate::i18n::format(
            if link {
                "image.linkEmbed"
            } else {
                "image.missingEmbed"
            },
            &[("name", &raw)],
        );
        let at = cx.get_pos();
        let session = cx.session.clone();
        return view()
            .max_w(relative(1.))
            .min_w(px(0.))
            .focusable(false)
            .role(if link {
                AccessibilityRole::Link
            } else {
                AccessibilityRole::Button
            })
            .label(label.clone())
            .child(embed_card(label, link))
            .on_press(move |_: &()| {
                let Some(pos) = at() else { return };
                if link {
                    if let Some(id) = owner_id {
                        let _ = crate::rich_owner::open_embed_link(id, pos, &spelling);
                    }
                } else {
                    let _ = select_image(&session, pos);
                }
            })
            .into_element();
    };
    let name = node
        .attrs()
        .get("src")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let failed = signal(false);
    let size = signal((width.unwrap_or(240.), 1.5));
    let loaded = signal(false);
    let get_pos = cx.get_pos();
    let session = cx.session.clone();
    let opening = Opening::of(owner_id);
    let select_label = crate::i18n::format("image.select", &[("name", &name)]);
    let missing_label = crate::i18n::format("image.missingEmbed", &[("name", &spelling)]);
    let notice = missing_label.clone();
    let payload = signal::<Option<Arc<str>>>(None);
    spawn(async move {
        if let Ok(Some(src)) = blocking(move || picture.load()).await {
            payload.set(Some(src));
        } else {
            failed.set(true);
        }
    });
    view()
        .max_w(relative(1.))
        .focusable(false)
        .role(AccessibilityRole::Button)
        .label(move || {
            if failed.get() {
                missing_label.clone()
            } else {
                select_label.clone()
            }
        })
        .on_press(move |_: &()| {
            if let Some(pos) = get_pos()
                && select_image(&session, pos).is_ok()
            {
                opening.press();
            }
        })
        .child(resize::frame(
            cx,
            owner_id,
            size,
            loaded,
            false,
            signal(None),
            dynamic(move || {
                if failed.get() {
                    return embed_card(notice.clone(), false).into_element();
                }
                let Some(uri) = payload.get() else {
                    return text(spelling.clone()).into_element();
                };
                image(nsh_core::element::ImageSrc::from(uri))
                    .object_fit(ResizeMode::Contain)
                    .label(name.clone())
                    .w(relative(1.0))
                    .max_w(relative(1.))
                    .aspect_ratio(move || size.get().1)
                    .on_load(move |actual: &Size<DevicePixels>| {
                        let (w, h) = (actual.width.0 as f32, actual.height.0 as f32);
                        if w > 0. && h > 0. {
                            size.set((width.unwrap_or(w), w / h));
                            loaded.set(true);
                        }
                    })
                    .on_error(move |_: &str| failed.set(true))
                    .into_element()
            })
            .into_element(),
        ))
        .into_element()
}

/// Call before mounting the RichEditor, using the document's actual file path.
/// Other application node views (for example literal source blocks) are kept.
pub fn install(session: &EditorSession, document_path: Option<PathBuf>) {
    let mut views = session.node_views();
    views.insert(
        "image",
        Arc::new(ImageNodeView {
            owner_id: image_resize::session_owner(session),
            document: document_path.clone(),
        }),
    );
    let schema = session.state().schema().clone();
    session.set_block_footer(Some(Arc::new(move |pictures| {
        previews(pictures, &schema, document_path.as_deref())
    })));
    session.set_node_views(views);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
    use nsh_base::editor::ExternalDocument;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    use nsh_base::rich_editor::view::NodeViews;

    fn run(f: impl FnOnce()) {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        f();
    }
    #[test]
    fn image_plan_preserves_original_address_and_never_auto_loads_remote() {
        let remote = plan("https://example.invalid/missing.png", "远程替代文本", None);
        assert!(remote.remote);
        assert_eq!(remote.alt, "远程替代文本");
        assert!(remote.notice.contains("尚未加载"));
        assert_eq!(remote.original, "https://example.invalid/missing.png");
        let share = plan("file://server/share/image.png", "网络图片", None);
        assert!(share.remote);
        assert!(share.notice.contains("尚未加载"));
        assert!(!plan("file:///D:/fixtures/image.png", "local", None).remote);
        assert!(!plan("file://localhost/D:/fixtures/image.png", "local", None).remote);
        let local = plan(
            "./images/my%20photo.png",
            "本地替代文本",
            Some(Path::new("D:/notes/article.md")),
        );
        assert!(!local.remote);
        assert_eq!(
            PathBuf::from(local.resolved.unwrap()),
            Path::new("D:/notes").join("./images/my photo.png")
        );
        assert_eq!(local.original, "./images/my%20photo.png");
        let unsaved = plan("./missing.png", "", None);
        assert!(unsaved.resolved.is_none());
        assert!(!unsaved.alt.is_empty());
        assert!(!unsaved.notice.is_empty());
    }
    #[test]
    fn missing_or_invalid_image_sizes_always_keep_nonzero_preview_and_caption() {
        for (w, h) in [
            (0.0, 0.0),
            (f32::NAN, 5.0),
            (-1.0, 20.0),
            (4000.0, 2000.0),
            (1.0, 1.0),
        ] {
            let size = preview_size(w, h);
            assert!(size.0 >= 16.0 && size.1 >= 16.0);
            assert!(size.0 <= 300.0 && size.1 <= 180.0);
        }
        let failed = plan("", "原始替代文本", None);
        assert_eq!(failed.alt, "原始替代文本");
        assert!(!failed.notice.is_empty());
    }
    #[test]
    fn installing_image_node_view_preserves_other_node_views_and_document() {
        struct Other;
        impl NodeView for Other {
            fn create(&self, _: &NodeViewCx, _: &Node) -> AnyElement {
                text("other").into_element()
            }
        }
        run(|| {
            let manager = crate::rich_projection::manager();
            let projection =
                Projection::parse(manager.schema(), "![alt](./photo.png)".into()).unwrap();
            let state = EditorState::create(
                EditorStateConfig::new(manager.schema().clone()).doc(projection.doc.clone()),
            )
            .unwrap();
            let session =
                EditorSession::new(state, NodeViews::new().with("codeBlock", Arc::new(Other)));
            let before = session.state().doc().clone();
            install(&session, Some(PathBuf::from("D:/notes/article.md")));
            assert!(session.node_views().get("image").is_some());
            assert!(session.node_views().get("codeBlock").is_some());
            assert_eq!(session.state().doc(), &before);
        });
    }
    #[test]
    fn selecting_image_uses_owner_selection_without_changing_source_or_history() {
        run(|| {
            let raw = "before\r\n\r\n![alt](./missing.png)\n";
            let source = NativeView::fixture(raw);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get());
            let before = source.inspect(|s, id| {
                let d = s.view(id).unwrap().doc;
                (
                    s.snapshot(d).unwrap().token,
                    s.history_depth(d).unwrap(),
                    s.dirty(d).unwrap(),
                )
            });
            let session = gate.session();
            let logical = source.snapshot().unwrap().rope.to_string();
            let p = Projection::parse(session.state().schema(), logical.clone()).unwrap();
            let pos = p.rich_position(logical.find("![alt]").unwrap()).unwrap();
            select_image(&session, pos).unwrap();
            assert!(gate.status.get().is_empty(), "{}", gate.status.get());
            assert_eq!(session.state().selection().from(), pos);
            assert_eq!(
                before,
                source.inspect(|s, id| {
                    let d = s.view(id).unwrap().doc;
                    (
                        s.snapshot(d).unwrap().token,
                        s.history_depth(d).unwrap(),
                        s.dirty(d).unwrap(),
                    )
                })
            );
            assert_eq!(
                source.inspect(|s, id| s.snapshot(s.view(id).unwrap().doc).unwrap().body.to_utf8()),
                raw.as_bytes()
            );
        });
    }
}
