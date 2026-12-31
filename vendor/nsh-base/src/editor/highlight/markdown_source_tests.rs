use super::{Highlighter, Rope, Syntax, Token};
use crate::editor::{buffer::Buffer, languages};
use nsh_core::{element::Tokens, prelude::AdaptiveColor};
use std::time::Duration;

fn source_highlighter() -> Highlighter {
    let (_, syntax) = languages::resolve_editor(Some("markdown"), Some("markdown"));
    assert!(matches!(syntax, Syntax::Windowed(_)));
    Highlighter::with(&syntax).unwrap()
}

fn highlight(highlighter: &mut Highlighter, source: &str) {
    let rope = Rope::from_str(source);
    let count = source.split('\n').count();
    let last = highlighter.set_window(0..count, count);
    while !highlighter.highlight(&rope, last, Duration::MAX).1 {}
}

fn token_at(highlighter: &Highlighter, row: usize, byte: usize) -> Option<Token> {
    highlighter
        .tokens(row)
        .unwrap()
        .iter()
        .find(|(range, _)| range.contains(&byte))
        .map(|(_, token)| *token)
}

fn is_heading(token: Option<Token>) -> bool {
    matches!(token, Some(Token::Heading(_)))
}

fn expect_atx(highlighter: &Highlighter, row: usize, line: &str) {
    let start = line.find('#').unwrap();
    let content = start + line[start..].find([' ', '\t']).unwrap() + 1;
    let level = (content - 1 - start) as u8;
    for byte in (start..content - 1).chain(content..line.len()) {
        assert_eq!(
            token_at(highlighter, row, byte),
            Some(Token::Heading(level)),
            "row {}, byte {byte}, {line:?}",
            row + 1,
        );
    }
}

#[test]
fn markdown_source_atx_highlights_h1_through_h6_in_their_block_context() {
    let mut source = String::from("# 文首标题\n");
    let mut headings = vec![0];
    for level in 1..=6 {
        source.push_str("一段不用插入空行的普通文字\n");
        headings.push(source.bytes().filter(|b| *b == b'\n').count());
        source.push_str(&format!(
            "{} 同级标题 {level}\n- 标题后的列表\n\n",
            "#".repeat(level)
        ));
    }
    source.push_str("- 列表正文\n");
    headings.push(source.bytes().filter(|b| *b == b'\n').count());
    source.push_str("#### QA_H4_AFTER_LIST\n\n");
    headings.push(source.bytes().filter(|b| *b == b'\n').count());
    source.push_str("   #### 三个前导空格的四级标题\n");
    headings.push(source.bytes().filter(|b| *b == b'\n').count());
    source.push_str("#### 空行以外的同级标题");

    let mut highlighter = source_highlighter();
    highlight(&mut highlighter, &source);
    let lines: Vec<_> = source.split('\n').collect();
    for row in headings {
        expect_atx(&highlighter, row, lines[row]);
    }
    for (row, line) in lines.iter().enumerate() {
        if line.starts_with("一段") || line.starts_with("- 标题后的列表") {
            assert!((0..line.len()).all(|byte| !is_heading(token_at(&highlighter, row, byte))));
        }
    }
}

#[test]
fn markdown_source_headers_comments_and_fences_keep_ownership() {
    let source = concat!(
        "---\ntitle: 文档\n# YAML 注释\n#### YAML 类标题\n---\n",
        "#### 可见标题\n\n",
        "<!--\n#### HTML 注释\n-->\n\n",
        "```\n#### 无语言围栏\n```\n\n",
        "####NoSpace **bold** *italic*\n",
    );
    let mut highlighter = source_highlighter();
    highlight(&mut highlighter, source);
    let mut bundled = Highlighter::new("md").unwrap();
    let (_, current) = bundled.highlight(&Rope::from_str(source), usize::MAX, Duration::MAX);
    assert!(current);
    for row in 0..5 {
        // This grammar represents file-start YAML as Markdown. Preserve what
        // it already colors rather than parsing YAML separately.
        let spans = |tokens: Option<&[(std::ops::Range<usize>, Token)]>| {
            let mut spans: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
            for (at, token) in tokens.unwrap() {
                let heading = matches!(token, Token::Keyword | Token::Heading(_));
                match spans.last_mut() {
                    Some((last, same)) if last.end == at.start && *same == heading => {
                        last.end = at.end;
                    }
                    _ => spans.push((at.clone(), heading)),
                }
            }
            spans
        };
        assert_eq!(
            spans(highlighter.tokens(row)),
            spans(bundled.tokens(row)),
            "YAML row {row}"
        );
    }
    for (row, line) in source.split('\n').enumerate() {
        if matches!(row, 8 | 12) {
            assert!((0..line.len()).all(|byte| !is_heading(token_at(&highlighter, row, byte))));
        }
    }
    expect_atx(&highlighter, 5, "#### 可见标题");
    let line = "####NoSpace **bold** *italic*";
    assert_eq!(token_at(&highlighter, 15, 0), None);
    assert_eq!(
        token_at(&highlighter, 15, line.find("bold").unwrap()),
        Some(Token::Bold)
    );
    assert_eq!(
        token_at(&highlighter, 15, line.find("italic").unwrap()),
        Some(Token::Italic)
    );
}

