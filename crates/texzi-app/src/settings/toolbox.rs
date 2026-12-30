//! Per-user toolbox data: the pinned commands and the local text snippets.
use super::*;

const PINS: &str = "toolboxPinned";
const SNIPPETS: &str = "textSnippets";
pub(crate) const MAX_SNIPPETS: usize = 100;
pub(crate) const MAX_SNIPPET_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Snippet {
    pub(crate) name: String,
    pub(crate) body: String,
}

/// Unknown ids are ignored, so an older version can share the file.
fn read_pins(data: &Value) -> Vec<&'static str> {
    let Some(saved) = data[PINS].as_array() else {
        return crate::toolbox_catalog::DEFAULT_PINS.to_vec();
    };
    let mut pins = Vec::new();
    for id in saved.iter().filter_map(Value::as_str) {
        if let Some(tool) = crate::toolbox_catalog::tool_by_id(id)
            && !pins.contains(&tool.id)
        {
            pins.push(tool.id);
        }
    }
    pins
}

fn read_snippets(data: &Value) -> Vec<Snippet> {
    serde_json::from_value(data[SNIPPETS].clone()).unwrap_or_default()
}

impl Settings {
    pub(crate) fn toolbox_pins(&self) -> Vec<&'static str> {
        self.data.with(read_pins)
    }

    /// Edits the list on disk, which another window may have changed.
    pub(crate) fn edit_toolbox_pins(&self, edit: impl FnOnce(&mut Vec<&'static str>)) -> bool {
        self.commit(|data| {
            let mut pins = read_pins(data);
            edit(&mut pins);
            data[PINS] = json!(pins);
            Ok(())
        })
    }

    pub(crate) fn snippets(&self) -> Vec<Snippet> {
        self.data.with(read_snippets)
    }

    /// Saving under an existing name replaces that snippet.
    pub(crate) fn save_snippet(&self, snippet: Snippet) -> bool {
        self.commit(|data| {
            let mut all = read_snippets(data);
            if let Some(other) = all.iter_mut().find(|other| other.name == snippet.name) {
                *other = snippet;
            } else if all.len() < MAX_SNIPPETS {
                all.push(snippet);
            } else {
                return Err(io::Error::other(crate::i18n::text("tool.snippetLimit")));
            }
            data[SNIPPETS] = json!(all);
            Ok(())
        })
    }

    pub(crate) fn delete_snippet(&self, name: &str) -> bool {
        self.commit(|data| {
            let mut all = read_snippets(data);
            all.retain(|snippet| snippet.name != name);
            data[SNIPPETS] = json!(all);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_and_snippets_survive_a_restart_and_merge_with_another_window() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-toolbox-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let first = Settings::update_fixture(path.clone());
        let second = Settings::update_fixture(path.clone());
        assert_eq!(
            first.toolbox_pins(),
            crate::toolbox_catalog::DEFAULT_PINS.to_vec()
        );
        assert!(first.edit_toolbox_pins(|pins| pins.truncate(1)));
        assert!(second.edit_toolbox_pins(|pins| pins.push("texzi.text.upper")));
        let expected = ["texzi.edit.moveLineDown", "texzi.text.upper"];
        assert_eq!(second.toolbox_pins(), expected);
        let snippet = |body: &str| Snippet {
            name: "签名".into(),
            body: body.into(),
        };
        assert!(first.save_snippet(snippet("一\n二")));
        assert!(second.save_snippet(snippet("三")));
        let reopened = Settings::update_fixture(path);
        assert_eq!(reopened.toolbox_pins(), expected);
        assert_eq!(reopened.snippets(), [snippet("三")]);
        assert!(reopened.delete_snippet("签名"));
        assert!(reopened.snippets().is_empty());
        assert_eq!(
            read_pins(&json!({"toolboxPinned": ["gone", "texzi.text.upper", "texzi.text.upper"]})),
            ["texzi.text.upper"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
