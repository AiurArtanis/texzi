//! Decorations belong to a single live revision. They never create links,
//! navigate to other files, or change the editor document or its history.
use nsh_base::rich_editor::state::{
    Decoration, DecorationSet, EditorState, Plugin, PluginKey, PluginSpec,
};
use std::sync::{Arc, Mutex};

struct Tags {
    owner: u64,
    last: Mutex<Option<((u64, u64), DecorationSet)>>,
}

pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(Tags {
        owner,
        last: Mutex::default(),
    })
}

impl PluginSpec for Tags {
    fn key(&self) -> PluginKey {
        PluginKey::new("texzi.tags")
    }

    fn decorations(&self, state: &EditorState) -> Option<DecorationSet> {
        let owner = super::owner(self.owner)?;
        if !owner.session.state().doc().ptr_eq(state.doc()) {
            return None;
        }
        // A retained session can still request decorations while its reactive
        // scope is being torn down. Don't serve a cached set after disposal.
        let revision = nsh_core::element::untracked(|| {
            Some((owner.revision.try_get()?, owner.display.try_get()?))
        })?;
        let mut last = self.last.lock().ok()?;
        if let Some((saved, set)) = last.as_ref()
            && *saved == revision
        {
            return Some(set.clone());
        }
        let projection = owner.projection.try_borrow().ok()?;
        let spans = projection
            .tags()
            .into_iter()
            .map(|tag| {
                Decoration::inline(
                    tag.start,
                    tag.end,
                    [
                        (
                            "class".into(),
                            serde_json::json!("text-(--iris) font-semibold"),
                        ),
                        ("data-texzi-tag".into(), true.into()),
                    ]
                    .into_iter()
                    .collect(),
                )
            })
            .collect();
        let set = DecorationSet::create(state.doc(), spans);
        *last = Some((revision, set.clone()));
        Some(set)
    }
}
