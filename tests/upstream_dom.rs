mod common;

use std::thread;

use rule_rt::{Config, Engine, SearchBook};

fn serve_html(body: &'static str) -> (u16, thread::JoinHandle<()>) {
    common::serve(move |_| common::Response::html(body))
}

fn compile_rules(
    html: &'static str,
    rules: &str,
) -> (rule_rt::CompiledSource, thread::JoinHandle<()>) {
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                "bookList": "body",
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    (source, handle)
}

fn search(html: &'static str, rules: &str) -> SearchBook {
    let (source, _handle) = compile_rules(html, rules);
    source
        .search("x", 1)
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_default()
}

#[test]
fn self_closing_links_preserve_legacy_direct_text_nodes() {
    let html = r#"<html><body><div class="chapter_content">您现在阅读的是<a href="https://www.303wx.com">303文学<a/>www.303wx.com提供的《示例》<br>正文第一段<br>正文第二段<br>【请收藏 303文学 303wx.com】</div></body></html>"#;
    let book = search(html, r#""name": ".chapter_content@textNodes""#);
    let lines: Vec<&str> = book
        .name
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty()
                && !line.contains("【请收藏 303文学 303wx.com】")
                && !line.contains("www.303wx.com")
                && !line.contains("您现在阅读的是")
        })
        .collect();
    assert_eq!(
        lines,
        vec!["正文第一段", "正文第二段"],
        "got {:?}",
        book.name
    );
}

#[test]
fn ordinary_nested_tags_exclude_descendant_text_from_text_nodes() {
    let html = "<html><body><div>before<a>link</a><span>nested</span>after</div></body></html>";
    let book = search(
        html,
        r#""name": "div@textNodes", "author": "a@text", "intro": "span@text""#,
    );
    assert_eq!(book.name, "before\nafter");
    assert_eq!(book.author, "link");
    assert_eq!(book.intro, "nested");

    let custom = search(
        "<html><body><div><custom/>after</div></body></html>",
        r#""name": "div@textNodes""#,
    );
    assert_eq!(custom.name, "after");
}

#[test]
fn reading_book_name_does_not_replace_link_with_author_link() {
    let html = r#"<html><body>
        <div class="row">
            <span><a href="/posts/11946">Book title</a></span>
            <span class="pull-right smaller-5"><a href="/users/456925">Author</a></span>
        </div>
    </body></html>"#;
    let rules = r#"
        "bookList": "div.row",
        "name": "tag.span.0@tag.a.0@text",
        "author": "class.pull-right smaller-5@text",
        "intro": "class.row@tag.span.0@tag.a.-1@href"
    "#;
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    for _ in 0..2 {
        let books = source.search("x", 1).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].name, "Book title");
        assert_eq!(books[0].author, "Author");
        assert_eq!(books[0].intro, "/posts/11946");
    }
    drop(handle);
}

#[test]
fn forum_title_leaves_thread_link_available() {
    let html = r#"<html><body><table><tr>
        <th><a href="/forum.php?mod=forumdisplay&amp;fid=19">Category</a>
            <a class="bui_thlist_title" href="/forum.php?mod=viewthread&amp;tid=5276">Thread title</a>
        </th>
        <td class="by"><a href="/home.php?mod=space&amp;uid=2411">Author</a></td>
    </tr></table></body></html>"#;
    let rules = r#"
        "bookList": "tr",
        "name": "th@.bui_thlist_title@text||th@a.0@text",
        "author": ".by.0@a.0@text||a.2@text",
        "intro": "th@a.1@href"
    "#;
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                {rules}
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books[0].name, "Thread title");
    assert_eq!(books[0].author, "Author");
    assert_eq!(books[0].intro, "/forum.php?mod=viewthread&tid=5276");
    drop(handle);
}

#[test]
fn excluding_and_ordering_indexes_keep_selection_semantics() {
    let html = r#"<html><body><p><a id="a">A</a><a id="b">B</a><a id="c">C</a></p></body></html>"#;
    let cases = [
        ("tag.a!0:2@id", "b"),
        ("tag.a[!0,-1]@id", "b"),
        ("tag.a!1@id", "a\nc"),
        ("tag.a[-1,0]@id", "c\na"),
        ("tag.a.0@id", "a"),
    ];
    for (rule, expected) in cases {
        let book = search(html, &format!("\"name\": \"{rule}\""));
        assert_eq!(book.name, expected, "rule {rule}");
        let plain = search(html, "\"name\": \"tag.a@id\"");
        assert_eq!(plain.name, "a\nb\nc");
    }
}

