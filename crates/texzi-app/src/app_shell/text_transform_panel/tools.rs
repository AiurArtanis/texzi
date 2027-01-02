//! Parameters of the toolbox commands that go through the preview panel.
use super::*;
use crate::settings::toolbox::{MAX_SNIPPET_BYTES, Snippet};
use crate::text_transforms::{Compose, Extract, Filter, Normal, Number, SortItems};

pub(super) const REFLOW: &str = "texzi.text.reflow";
pub(super) const SNIPPETS: &str = "texzi.text.snippets";
const NAME: &str = "name";
const BODY: &str = "body";

#[derive(Clone, Copy)]
enum Control {
    Text(&'static str),
    Flag(bool),
    /// Label keys. The value is the index, and the first one is the default.
    Choice(&'static [&'static str]),
}
use Control::{Choice, Flag, Text};

type Field = (&'static str, &'static str, Control);
pub(super) type Values = BTreeMap<&'static str, String>;

const SEPARATOR: &str = "separator";

fn fields(id: &str) -> &'static [Field] {
    match id {
        "texzi.edit.joinLines" => &[(SEPARATOR, "tool.joinWith", Text(" "))],
        "texzi.text.joinWith" => &[
            (SEPARATOR, "tool.separator", Text(", ")),
            ("trim", "tool.trimItems", Flag(true)),
        ],
        "texzi.text.splitLines" => &[
            (SEPARATOR, "tool.separator", Text(",")),
            ("trim", "tool.trimItems", Flag(true)),
        ],
        REFLOW => &[("width", "tool.width", Text("80"))],
        "texzi.text.sortItems" => &[
            (SEPARATOR, "tool.separator", Text(",")),
            ("dedupe", "tool.dedupe", Flag(true)),
            ("descending", "transform.descending", Flag(false)),
            ("ignoreCase", "transform.ignoreCase", Flag(false)),
        ],
        "texzi.text.filterLines" => &[
            ("mode", "tool.matching", Choice(&["tool.keep", "tool.drop"])),
            ("pattern", "tool.find", Text("")),
            ("regex", "tool.regex", Flag(false)),
            ("case", "transform.case", Flag(false)),
        ],
        "texzi.text.trimChars" => &[
            ("chars", "tool.trimChars", Text("")),
            ("start", "tool.lineStart", Flag(true)),
            ("end", "tool.lineEnd", Flag(true)),
        ],
        "texzi.text.width" => &[(
            "to",
            "tool.convert",
            Choice(&["tool.toHalf", "tool.toFull"]),
        )],
        "texzi.text.punct" => &[(
            "to",
            "tool.convert",
            Choice(&["tool.toChinese", "tool.toLatin"]),
        )],
        "texzi.text.unicode" => &[(
            "form",
            "tool.form",
            Choice(&["tool.nfc", "tool.nfd", "tool.nfkc", "tool.nfkd"]),
        )],
        "texzi.text.tabs" => &[
            (
                "to",
                "tool.convert",
                Choice(&["tool.toSpaces", "tool.toTabs"]),
            ),
            ("width", "tool.width", Text("4")),
        ],
        "texzi.text.affix" => &[
            ("prefix", "tool.beforeLine", Text("- ")),
            ("suffix", "tool.afterLine", Text("")),
            ("skip", "tool.skipBlank", Flag(true)),
            ("remove", "tool.remove", Flag(false)),
        ],
        "texzi.text.number" => &[
            ("start", "tool.start", Text("1")),
            ("step", "tool.step", Text("1")),
            ("digits", "tool.digits", Text("2")),
            (SEPARATOR, "tool.afterNumber", Text(". ")),
            ("skip", "tool.skipBlank", Flag(true)),
            ("strip", "tool.stripNumber", Flag(true)),
        ],
        "texzi.text.wrap" => &[
            ("before", "tool.before", Text("「")),
            ("after", "tool.after", Text("」")),
        ],
        "texzi.text.columnInsert" => &[
            ("column", "tool.column", Text("1")),
            ("text", "tool.insert", Text("")),
            ("replace", "tool.replaceCount", Text("0")),
            ("pad", "tool.pad", Flag(false)),
        ],
        "texzi.text.regexExtract" => &[
            ("pattern", "transform.pattern", Text("")),
            ("output", "tool.output", Text("$1")),
            ("case", "transform.case", Flag(false)),
        ],
        _ => &[],
    }
}