#[test]
fn markdown_source_bom_crlf_and_empty_atx_keep_byte_boundaries() {
    let authored = "\u{feff}# 第一行\r\n##\r\n###\t有制表符\r\n";
    let buffer = Buffer::new(authored);
    let source = "\u{feff}# 第一行\n##\n###\t有制表符\n";
    assert_eq!(buffer.text(), source);
    let mut highlighter = source_highlighter();
    highlight(&mut highlighter, &buffer.text());
    assert_eq!(token_at(&highlighter, 0, 0), None);
    expect_atx(&highlighter, 0, "\u{feff}# 第一行");
    assert_eq!(
        highlighter.tokens(1),
        Some(&[(0..2, Token::Heading(2))][..])
    );
    expect_atx(&highlighter, 2, "###\t有制表符");
    assert_eq!(buffer.text(), source);
    assert_eq!(authored.as_bytes(), b"\xef\xbb\xbf# \xe7\xac\xac\xe4\xb8\x80\xe8\xa1\x8c\r\n##\r\n###\t\xe6\x9c\x89\xe5\x88\xb6\xe8\xa1\xa8\xe7\xac\xa6\r\n");
}

#[test]
fn markdown_source_non_headings_keep_plain_text_and_setext_underline_keeps_its_token() {
    let source = concat!(
        "Setext 标题\n===\n\n",
        "####无空格\n",
        "####\u{a0}非断行空格\n",
        "####### 七个标记\n",
        "正文里的 #### 标记\n\n",
        "```markdown\n#### 围栏字面内容\n```\n\n",
        "~~~\n#### 波浪围栏字面内容\n~~~\n\n",
        "    #### 缩进代码\n\n",
        "#### 栅栏后的标题\n",
    );
    let mut highlighter = source_highlighter();
    highlight(&mut highlighter, source);
    assert_eq!(token_at(&highlighter, 1, 0), Some(Token::Heading(1)));
    for (row, line) in source.split('\n').enumerate() {
        if (3..7).contains(&row) || matches!(row, 9 | 13 | 16) {
            assert!(
                (0..line.len()).all(|byte| !is_heading(token_at(&highlighter, row, byte))),
                "row {} must not carry the Markdown heading color: {line}",
                row + 1
            );
        }
    }
    let row = source
        .split('\n')
        .position(|line| line == "#### 栅栏后的标题")
        .unwrap();
    expect_atx(&highlighter, row, "#### 栅栏后的标题");
}

#[test]
fn markdown_source_incremental_markers_and_theme_use_existing_semantic_color() {
    let mut highlighter = source_highlighter();
    let separated = "一段正文\n\n#### 中英文 heading";
    highlight(&mut highlighter, separated);
    expect_atx(&highlighter, 2, "#### 中英文 heading");

    let contiguous = "一段正文\n#### 中英文 heading";
    highlighter.edited_lines(1, 2, 1);
    highlight(&mut highlighter, contiguous);
    expect_atx(&highlighter, 1, "#### 中英文 heading");

    highlighter.edited_lines(1, 1, 1);
    highlight(&mut highlighter, "一段正文\n####中英文 heading");
    assert_eq!(token_at(&highlighter, 1, 0), None);
    assert_eq!(token_at(&highlighter, 1, 5), None);

    highlighter.edited_lines(1, 1, 1);
    highlight(&mut highlighter, contiguous);
    let token = token_at(&highlighter, 1, 5).unwrap();
    assert_eq!(token, Token::Heading(4));
    let mut theme = Tokens::default();
    // A theme without heading colors keeps the one of keywords.
    for (name, color) in [
        (
            "editor-syntax-keyword",
            AdaptiveColor::rgb(0x4b397c, 0xc4a7ff),
        ),
        (
            "editor-syntax-heading-4",
            AdaptiveColor::rgb(0x26534c, 0x83d6c2),
        ),
    ] {
        theme.set_color(name, color);
        assert_eq!(token.editor_color(&theme), Some(color));
    }
    assert_eq!(token_at(&highlighter, 1, 5), Some(token));
}

fn context_probe(source: &str, row: usize) -> Highlighter {
    let rope = Rope::from_str(source);
    let mut bundled = Highlighter::new("md").unwrap();
    assert!(bundled.highlight(&rope, usize::MAX, Duration::MAX).1);
    let mut edited = source_highlighter();
    highlight(&mut edited, source);
    eprintln!(
        "row {} {:?}: shipped {:?}; source {:?}",
        row + 1,
        source.split('\n').nth(row).unwrap(),
        bundled.tokens(row),
        edited.tokens(row),
    );
    edited
}

