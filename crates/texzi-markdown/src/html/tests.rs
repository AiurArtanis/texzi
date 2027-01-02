use super::Clip;

#[track_caller]
fn check(html: &str, expected: &str) {
    let clip = Clip::read(html).unwrap();
    assert_eq!(clip.markdown(4).as_deref(), Some(expected), "{html}");
}

#[test]
fn a_web_page_reads_as_markdown() {
    check(
        concat!(
            "<meta charset='utf-8'><h2 style=\"color: rgb(1, 2, 3)\">安装</h2>",
            "<p style=\"margin:0\"><span style=\"font-weight: 700;\">粗</span>和",
            "<span style=\"font-style: italic;\">斜</span>，<a href=\"https://x.y/a\">链接</a>与",
            "<code>npm i</code><span style=\"display:none\">藏</span></p>",
            "<ul><li>甲</li><li>乙<ul><li>丙</li></ul></li><li><input type=checkbox checked> 丁</li></ul>",
            "<ol start=3><li>三</li><li>四<ol><li>一</li></ol></li><li value=9>九</li></ol>",
            "<blockquote><p>引</p><ul><li>用</li></ul></blockquote><hr>",
            "<pre><code class=\"hljs language-rust\">fn x() {}\n</code></pre>",
        ),
        concat!(
            "## 安装\n\n**粗**和*斜*，[链接](https://x.y/a)与`npm i`\n\n",
            "- 甲\n- 乙\n    - 丙\n- [x] 丁\n\n",
            "3. 三\n4. 四\n    1. 一\n9. 九\n\n",
            "> 引\n>\n> - 用\n\n---\n\n```rust\nfn x() {}\n```",
        ),
    );
    // Lists below an item go where the reader's Tab width puts them.
    let nested = Clip::read("<ol><li>a<ul><li>b</li></ul></li></ol>").unwrap();
    assert_eq!(nested.markdown(2).unwrap(), "1. a\n   - b");
    assert_eq!(nested.markdown(8).unwrap(), "1. a\n      - b");
}

#[test]
fn office_programs_have_their_own_markup() {
    // Word writes list items as paragraphs, with the sign inside.
    let item = |level: u8, sign: &str, text: &str| {
        format!(
            "<p class=MsoListParagraph style='mso-list:l0 level{level} lfo1'><![if !supportLists]>\
             <span><span style='mso-list:Ignore'>{sign}<span>&nbsp;&nbsp; </span></span></span>\
             <![endif]><span lang=EN-US>{text}<o:p></o:p></span></p>"
        )
    };
    let word = [
        "<p class=MsoNormal><b>前</b>言<o:p></o:p></p><p class=MsoNormal><o:p>&nbsp;</o:p></p>",
        &item(1, "·", "一"),
        &item(2, "o", "二"),
        &item(1, "2.", "Three"),
        &item(1, "3)", "四"),
    ];
    check(
        &word.concat(),
        "**前**言\n\n- 一\n    - 二\n\n2. Three\n3. 四",
    );
    // Google puts all of a copy into a bold element that is not bold.
    check(
        "<b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\"><p dir=\"ltr\">\
         <span style=\"font-weight:700\">B</span><span> plain</span></p></b>",
        "**B** plain",
    );
    check(
        "<p style='font-size:20.0pt'>题</p><ul><li data-list=\"check\"><div>待办</div></li></ul>",
        "# 题\n\n- [ ] 待办",
    );
}

#[test]
fn breaks_and_blanks_of_the_page_are_not_content() {
    check(
        "<div>\n  line one <br>\n  line   two\n</div><p></p><p>&nbsp;</p><div>a&nbsp;b</div>",
        "line one\n\nline two\n\na b",
    );
    check("<h3>甲<br>乙</h3><h2></h2>", "### 甲 乙");
    check(
        "<p>x<sup>2</sup></p><dl><dt>T</dt><dd>D</dd></dl>",
        "x(2)\n\nT\n\nD",
    );
    check("<ul><li><hr></li><li></li><li>x</li></ul>", "- ***\n-\n- x");
    check(
        "<ul><li><p>a</p><p>b</p></li><li>c</li></ul>",
        "- a\n\n  b\n\n- c",
    );
}