/// Starting form of a toolbox command, or `None` when it has no preview.
pub(super) fn preset(id: &'static str) -> Option<Form> {
    let mut form = Form::default();
    match id {
        "texzi.text.sortAsc" => {}
        "texzi.text.sortDesc" => form.sort.descending = true,
        "texzi.text.sortNatural" => form.sort.natural = true,
        "texzi.text.sortIgnoreCase" => form.sort.ignore_case = true,
        "texzi.text.dedupe" => form.kind = Kind::Deduplicate,
        "texzi.text.removeBlank" => {
            form.kind = Kind::Whitespace;
            form.whitespace = WhitespaceOperation::RemoveBlankLines;
        }
        "texzi.text.collapseBlank" => {
            form.kind = Kind::Whitespace;
            form.whitespace = WhitespaceOperation::CollapseBlankLines;
        }
        "texzi.text.trimEnd" => form.kind = Kind::Whitespace,
        "texzi.text.regexReplace" => form.kind = Kind::Regex,
        "texzi.text.minifyJson" => form.kind = Kind::Format(Format::Json(false)),
        "texzi.text.reverse" | SNIPPETS => form.kind = Kind::Tool(id),
        _ => {
            if fields(id).is_empty() {
                return None;
            }
            form.kind = Kind::Tool(id);
        }
    }
    for &(key, _, control) in fields(id) {
        let value = match control {
            Text(value) => value.to_owned(),
            Flag(on) => flag(on),
            Choice(_) => "0".to_owned(),
        };
        form.values.insert(key, value);
    }
    Some(form)
}

fn flag(on: bool) -> String {
    if on { "1" } else { "" }.to_owned()
}

/// A single-line field can still name a tab or a line break.
fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => result.push('\t'),
            Some('n') => result.push('\n'),
            Some('\\') => result.push('\\'),
            Some(other) => result.extend(['\\', other]),
            None => result.push('\\'),
        }
    }
    result
}