#[test]
fn legacy_text_prefix_matches_element_own_text_like_upstream() {
    let html = r#"<html><body><div class="box"><span>其他</span><a id="read" href="/read">点击阅读</a><a id="other" href="/other">下一页 点击阅读</a><div id="parent">点击阅读<a href="/child">子链接</a></div></div></body></html>"#;
    let book = search(html, r#""name": "text.点击阅读@href""#);
    assert_eq!(book.name, "/read\n/other", "got {:?}", book.name);
    let book = search(html, r#""name": "text.点击阅读.0@href""#);
    assert_eq!(book.name, "/read");
    let book = search(html, r#""name": "text.下一页@href""#);
    assert_eq!(book.name, "/other");
}

#[test]
fn legacy_selector_prefixes_cover_tags_classes_ids_text_and_children() {
    let html = r#"<html><body>
        <div id="root" class="box">
            <ul class="list">
                <li class="row"><a href="/a">Alpha</a></li>
                <li class="row"><a href="/b">Beta</a></li>
            </ul>
            <a href="/read">点击阅读</a>
            <section><a href="/nested">Nested</a></section>
        </div>
    </body></html>"#;
    let cases = [
        ("tag.a@href", "/a\n/b\n/read\n/nested"),
        ("class.list@tag.a@href", "/a\n/b"),
        ("id.root@tag.a.0@href", "/a"),
        ("text.点击阅读@href", "/read"),
        ("id.root@children@href", "/read"),
    ];
    for (selector, expected) in cases {
        let book = search(html, &format!(r#""name": "{selector}""#));
        assert_eq!(book.name, expected, "selector {selector}");
    }
}

#[test]
fn element_and_own_text_follow_jsoup_whitespace_and_inline_semantics() {
    let html = r#"<html><body>
        <div id="mixed"><p>Hello <b>there</b> now!  Two&nbsp;&nbsp;spaces<br>next</p></div>
        <div id="inline"><span>a</span><span>b</span></div>
        <div id="blocks"><p>a</p><p>b</p></div>
        <div id="skip">a<script>var x=1</script><style>.a{}</style>b</div>
        <div id="own">before<a>link</a><span>nested</span>after</div>
        <div id="ownbr">a<br>b<hr>c</div>
    </body></html>"#;
    let cases = [
        ("#mixed p@text", "Hello there now! Two spaces next"),
        ("#mixed p@ownText", "Hello now! Two spaces next"),
        ("#inline@text", "ab"),
        ("#blocks@text", "a b"),
        ("#skip@text", "a b"),
        ("#own@ownText", "beforeafter"),
        ("#ownbr@ownText", "a bc"),
    ];
    for (selector, expected) in cases {
        let book = search(html, &format!(r#""name": "{selector}""#));
        assert_eq!(book.name, expected, "selector {selector}");
    }
}

#[test]
fn attribute_string_rules_deduplicate_values_in_order() {
    let html = r#"<html><body>
        <div class="dup"><a href="/same">A</a><a href="/same">B</a><a href="/other">C</a><a href="/same">D</a></div>
    </body></html>"#;
    let (port, handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "dom-fixture",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                "bookList": "div.dup",
                "name": "a@text",
                "author": "a@href"
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].author, "/same\n/other");
    drop(handle);
}

#[test]
fn jsoup_element_html_keeps_raw_script_and_style_while_css_html_strips_them() {
    let html = r#"<html><body><div id="x">A<script>s()</script><style>.a{}</style><b>B</b></div></body></html>"#;
    let js = search(
        html,
        r#""name": "@js:java.getElements('#x').first().html()""#,
    );
    assert!(js.name.contains("<script>s()</script>"), "{:?}", js.name);
    assert!(js.name.contains("<style>.a{}</style>"), "{:?}", js.name);
    assert!(js.name.contains("<b>B</b>"), "{:?}", js.name);

    let css = search(html, r##""name": "#x@html""##);
    assert!(!css.name.contains("<script"), "{:?}", css.name);
    assert!(!css.name.contains("<style"), "{:?}", css.name);
    assert!(css.name.contains("<b>B</b>"), "{:?}", css.name);
}

#[test]
fn bracket_range_negative_and_zero_steps_match_upstream_conversion() {
    let html =
        r#"<p><a id="0">0</a><a id="1">1</a><a id="2">2</a><a id="3">3</a><a id="4">4</a></p>"#;
    let ids = |rule: &str| -> Vec<String> {
        let book = search(html, &format!(r#""name": "{rule}@id""#));
        book.name.lines().map(str::to_string).collect()
    };
    assert_eq!(ids("tag.a[0:3:-1]"), vec!["0"]);
    assert_eq!(ids("tag.a[4:0:-1]"), vec!["4", "0"]);
    assert_eq!(ids("tag.a[0:4:-2]"), vec!["0", "3"]);
    assert_eq!(ids("tag.a[0:3:0]"), vec!["0"]);
    assert_eq!(ids("tag.a[0:2:-10]"), vec!["0", "1", "2"]);
}

#[test]
fn outer_html_serializes_void_elements_without_closing_tags() {
    let html =
        r#"<html><body><div id="x"><br><img src="/x"><hr><input disabled></div></body></html>"#;
    let css = search(html, r##""name": "#x@all""##);
    assert!(css.name.contains("<br>"), "{:?}", css.name);
    assert!(!css.name.contains("</br>"), "{:?}", css.name);
    assert!(css.name.contains(r#"<img src="/x">"#), "{:?}", css.name);
    assert!(!css.name.contains("</img>"), "{:?}", css.name);
    assert!(css.name.contains("<hr>"), "{:?}", css.name);
    assert!(!css.name.contains("</hr>"), "{:?}", css.name);

    let js = search(
        html,
        r##""name": "@js:java.getElements('#x').first().outerHtml()""##,
    );
    assert!(js.name.contains("<br>"), "{:?}", js.name);
    assert!(!js.name.contains("</br>"), "{:?}", js.name);
}

#[test]
fn html_serializers_escape_text_collapse_boolean_attrs_and_keep_raw_script_style() {
    let html = r#"
        <html><body>
            <div id="x" title="a&amp;b&lt;c&gt;d&quot;e&nbsp;f" data-empty="" disabled checked="checked"><!-- c & <b> -->X&nbsp;Y &lt;tag&gt; &amp; "q"<br><img src="/i?a=1&amp;b=2"><script>if (a < b && c > d) { x="&"; }</script><style>.a>b{content:"&";}</style></div>
            <p>1</p><p>2</p>
        </body></html>"#;
    // AnalyzeRule.getString unescapes HTML entities after CSS/JS evaluation,
    // so the final rule result contains decoded text and attribute values.
    let expected_outer = "<div checked data-empty=\"\" disabled id=\"x\" title=\"a&b<c>d\"e\u{a0}f\"><!-- c & <b> -->X\u{a0}Y <tag> & \"q\"<br><img src=\"/i?a=1&b=2\"><script>if (a < b && c > d) { x=\"&\"; }</script><style>.a>b{content:\"&\";}</style></div>";
    let expected_inner = "<!-- c & <b> -->X\u{a0}Y <tag> & \"q\"<br><img src=\"/i?a=1&b=2\"><script>if (a < b && c > d) { x=\"&\"; }</script><style>.a>b{content:\"&\";}</style>";
    let expected_css_html = "<div checked data-empty=\"\" disabled id=\"x\" title=\"a&b<c>d\"e\u{a0}f\"><!-- c & <b> -->X\u{a0}Y <tag> & \"q\"<br><img src=\"/i?a=1&b=2\"></div>";

    let css_all = search(html, r##""name": "#x@all""##);
    assert_eq!(css_all.name, expected_outer);
    let css_html = search(html, r##""name": "#x@html""##);
    assert_eq!(css_html.name, expected_css_html);

    let js_html = search(
        html,
        r##""name": "@js:java.getElements('#x').first().html()""##,
    );
    assert_eq!(js_html.name, expected_inner);
    let js_outer = search(
        html,
        r##""name": "@js:java.getElements('#x').first().outerHtml()""##,
    );
    assert_eq!(js_outer.name, expected_outer);

    let multiple = search(html, r##""name": "p@all""##);
    assert_eq!(multiple.name, "<p>1</p>\n<p>2</p>");
}

#[test]
fn index_syntax_and_legacy_class_prefix_match_upstream_find_index_set() {
    let html = r#"<html><body>
        <ul id="list">
            <li id="0" class="x">0</li>
            <li id="1" class="x">1</li>
            <li id="2" class="x">2</li>
            <li id="3" class="x">3</li>
            <li id="4" class="x">4</li>
            <li id="5" class="x">5</li>
            <li id="6" class="x">6</li>
        </ul>
        <div id="root">
            <div id="c1" class="a b">1</div>
            <div id="c2" class="a b c">2</div>
            <div id="c3" class="A">3</div>
            <div id="c4" class="a">4</div>
        </div>
    </body></html>"#;
    let ids = |rule: &str| -> String { search(html, &format!(r#""name": "{rule}""#)).name };
    let cases = [
        ("ul@[0]@id", "0"),
        ("ul@[-1]@id", "6"),
        ("[0]@id", "list"),
        ("children@id", "list\nroot"),
        ("ul@[0:3]@id", "0\n1\n2\n3"),
        ("ul@[1:5:2]@id", "1\n3\n5"),
        ("ul@[4:0:-1]@id", "4"),
        ("ul@[5:1:2]@id", "5\n3\n1"),
        ("ul@[-3:-1]@id", "4\n5\n6"),
        ("ul@[-1:-3]@id", "6\n5\n4"),
        ("ul@[-1:0]@id", "6\n5\n4\n3\n2\n1\n0"),
        ("ul@[10:20]@id", ""),
        ("ul@[-10:-20]@id", ""),
        ("ul@[1,1,2,1]@id", "1\n2"),
        ("ul@[3:0,1]@id", "3\n2\n1\n0"),
        ("ul@[-1,0]@id", "6\n0"),
        ("ul@[!0,2]@id", "1\n3\n4\n5\n6"),
        ("ul@[!0:2]@id", "3\n4\n5\n6"),
        ("ul@[0,!2]@id", "1\n3\n4\n5\n6"),
        ("ul@[!0,-1]@id", "1\n2\n3\n4\n5"),
        ("ul@.1:3@id", "1\n3"),
        ("ul@!1:3@id", "0\n2\n4\n5\n6"),
        ("ul@.-1@id", "6"),
        ("ul@.7@id", ""),
        ("div@class.a b@id", "c1"),
        ("div@class.a@id", "c1\nc2\nc3\nc4"),
        ("div@class.a b c@id", "c2"),
        ("div@tag.div.x@id", "root\nc1\nc2\nc3\nc4"),
    ];
    for (rule, expected) in cases {
        assert_eq!(ids(rule), expected, "rule {rule}");
    }
}

#[test]
fn selector_filter_matrix_matches_jsoup_sibling_and_pseudo_semantics() {
    let html = r#"<html><body>
        <p id="p">before</p>
        <div id="x"><p id="c1">1</p><p id="c2">2</p><p id="c3">3</p></div>
        <span id="sp">mid</span>
        <div id="y"><p id="c4">4</p><p id="c5">5</p></div>
        <div id="z"></div>
    </body></html>"#;
    let ids = |rule: &str| -> String {
        search(
            html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    let cases = [
        ("div:eq(0)@id", ""),
        ("div:eq(1)@id", "x"),
        ("div:eq(3)@id", "y"),
        ("div:eq(4)@id", "z"),
        ("div:eq( 1 )@id", "x"),
        ("div:eq(01)@id", "x"),
        ("p:eq(0)@id", "p\nc1\nc4"),
        ("div:lt(2)@id", "x"),
        ("div:lt(1)@id", ""),
        ("div:gt(0)@id", "x\ny\nz"),
        ("div:gt(1)@id", "y\nz"),
        ("div > p:eq(0)@id", "c1\nc4"),
        ("div > p:lt(1)@id", "c1\nc4"),
        ("div > p:gt(0)@id", "c2\nc3\nc5"),
        ("div:eq(1) p@id", "c1\nc2\nc3"),
        ("div:eq(0) p@id", ""),
        ("div:contains(2)@id", "x"),
        ("div:containsOwn(2)@id", ""),
        ("p:contains(2)@id", "c2"),
        ("p:matches(^2$)@id", "c2"),
        ("p:matchesOwn(^2$)@id", "c2"),
        ("div:matches(1 2 3) p@id", "c1\nc2\nc3"),
    ];
    for (rule, expected) in cases {
        assert_eq!(ids(rule), expected, "rule {rule}");
    }

    let contains_html = r#"<html><body>
        <div id="a">AbC</div>
        <div id="b">foo(1) bar</div>
        <div id="c">foo bar</div>
    </body></html>"#;
    let contains_ids = |rule: &str| -> String {
        search(
            contains_html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    let contains_cases = [
        ("div:contains(abc)@id", "a"),
        ("div:contains(AbC)@id", "a"),
        ("div:contains( abc )@id", ""),
        ("div:contains(foo(1))@id", "b"),
        (r"div:contains(foo\(1\))@id", "b"),
        ("div:contains('foo bar')@id", ""),
        (r#"div:contains("foo bar")@id"#, ""),
        (r"div:contains(foo\ bar)@id", "c"),
        ("div:contains(foo bar)@id", "c"),
        (r"div:matches(foo\(1\))@id", "b"),
        ("div:matches((?i)abc)@id", "a"),
    ];
    for (rule, expected) in contains_cases {
        assert_eq!(contains_ids(rule), expected, "rule {rule}");
    }

    let own_html = r#"<html><body>
        <div id="oa">foo <span id="ob">foo</span> bar</div>
        <div id="oc"><span id="od">foo</span></div>
    </body></html>"#;
    let own_ids = |rule: &str| -> String {
        search(
            own_html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    for (rule, expected) in [
        ("div:containsOwn(foo)@id", "oa"),
        ("div:containsOwn(bar)@id", "oa"),
        ("div:contains(foo)@id", "oa\noc"),
        ("*:containsOwn(foo)@id", "oa\nob\nod"),
    ] {
        assert_eq!(own_ids(rule), expected, "rule {rule}");
    }

    let class_html = r#"<html><body>
        <div id="u" class="A b">x</div>
        <div id="v" class="a b c">y</div>
    </body></html>"#;
    let class_ids = |rule: &str| -> String {
        search(
            class_html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    for (rule, expected) in [
        ("div.A@id", "u\nv"),
        ("div.a@id", "u\nv"),
        ("[class~=A]@id", "u"),
    ] {
        assert_eq!(class_ids(rule), expected, "rule {rule}");
    }

    let attr_html = r#"<html><body>
        <div id="i1" data-x="AbC" data-y="foo/Bar"></div>
        <div id="i2" data-x="abc" data-y="FOO/bar"></div>
        <a id="link" href="/a/b"></a>
    </body></html>"#;
    let attr_ids = |rule: &str| -> String {
        search(
            attr_html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    for (rule, expected) in [
        ("[data-x=ABC]@id", "i1\ni2"),
        ("[data-x^=A]@id", "i1\ni2"),
        ("[data-x$=C]@id", "i1\ni2"),
        ("[data-x*=b]@id", "i1\ni2"),
        ("[data-x~=AbC]@id", "i1"),
        ("[data-x~=abc]@id", "i2"),
        ("[data-y^='foo/bar']@id", "i1\ni2"),
    ] {
        assert_eq!(attr_ids(rule), expected, "rule {rule}");
    }
}

#[test]
fn extractor_matrix_matches_jsoup_text_nodes_attributes_and_abs_urls() {
    let html = r#"<html><head><base href="https://cdn.example.org/base/"></head><body>
        <div id="a" title="  x  ">  X&nbsp;Y  <span> Z </span>  </div>
        <div id="b">foo
	bar  baz</div>
        <div id="c">&nbsp;</div>
        <div id="d">&#32;
	 </div>
        <div id="e">a<br><br>b</div>
        <div id="f">foo<!--c-->bar</div>
        <div id="g">a<script>s</script>b<style>x</style>c</div>
        <a id="link" href="rel/path">link</a>
        <a id="rootlink" href="/root">root</a>
        <a id="proto" href="//other/x">proto</a>
        <a id="query" href="?q=1">query</a>
        <a id="abs" href="https://other.example/x">abs</a>
        <div id="dup">
            <a href="/same">1</a>
            <a href="/same">2</a>
            <a href=" /same ">3</a>
        </div>
    </body></html>"#;
    let extract = |rule: &str| -> String {
        search(
            html,
            &format!(
                r#""name": {}"#,
                serde_json::to_string(rule).expect("rule string")
            ),
        )
        .name
    };
    let cases = [
        ("#a@text", "X Y Z"),
        ("#a@ownText", "X Y"),
        ("#a@title", "x"),
        ("#b@text", "foo bar baz"),
        ("#b@ownText", "foo bar baz"),
        ("#c@text", ""),
        ("#c@ownText", ""),
        ("#d@text", ""),
        ("#e@text", "a b"),
        ("#e@ownText", "a b"),
        ("#f@text", "foobar"),
        ("#f@ownText", "foobar"),
        ("#g@text", "a b c"),
        ("#g@ownText", "abc"),
        ("#a@textNodes", "X Y"),
        ("#b@textNodes", "foo bar baz"),
        ("#c@textNodes", ""),
        ("#d@textNodes", ""),
        ("#e@textNodes", "a\nb"),
        ("#f@textNodes", "foo\nbar"),
        ("#g@textNodes", "a\nb\nc"),
        ("#link@href", "rel/path"),
        ("#link@abs:href", "https://cdn.example.org/base/rel/path"),
        ("#rootlink@abs:href", "https://cdn.example.org/root"),
        ("#proto@abs:href", "https://other/x"),
        ("#query@abs:href", "https://cdn.example.org/base/?q=1"),
        ("#abs@abs:href", "https://other.example/x"),
        ("#dup a@href", "/same\n /same"),
    ];
    for (rule, expected) in cases {
        assert_eq!(extract(rule), expected, "rule {rule}");
    }
}

#[test]
fn js_dom_wrapper_children_has_attr_class_match_and_case_insensitive_attr() {
    let html = r#"<html><body>
        <div id="box" class="a b">
            <span id="s1" class="x">one</span>
            <a id="link" href="/rel">two</a>
            <input id="inp" disabled>
        </div>
    </body></html>"#;
    let js = r#"
        var box = java.getElements('#box').first();
        var inp = java.getElements('#inp').first();
        var link = java.getElements('#link').first();
        [
            box.children().size(),
            box.children().first().attr('id'),
            box.children().last().attr('id'),
            box.attr('id'),
            box.attr('CLASS'),
            box.hasAttr('class'),
            box.getElementsByClass('a b').size(),
            box.getElementsByClass('a').size(),
            box.getElementsByClass('x').size(),
            inp.hasAttr('disabled'),
            inp.attr('disabled') === '',
            link.attr('HREF')
        ].join('|');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(book.name, "3|s1|inp|box|a b|true|1|1|1|true|true|/rel");

    let data_html = r#"<html><body><div id="x">a<script>var s=1;</script><style>.c{}</style><!--com--><span id="y">z</span></div></body></html>"#;
    let data_rule = format!(
        r#""name": {}"#,
        serde_json::to_string("@js:org.jsoup.Jsoup.parse(result).selectFirst('#x').data()")
            .expect("data rule")
    );
    assert_eq!(search(data_html, &data_rule).name, "var s=1;.c{}com");
}

#[test]
fn js_dom_document_body_and_parent_sibling_traversal_match_jsoup() {
    let html = r#"<html><head><title>Page T</title></head><body id="main"><div id="wrap"><a id="a" class="x y">A</a><b id="b">B</b><i id="c">C</i><span id="s"> S </span></div></body></html>"#;
    let js = r#"
        var doc = org.jsoup.Jsoup.parse(result);
        var b = doc.selectFirst('#b');
        var compactDoc = org.jsoup.Jsoup.parse('<div id="x">hi</div>');
        [
            b.parent().attr('id'),
            b.parent().parent().tagName(),
            b.previousElementSibling().attr('id'),
            b.nextElementSibling().attr('id'),
            b.siblingElements().size(),
            b.parents().size(),
            b.parents().last().tagName(),
            b.hasClass('nope'),
            doc.body().attr('id'),
            doc.head().tagName(),
            doc.outerHtml() === doc.html(),
            compactDoc.body().outerHtml(),
            compactDoc.outerHtml().indexOf('<html><head></head><body><div id="x">hi</div></body></html>') === 0
        ].join('|');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(
        book.name,
        "wrap|body|a|c|3|3|html|false|main|head|true|<body><div id=\"x\">hi</div></body>|true"
    );
}

#[test]
fn js_dom_mutations_update_document_and_build_elements_like_jsoup() {
    let html = r#"<div id="doc"><p id="p1">one</p><img id="img" src="x"><p id="p2">two</p><div id="box" class="a"><span id="s">old</span></div></div>"#;
    let js = r#"
        var doc = org.jsoup.Jsoup.parse(result);
        doc.select('img').remove();
        doc.select('#s').text('new & <x>');
        doc.select('#p1').before('<b id="pre">pre</b>');
        doc.select('#p2').after('<i id="post">post</i>');
        var box = doc.selectFirst('#box');
        box.attr('data-k', 'v').addClass('b').removeClass('a').appendText('!');
        var made = new Packages.org.jsoup.nodes.Element('h3')
            .appendChild(new Packages.org.jsoup.nodes.Element('a').attr('href', '/x').text('go'))
            .appendText(' end');
        doc.selectFirst('#p1').replaceWith(made);
        doc.selectFirst('#s').replaceWith('<em id="em">E</em>');
        [
            doc.selectFirst('#doc').children().size(),
            doc.selectFirst('#box').attr('data-k'),
            doc.selectFirst('#box').attr('class'),
            doc.selectFirst('#box').text(),
            doc.select('#img').size(),
            doc.selectFirst('#pre').nextElementSibling().tagName(),
            doc.selectFirst('h3').html(),
            doc.selectFirst('#post').previousElementSibling().attr('id'),
            doc.html().indexOf('<img') === -1,
            doc.selectFirst('#em').text()
        ].join('|');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(
        book.name,
        "5|v|b|E!|0|h3|<a href=\"/x\">go</a> end|p2|true|E"
    );
}

#[test]
fn js_dom_attribute_helpers_wrap_unwrap_clone_and_context_mutations_match_jsoup() {
    let html = r#"<html><body><div id="root"><p id="p1" data-x="Abc" title="foo bar">one</p><p id="p2" data-x="abc def" class="X">two</p><span id="s3" data-x="zzabc">three</span></div></body></html>"#;
    let js = r#"
        var doc = org.jsoup.Jsoup.parse(result);
        var root = doc.selectFirst('#root');
        var values = [
            root.getElementsByAttribute('data-x').size(),
            root.getElementsByAttributeStarting('data-').size(),
            root.getElementsByAttributeValue('data-x', 'Abc').size(),
            root.getElementsByAttributeValueNot('data-x', 'Abc').size(),
            root.getElementsByAttributeValueStarting('data-x', 'ABC').size(),
            root.getElementsByAttributeValueEnding('data-x', 'ABC').size(),
            root.getElementsByAttributeValueContaining('data-x', 'BC').size(),
            root.getElementsByAttributeValueMatching('data-x', '(?i)^a').size(),
            root.getElementsByTag('p').size(),
            root.getElementsByClass('x').size(),
            root.getElementById('p2').attr('id'),
            root.getElementsByTag('span').size()
        ].join('|');
        root.getElementsByAttributeValue('data-x', 'Abc').first().attr('data-y', 'v');
        var mutated = doc.selectFirst('#p1').attr('data-y');

        var span = root.getElementsByTag('span').first();
        span.wrap('<section class="w"><em></em></section>');
        var wrapped = doc.selectFirst('#root > section.w > em > span#s3').text();
        span.unwrap();
        var unwrapped = doc.select('#s3').size() + '|' + doc.selectFirst('#root > section.w > em').text();

        var c = doc.selectFirst('#root'); // separate document for clone below
        var cloneDoc = org.jsoup.Jsoup.parse('<div id="c"><span id="sp">orig</span></div>');
        var src = cloneDoc.selectFirst('#c');
        var clone = src.clone();
        clone.selectFirst('#sp').text('clone');
        var cloned = src.selectFirst('#sp').text() + '|' + clone.selectFirst('#sp').text();

        var reuseDoc = org.jsoup.Jsoup.parse('<div id="a"><b id="target">one</b><i>two</i></div>');
        var target = reuseDoc.selectFirst('#target');
        target.wrap('<section class="w"><span></span></section>');
        target.unwrap();
        var reused = reuseDoc.select('#target').size() + '|' + reuseDoc.selectFirst('section.w').text();

        [values, mutated, wrapped, unwrapped, cloned, reused].join(';');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(
        book.name,
        "3|3|1|3|2|2|3|2|2|1|p2|1;v;three;0|three;orig|clone;0|one"
    );
}

#[test]
fn js_dom_bound_children_siblings_writes_are_visible_to_later_reads() {
    let html = r#"<html><head><title>T</title></head><body id="main"><div id="wrap"><a id="a" class="x">A</a><b id="b">B</b><i id="c">C</i></div></body></html>"#;
    let js = r#"
        var doc = org.jsoup.Jsoup.parse(result);
        var b = doc.selectFirst('#b');
        b.firstElementSibling().attr('data-first', '1');
        b.lastElementSibling().attr('data-last', '1');
        b.siblingElements().first().attr('data-sib', '1');
        doc.selectFirst('#wrap').children().first().appendText('!');
        var a = doc.selectFirst('#a');
        a.attr('class', 'y');
        doc.body().attr('data-body', 'yes');
        doc.head().attr('data-head', 'yes');
        [
            doc.selectFirst('#a').attr('data-first'),
            doc.selectFirst('#c').attr('data-last'),
            doc.selectFirst('#a').attr('data-sib'),
            doc.selectFirst('#a').text(),
            a.attr('class'),
            a.outerHtml().indexOf('class="y"') >= 0,
            doc.selectFirst('#wrap').children().first().text(),
            doc.selectFirst('body').attr('data-body'),
            doc.selectFirst('head').attr('data-head')
        ].join('|');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(book.name, "1|1|1|A!|y|true|A!|yes|yes");
}

#[test]
fn js_dom_lazy_traversal_refreshes_after_mutation() {
    let html = r#"<html><body><div id="wrap"><a id="a">A</a><b id="b">B</b></div></body></html>"#;
    let js = r#"
        var doc = org.jsoup.Jsoup.parse(result);
        var b = doc.selectFirst('#b');
        var before = b.previousElementSibling().attr('data-k');
        doc.selectFirst('#a').attr('data-k', 'updated');
        var after = b.previousElementSibling().attr('data-k');
        var parentChildren = b.parent().children().size();
        [before, after, parentChildren].join('|');
    "#;
    let rule = format!(
        r#""name": {}"#,
        serde_json::to_string(&format!("@js:{js}")).expect("js rule")
    );
    let book = search(html, &rule);
    assert_eq!(book.name, "|updated|2");
}

#[test]
fn rule_splitting_keeps_balanced_values_templates_and_put_order() {
    let html = r#"<html><body><div id="root"><p data-k="a&&b">one</p><p data-k="x">two</p><span>three</span></div></body></html>"#;
    let rules = r##"
        "bookList": "#root",
        "name": "p[data-k=\"a&&b\"]@text",
        "author": "p[data-k=\"a&&b\"]@text&&p[data-k=\"x\"]@text",
        "intro": "p[data-k=\"a&&b\"]@text||p[data-k=\"x\"]@text",
        "kind": "p[data-k=\"a&&b\"]@text%%p@text",
        "lastChapter": "{{'x&&y'}}",
        "wordCount": "@put:{p1:'p.0@text',p2:'p.1@text'}@get:{p1}-@get:{p2}",
        "updateTime": "@put:{v:'p.0@text'}@put:{v:'span@text'}@get:{v}",
        "bookUrl": "#root@p.0@text"
    "##;
    let book = search(html, rules);
    assert_eq!(book.name, "one");
    assert_eq!(book.author, "one\ntwo");
    assert_eq!(book.intro, "one");
    assert_eq!(book.kind, "one\none\ntwo");
    assert_eq!(book.last_chapter, "x&&y");
    assert_eq!(book.word_count, "one-two");
    assert_eq!(book.update_time, "three");
}

#[test]
fn js_dom_mutations_are_visible_to_later_fields_and_css_rules() {
    let html = r#"<html><body><div id="book" data-x="old"><a id="link" href="/b/1">Book</a></div></body></html>"#;
    let (port, _handle) = serve_html(html);
    let raw = format!(
        r##"{{
            "bookSourceName": "shared-dom",
            "bookSourceUrl": "http://127.0.0.1:{port}",
            "searchUrl": "/page",
            "ruleSearch": {{
                "bookList": "#book",
                "name": "@js:result.attr('data-x', 'new'); java.getString('a@href')",
                "author": "@js:result.attr('data-x')",
                "intro": "[data-x=new]@text",
                "bookUrl": "a@href"
            }}
        }}"##
    );
    let source = Engine::new(Config::default())
        .unwrap()
        .compile_json(&raw)
        .unwrap();
    let books = source.search("x", 1).unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].name, "/b/1");
    assert_eq!(books[0].author, "new");
    assert_eq!(books[0].intro, "Book");
    assert!(books[0].book_url.ends_with("/b/1"));
}