fn markdown_block_names(source: &str) -> Vec<&'static str> {
    use markdown::mdast::Node;
    markdown::to_mdast(source, &markdown::ParseOptions::gfm())
        .unwrap()
        .children()
        .unwrap()
        .iter()
        .map(|block| match block {
            Node::Heading(_) => "heading",
            Node::Html(_) => "html",
            Node::Paragraph(_) => "paragraph",
            Node::Table(_) => "table",
            Node::Code(_) => "code",
            _ => "other",
        })
        .collect()
}

#[test]
fn markdown_source_context_probe_atx_interrupts_a_gfm_table() {
    let source = "| a |\n| --- |\n| #### in table |\n   #### Valid\n\n#### After blank\n";
    assert_eq!(
        markdown_block_names(source),
        ["table", "heading", "heading"]
    );
    let highlighted = context_probe(source, 3);
    expect_atx(&highlighted, 3, "   #### Valid");
    assert!(!is_heading(token_at(&highlighted, 2, 2)));
    expect_atx(&highlighted, 5, "#### After blank");
}

#[test]
fn markdown_source_context_probe_preserves_only_current_heading_emphasis() {
    let source = "*Open\n#### Title\nClose*\n\n#### Plain **bold** *italic*\n";
    assert_eq!(
        markdown_block_names(source),
        ["paragraph", "heading", "paragraph", "heading"],
    );
    let highlighted = context_probe(source, 1);
    expect_atx(&highlighted, 1, "#### Title");
    let line = "#### Plain **bold** *italic*";
    assert_eq!(
        token_at(&highlighted, 4, line.find("Plain").unwrap()),
        Some(Token::Heading(4))
    );
    assert_eq!(
        token_at(&highlighted, 4, line.find("bold").unwrap()),
        Some(Token::Bold)
    );
    assert_eq!(
        token_at(&highlighted, 4, line.find("italic").unwrap()),
        Some(Token::Italic)
    );
}

#[test]
fn markdown_source_context_probe_respects_html_and_fenced_regions() {
    let source = concat!(
        "<div>\n#### literal\n</div>\n\n#### real\n\n",
        "~~~\n#### fenced\n~~~\n\n#### after fence\n",
    );
    assert_eq!(
        markdown_block_names(source),
        ["html", "heading", "code", "heading"],
    );
    let highlighted = context_probe(source, 1);
    for row in [1, 7] {
        let line = source.split('\n').nth(row).unwrap();
        for offset in 0..line.len() {
            assert!(
                !is_heading(token_at(&highlighted, row, offset)),
                "literal row {}, offset {offset}, {line}",
                row + 1,
            );
        }
    }
    expect_atx(&highlighted, 4, "#### real");
    expect_atx(&highlighted, 10, "#### after fence");
}

#[test]
fn markdown_source_context_probe_keeps_existing_guesses_until_exact_fence_context() {
    use super::{EditorHighlighter, EditorText, EditorTokens, windowed::WindowedSyntect};

    let source = concat!(
        "```\ninside\n#### Guessed\n   #### Indented\n####NoSpace\n```\n",
        "#### Outside\n",
    );
    let mut parser = WindowedSyntect::new("md").unwrap();
    let text = EditorText::new(Rope::from_str(source));
    for row in 2..5 {
        let offset = source.split_inclusive('\n').take(row).map(str::len).sum();
        let mut guessed = EditorTokens::default();
        assert!(parser.guess(&text, row, offset, row, &mut guessed));
        let [(at, tokens)] = guessed.lines.as_slice() else {
            panic!("guess one row");
        };
        assert_eq!(*at, row);
        if row < 4 {
            let baseline_text = source.split('\n').nth(row).unwrap();
            let mut bundled = Highlighter::new("md").unwrap();
            assert!(
                bundled
                    .highlight(&Rope::from_str(baseline_text), usize::MAX, Duration::MAX)
                    .1
            );
            let bundled: Vec<_> = bundled
                .tokens(0)
                .unwrap()
                .iter()
                .map(|(at, kind)| match kind {
                    Token::Keyword | Token::Heading(_) => (at.clone(), Token::Heading(4)),
                    kind => (at.clone(), *kind),
                })
                .collect();
            assert_eq!(tokens[..], bundled, "row {row}");
        } else {
            assert!(tokens.iter().all(|(_, kind)| !is_heading(Some(*kind))));
        }
    }

    parser.set_window(&[0..7]);
    let mut exact = EditorTokens::default();
    while !parser.highlight(&text, 6, Duration::MAX, &mut exact) {}
    assert_eq!(exact.lines.len(), 7);
    for (row, tokens) in &exact.lines {
        let has_heading = tokens.iter().any(|(_, kind)| is_heading(Some(*kind)));
        assert_eq!(has_heading, *row == 6, "exact row {row}");
    }
}