pub(super) fn operation(id: &str, values: &Values) -> Result<Operation, String> {
    let raw = |key: &str| values.get(key).cloned().unwrap_or_default();
    let text = |key: &str| unescape(&raw(key));
    let on = |key: &str| !raw(key).is_empty();
    let second = |key: &str| raw(key) == "1";
    let number = |key: &str, range: std::ops::RangeInclusive<i64>| -> Result<i64, String> {
        raw(key)
            .trim()
            .parse()
            .ok()
            .filter(|value| range.contains(value))
            .ok_or_else(|| {
                let label = fields(id)
                    .iter()
                    .find(|(name, ..)| *name == key)
                    .map_or("", |(_, label, _)| crate::i18n::text(label));
                crate::i18n::format(
                    "tool.number",
                    &[
                        ("label", &label),
                        ("min", range.start()),
                        ("max", range.end()),
                    ],
                )
            })
    };
    let compose = match id {
        "texzi.edit.joinLines" => Compose::Join {
            separator: text(SEPARATOR),
            trim: true,
        },
        "texzi.text.joinWith" => Compose::Join {
            separator: text(SEPARATOR),
            trim: on("trim"),
        },
        "texzi.text.splitLines" => Compose::Split {
            separator: text(SEPARATOR),
            trim: on("trim"),
        },
        REFLOW => Compose::Reflow {
            width: number("width", 8..=1000)? as usize,
        },
        "texzi.text.reverse" => Compose::Reverse,
        "texzi.text.sortItems" => Compose::SortItems(SortItems {
            separator: text(SEPARATOR),
            descending: on("descending"),
            ignore_case: on("ignoreCase"),
            dedupe: on("dedupe"),
        }),
        "texzi.text.filterLines" => Compose::Filter(Filter {
            // Escapes belong to the regular expression when it is one.
            pattern: if on("regex") {
                raw("pattern")
            } else {
                text("pattern")
            },
            regex: on("regex"),
            case_sensitive: on("case"),
            drop: second("mode"),
        }),
        "texzi.text.trimChars" => Compose::TrimChars {
            chars: text("chars"),
            start: on("start"),
            end: on("end"),
        },
        "texzi.text.width" => Compose::Width {
            to_half: !second("to"),
        },
        "texzi.text.punct" => Compose::Punctuation {
            to_chinese: !second("to"),
        },
        "texzi.text.unicode" => Compose::Unicode(match raw("form").as_str() {
            "1" => Normal::Nfd,
            "2" => Normal::Nfkc,
            "3" => Normal::Nfkd,
            _ => Normal::Nfc,
        }),
        "texzi.text.tabs" => Compose::Tabs {
            to_spaces: !second("to"),
            width: number("width", 1..=16)? as usize,
        },
        "texzi.text.affix" => Compose::Affix {
            prefix: text("prefix"),
            suffix: text("suffix"),
            remove: on("remove"),
            skip_blank: on("skip"),
        },
        "texzi.text.number" => Compose::Number(Number {
            start: number("start", -1_000_000_000..=1_000_000_000)?,
            step: number("step", -1_000_000..=1_000_000)?,
            digits: number("digits", 0..=9)? as usize,
            separator: text(SEPARATOR),
            skip_blank: on("skip"),
            strip: on("strip"),
        }),
        "texzi.text.wrap" => Compose::Wrap {
            before: text("before"),
            after: text("after"),
        },
        "texzi.text.columnInsert" => Compose::Column {
            column: number("column", 1..=100_000)? as usize,
            replace: number("replace", 0..=100_000)? as usize,
            text: text("text"),
            pad: on("pad"),
        },
        "texzi.text.regexExtract" => Compose::Extract(Extract {
            pattern: raw("pattern"),
            template: raw("output"),
            case_sensitive: on("case"),
        }),
        SNIPPETS => {
            let body = raw(BODY);
            if body.is_empty() {
                return Err(crate::i18n::text("tool.emptySnippet").into());
            }
            Compose::Insert(body.replace("${date}", &crate::local_time::date()))
        }
        _ => unreachable!("previewed toolbox command"),
    };
    Ok(Operation::Compose(compose))
}

pub(super) fn controls(shell: &Rc<Shell>, target: &Rc<Target>, id: &'static str) -> View {
    if id == SNIPPETS {
        return snippets(shell, target);
    }
    let mut flags = option_row();
    let mut has_flags = false;
    let mut rows = view().gap(px(5.0));
    for &(key, label, control) in fields(id) {
        let label = crate::i18n::text(label);
        match control {
            Text(_) => rows = rows.child(value_field(shell, target, label, key, false)),
            Flag(_) => {
                has_flags = true;
                flags = flags.child(option(
                    shell,
                    target,
                    label,
                    move |form| !form.values[key].is_empty(),
                    move |form| {
                        let on = form.values[key].is_empty();
                        form.values.insert(key, flag(on));
                    },
                ));
            }
            Choice(choices) => {
                let options = choices.iter().enumerate().map(|(index, choice)| {
                    option(
                        shell,
                        target,
                        crate::i18n::text(choice),
                        move |form| form.values[key].parse() == Ok(index),
                        move |form| {
                            form.values.insert(key, index.to_string());
                        },
                    )
                });
                rows = rows.child(
                    option_row()
                        .role(AccessibilityRole::Group)
                        .label(label)
                        .children(options),
                );
            }
        }
    }
    rows.child(has_flags.then_some(flags))
}