#[test]
fn a_line_reads_back_as_it_was_shown() {
    for (html, expected) in [
        ("# a", r"\# a"),
        ("1. a", r"1\. a"),
        ("- a", r"\- a"),
        ("a - b, c_d_e. 3 > 2", "a - b, c_d_e. 3 > 2"),
        ("a &lt;b&gt; &amp;amp; c", r"a \<b> \&amp; c"),
        ("a * b _ c [x] ~ d", "a * b _ c [x] ~ d"),
        ("看 https://a.b/c_d_e*f 吧", "看 https://a.b/c_d_e*f 吧"),
        ("$5 和 $6", "$5 和 $6"),
        // What was typed as Markdown there is Markdown here.
        ("**粗** 和 [l](./b.md)，$x$", "**粗** 和 [l](./b.md)，$x$"),
        (r"\*字\*", r"\*字\*"),
        ("<b>a <i>b</i></b> c", "**a *b*** c"),
        ("<b>a</b><i>b</i>", "**a***b*"),
        ("<b> a </b>b<b> </b>c", "**a** b c"),
        // Emphasis cannot end between a sign and a letter.
        ("<b>注意：</b>后文", "**注意**：后文"),
        ("<b>“引”</b>后", "“**引**”后"),
        ("<code>a`b</code>", "``a`b``"),
        ("<u>a</u><s>b</s>", "<u>a</u>~~b~~"),
        ("<a href='https://x.y'>https://x.y</a>", "<https://x.y>"),
        (
            "<a href='https://x.y/a b(c)'><u>t</u></a><a href='javascript:x()'>j</a>",
            "[t](<https://x.y/a b(c)>)j",
        ),
    ] {
        check(&format!("<p>{html}</p>"), expected);
    }
}

#[test]
fn some_clips_have_another_way_in() {
    let deep = "<div>".repeat(300);
    for html in [r#"<p data-pm-slice="1 1 []">a</p>"#, deep.as_str()] {
        assert!(Clip::read(html).is_none());
    }
    for (html, pictures) in [
        ("<table><tr><td>a</td></tr></table>", false),
        ("<img src='https://x.y/a.png'>", true),
        ("<p>a<img src='https://x.y/a.png'></p>", false),
    ] {
        let clip = Clip::read(html).unwrap();
        assert_eq!(
            (clip.markdown(4), clip.is_pictures()),
            (None, pictures),
            "{html}"
        );
        assert!(!clip.is_cut_short("a\n\nmore") || html.contains("table"));
    }
    assert!(Clip::read("<p> </p><script>x</script>").unwrap().is_empty());
}

#[test]
fn a_clip_may_only_repeat_the_text() {
    for (html, text, repeats) in [
        ("<span>**新**</span>", "**新**", true),
        ("<p>新</p>", " 新\r\n", true),
        ("<a href='https://x.y'>https://x.y</a>", "https://x.y", true),
        ("<a href='https://x.y'>x</a>", "x", false),
        ("<b>新</b>", "新", false),
        ("<p>a</p><p>b</p>", "a\nb", false),
        // Code viewers colour the text of a file line by line.
        (
            "<div style='white-space: pre;'><div><b># T</b></div><br><div>- a</div></div>",
            "# T\r\n\r\n- a",
            true,
        ),
        ("<pre># T\n\n  - a</pre>", "# T\n\n  - a", true),
        ("<pre><code># T</code></pre>", "# T", false),
    ] {
        assert_eq!(Clip::read(html).unwrap().restates(text), repeats, "{html}");
    }
}

#[test]
fn a_clip_may_end_before_the_text() {
    let link = "<a href='https://x.y'>链接</a>";
    for (html, text, cut) in [
        ("<p><b>新</b></p>", "新\n尾", true),
        ("<p>Sam</p>", "Sample", true),
        ("<p>新</p>", " 新 \n", false),
        ("<p>新乙</p>", "新甲内容", false),
        ("<p>正文</p><hr>", "正文", false),
        ("<p>正文</p><hr>", "正文\n* * *\n", false),
        ("<p>正文</p><hr>", "正文\n---\n尾", true),
        ("<p>正文</p><hr>", "正文---", true),
        (link, "链接 (https://x.y)", false),
        (link, "链接\nhttps://x.y", false),
        (link, "链接 (https://x.y)\n尾", true),
        (
            "<table><tr><td>甲</td><td>乙</td></tr></table>",
            "甲\t乙\r\n尾",
            true,
        ),
        ("<img src='https://x.y/a.png'>", "尾", false),
    ] {
        assert_eq!(
            Clip::read(html).unwrap().is_cut_short(text),
            cut,
            "{html} {text}"
        );
    }
}
