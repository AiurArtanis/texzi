//! Blocks behind and inside lists and quotes, as CommonMark reads them. Each
//! case is one that the published parser reads differently or cannot read
//! (see `vendor/markdown/TEXZI-PATCH.md`). The display of every other view and
//! the bytes that an edit writes depend on these structures.
use markdown::{ParseOptions, mdast::Node};

fn options() -> [ParseOptions; 2] {
    let mut editor = ParseOptions::gfm();
    editor.constructs.math_flow = true;
    editor.constructs.math_text = true;
    editor.empty_child_marker = true;
    [ParseOptions::gfm(), editor]
}

/// The blocks with their source, such as `ul(li(p"a"))`.
fn blocks(node: &Node, source: &str) -> String {
    let span = node.position().unwrap();
    let text = || format!("{:?}", &source[span.start.offset..span.end.offset]);
    let inner = || {
        let children = node.children().unwrap().iter();
        let children: Vec<_> = children.map(|child| blocks(child, source)).collect();
        children.join(" ")
    };
    match node {
        Node::Root(_) => inner(),
        Node::List(list) if list.ordered => format!("ol{}({})", list.start.unwrap(), inner()),
        Node::List(_) => format!("ul({})", inner()),
        Node::ListItem(_) => format!("li({})", inner()),
        Node::Blockquote(_) => format!("q({})", inner()),
        Node::Heading(heading) => format!("h{}{}", heading.depth, text()),
        Node::Paragraph(_) => format!("p{}", text()),
        Node::Table(table) => format!("table{}", table.children.len()),
        Node::Code(code) => format!("code{:?}", code.value),
        Node::Math(_) => format!("math{}", text()),
        Node::Html(_) => format!("html{}", text()),
        Node::ThematicBreak(_) => "hr".into(),
        Node::Definition(_) => "def".into(),
        other => panic!("{other:?}"),
    }
}

fn check(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        for options in options() {
            if source.contains('$') && !options.constructs.math_flow {
                continue;
            }
            let tree = markdown::to_mdast(source, &options).unwrap();
            assert_eq!(blocks(&tree, source), *expected, "{source:?}");
        }
    }
}

#[test]
fn an_item_behind_an_unclosed_fence_is_read() {
    check(&[
        ("- ```\n1.", "ul(li(code\"\")) ol1(li())"),
        ("- ```\n1. x", "ul(li(code\"\")) ol1(li(p\"x\"))"),
        ("2. ```\n- x", "ol2(li(code\"\")) ul(li(p\"x\"))"),
        ("- <!--\n4. x", "ul(li(html\"<!--\\n\")) ol4(li(p\"x\"))"),
        ("- $$\n4. x", "ul(li(math\"$$\\n\")) ol4(li(p\"x\"))"),
        // One list, not a list in a list.
        ("- ```\n- x", "ul(li(code\"\") li(p\"x\"))"),
        (
            "- ```\n- ```\n- x",
            "ul(li(code\"\") li(code\"\") li(p\"x\"))",
        ),
    ]);
}

#[test]
fn two_headings_with_underlines_follow_each_other() {
    check(&[
        ("a\n=\n--\nb\n-", "h1\"a\\n=\" h2\"--\\nb\\n-\""),
        ("a\n=\n--\nb", "h1\"a\\n=\" p\"--\\nb\""),
    ]);
}

#[test]
fn dashes_that_underline_nothing_are_a_rule() {
    check(&[
        ("a\n---\n---", "h2\"a\\n---\" hr"),
        ("a\n---\n---\nb", "h2\"a\\n---\" hr p\"b\""),
        ("a\n---\n --- \n---", "h2\"a\\n---\" hr hr"),
        ("[a]: /u\n---", "def hr"),
        // Two dashes or equals signs are text, which can be underlined.
        ("a\n---\n--", "h2\"a\\n---\" p\"--\""),
        ("[a]: /u\n===\n---", "def h2\"===\\n---\""),
    ]);
}

#[test]
fn a_paragraph_behind_a_list_keeps_a_number_that_cannot_start_a_list() {
    check(&[
        ("1. a\n\nb\n4. c", "ol1(li(p\"a\")) p\"b\\n4. c\""),
        (
            "- a\n\nb\n2. c\n3. d",
            "ul(li(p\"a\")) p\"b\\n2. c\\n3. d\"",
        ),
        ("> a\n\nb\n2. c", "q(p\"a\") p\"b\\n2. c\""),
        // Only one can, and only with text behind it.
        ("- a\n\nb\n1. c", "ul(li(p\"a\")) p\"b\" ol1(li(p\"c\"))"),
        ("- a\n\nb\n1.", "ul(li(p\"a\")) p\"b\\n1.\""),
        // A blank line starts any.
        ("- a\n\nb\n\n4. c", "ul(li(p\"a\")) p\"b\" ol4(li(p\"c\"))"),
    ]);
}

#[test]
fn a_marker_in_a_new_item_does_not_interrupt_the_paragraph_above() {
    check(&[
        ("a\n- 2. b", "p\"a\" ul(li(ol2(li(p\"b\"))))"),
        ("a\n1. -", "p\"a\" ol1(li(ul(li())))"),
        ("a\n-     b", "p\"a\" ul(li(code\"b\"))"),
        ("a\n> 2. b", "p\"a\" q(ol2(li(p\"b\")))"),
    ]);
}

#[test]
fn the_last_line_ending_belongs_to_a_block_that_is_not_closed() {
    check(&[
        ("- a\n\n```\n", "ul(li(p\"a\")) code\"\""),
        ("- a\n\n$$\n", "ul(li(p\"a\")) math\"$$\\n\""),
        ("- a\n\n<!--\n", "ul(li(p\"a\")) html\"<!--\\n\""),
        ("a\n\n$$\n", "p\"a\" math\"$$\\n\""),
    ]);
}

#[test]
fn a_last_line_without_an_ending_stays_outside_the_item_above() {
    check(&[
        ("- a|b\n  -|-\n--", "ul(li(table1)) p\"--\""),
        ("> a|b\n> -|-\nc|d", "q(table1) p\"c|d\""),
        ("- ```\n  a\nb", "ul(li(code\"a\")) p\"b\""),
    ]);
}

#[test]
fn a_table_counts_its_own_cells() {
    check(&[
        ("> a|\n\n|b|\n|-|", "q(p\"a|\") table1"),
        ("- a|\n\n|b|c|\n|-|-|\n|d|e|", "ul(li(p\"a|\")) table2"),
        ("a|\n> b\n\n|c|\n|-|", "p\"a|\" q(p\"b\") table1"),
    ]);
}

#[test]
fn indented_code_goes_on_in_and_behind_a_container() {
    check(&[
        ("-     a\n      b", "ul(li(code\"a\\nb\"))"),
        (">     a\n>     b", "q(code\"a\\nb\")"),
        ("  1. a\n\n    b\n    c", "ol1(li(p\"a\")) code\"b\\nc\""),
        // It ends with its container.
        (">     a\n    b", "q(code\"a\") code\"b\""),
    ]);
}