fn value_field(
    shell: &Rc<Shell>,
    target: &Rc<Target>,
    label: &'static str,
    key: &'static str,
    multiline: bool,
) -> View {
    field(
        shell,
        target,
        label,
        label,
        multiline,
        move |form| form.values.get(key).cloned().unwrap_or_default(),
        move |form, value| {
            form.values.insert(key, value.into());
        },
    )
}

fn snippets(shell: &Rc<Shell>, target: &Rc<Target>) -> View {
    let form = shell.text_transform.form;
    let value = move |key| form.with(|form| form.values.get(key).cloned().unwrap_or_default());
    let (list_shell, list_target) = (shell.clone(), target.clone());
    let save = {
        let shell = shell.clone();
        button(crate::i18n::text("tool.saveSnippet"))
            .disabled(move || value(NAME).trim().is_empty() || value(BODY).is_empty())
            .on_press(move |_: &()| {
                let state = &shell.text_transform;
                let body = value(BODY);
                if body.len() > MAX_SNIPPET_BYTES {
                    state
                        .error
                        .set(Some(crate::i18n::text("tool.snippetSize").into()));
                    return;
                }
                let name = value(NAME).trim().to_owned();
                let saved = shell.settings.save_snippet(Snippet { name, body });
                state.error.set(if saved {
                    None
                } else {
                    shell.settings.error.get_untracked()
                });
            })
    };
    let remove = {
        let shell = shell.clone();
        let saved = shell.settings.clone();
        button(crate::i18n::text("tool.deleteSnippet"))
            .disabled(move || {
                let name = value(NAME);
                !saved.snippets().iter().any(|snippet| snippet.name == name)
            })
            .on_press(move |_: &()| {
                if !shell.settings.delete_snippet(&value(NAME)) {
                    shell
                        .text_transform
                        .error
                        .set(shell.settings.error.get_untracked());
                }
            })
    };
    view()
        .gap(px(5.0))
        .child(dynamic(move || {
            let saved = list_shell.settings.snippets();
            if saved.is_empty() {
                return text(crate::i18n::text("tool.noSnippets"))
                    .text_size(px(11.0))
                    .text_color(|| color("ink-2"))
                    .into_element();
            }
            option_row()
                .children(saved.into_iter().map(|snippet| {
                    let (shell, target) = (list_shell.clone(), list_target.clone());
                    let name = snippet.name.clone();
                    center_action(nsh_base::button())
                        .h(px(27.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .app_class(CONTROL_STATES)
                        .selected(move || value(NAME) == name)
                        .child(
                            text(snippet.name.clone())
                                .number_of_lines(1)
                                .text_size(px(11.0)),
                        )
                        .on_press(move |_: &()| {
                            update_form(&shell, &target, |form| {
                                form.values.insert(NAME, snippet.name.clone());
                                form.values.insert(BODY, snippet.body.clone());
                            })
                        })
                }))
                .into_element()
        }))
        .child(value_field(
            shell,
            target,
            crate::i18n::text("tool.snippetName"),
            NAME,
            false,
        ))
        .child(value_field(
            shell,
            target,
            crate::i18n::text("tool.snippetBody"),
            BODY,
            true,
        ))
        .child(option_row().child(save).child(remove))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbox_catalog::{Group, TOOLS};

    #[test]
    fn every_preset_builds_its_operation_and_bad_numbers_name_the_field() {
        let mut previewed = 0;
        for tool in TOOLS {
            let Some(form) = preset(tool.id) else {
                assert!(
                    !matches!(tool.group, Group::Clean),
                    "{} has no preview",
                    tool.id
                );
                continue;
            };
            previewed += 1;
            assert_eq!(form.operation().is_ok(), tool.id != SNIPPETS, "{}", tool.id);
        }
        assert_eq!(previewed, 28);

        let mut form = preset("texzi.text.number").unwrap();
        form.values.insert("step", "x".into());
        assert!(form.operation().unwrap_err().contains("步长"));
        assert_eq!(unescape(r"\t|\n\\n\x\"), "\t|\n\\n\\x\\");
    }
}
