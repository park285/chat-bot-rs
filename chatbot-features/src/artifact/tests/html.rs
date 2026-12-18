use std::time::{Duration, Instant};

use super::super::{Error, Format, MAX_SOURCE_BYTES, MAX_STORED_BYTES};
use super::{html, html_body, try_prepare};

#[test]
fn approved_content_is_kept_and_unsafe_urls_dropped() {
    let output = html(
        r#"<section onclick="steal()"><h1>보고서</h1><script>alert(1)</script><p style="background:url(https://evil.example/x)">본문</p><a href="javascript:alert(1)">unsafe</a><a href="https://example.com/report">source</a><img src="https://evil.example/pixel"><img src="data:image/png;base64,AAAA">TAIL</section>"#,
    );
    for expected in [
        "Content-Security-Policy",
        "<h1>보고서</h1>",
        r#"<p style="background:url(https://evil.example/x)">본문</p>"#,
        "<script>alert(1)</script>",
        r#"onclick="steal()""#,
        r#"href="https://example.com/report""#,
        r#"rel="noopener noreferrer""#,
        r#"<img src="https://evil.example/pixel">"#,
        "TAIL",
    ] {
        assert!(output.contains(expected), "{expected}");
    }
    assert!(!output.contains("javascript:") && !output.contains("data:image"));
}

#[test]
fn mathjax_and_rich_elements_are_kept() {
    let output = html(
        r#"<link rel="stylesheet" href="https://cdn.example.test/math.css"><script defer src="https://cdn.jsdelivr.net/npm/mathjax@3/es5/tex-mml-chtml.js"></script><style>.formula { color: blue }</style><img class="diagram" src="https://cdn.example.test/diagram.svg" width="320" height="180" alt="diagram"><svg viewBox="0 0 10 10"><g id="plot"><path d="M0 0L10 10"></path></g></svg><math display="block"><mrow><mi>x</mi><mo>=</mo><mn>1</mn></mrow></math>"#,
    );
    for expected in [
        r#"<link rel="stylesheet" href="https://cdn.example.test/math.css">"#,
        r#"<script defer="" src="https://cdn.jsdelivr.net/npm/mathjax@3/es5/tex-mml-chtml.js"></script>"#,
        "<style>.formula { color: blue }</style>",
        r#"<img class="diagram" src="https://cdn.example.test/diagram.svg" width="320" height="180" alt="diagram">"#,
        r#"<svg viewBox="0 0 10 10">"#,
        r#"<path d="M0 0L10 10"></path>"#,
        r#"<math display="block"><mrow><mi>x</mi><mo>=</mo><mn>1</mn></mrow></math>"#,
    ] {
        assert!(output.contains(expected), "{expected}");
    }
}

#[test]
fn script_and_style_bodies_stay_raw_but_foreign_style_is_escaped() {
    assert_eq!(
        html_body(
            r#"<script>const value = "<tag>&"; alert(value);</script><style>.x::before{content:"<"}</style>"#
        ),
        r#"<script>const value = "<tag>&"; alert(value);</script><style>.x::before{content:"<"}</style>"#
    );
    assert_eq!(
        html_body(
            r#"<svg><style>&lt;/style&gt;&lt;iframe src="https://evil.example/frame"&gt;</style></svg>"#
        ),
        "<svg><style>&lt;/style&gt;&lt;iframe src=&#34;https://evil.example/frame&#34;&gt;</style></svg>"
    );
}

#[test]
fn blocked_subtrees_are_dropped() {
    assert_eq!(
        html_body(
            r#"<base href="https://evil.example/"><meta name="evil-input" content="0;url=https://evil.example/"><iframe src="https://evil.example/frame">iframe text</iframe><object data="https://evil.example/object">object text</object><embed src="https://evil.example/embed"><form action="https://evil.example/submit"><input value="secret"><button>send</button><select><option>choice</option></select><textarea>secret</textarea></form><p>kept</p>"#
        ),
        "<p>kept</p>"
    );
}

#[test]
fn url_scheme_policy_and_url_normalization() {
    assert_eq!(
        html_body(
            r##"<a href="mailto:user@example.test">mail</a><a href="#section">section</a><a href="javascript:alert(1)">bad</a><img src="https://example.test/image.png"><img src="http://example.test/insecure.png"><img src="data:image/png;base64,AAAA"><img src="mailto:a@b">"##
        ),
        r##"<a href="mailto:user@example.test" rel="noopener noreferrer">mail</a><a href="#section" rel="noopener noreferrer">section</a><a>bad</a><img src="https://example.test/image.png"><img><img><img>"##
    );
    assert_eq!(
        html_body(
            r##"<a href="https://EXAMPLE.com/%7Euser/ä?q=한국어#frag ment">u</a><img src="https://user:pa ss@ex.test:8443/a b"><a href="mailto:a@b?subject=hi there">m</a><a href=" #top ">t</a><a href="#">h</a><a href="https:/no-host">n</a><a href="//x.test/y">p</a>"##
        ),
        r##"<a href="https://EXAMPLE.com/~user/%C3%A4?q=한국어#frag%20ment" rel="noopener noreferrer">u</a><img><a href="mailto:a@b?subject=hi there" rel="noopener noreferrer">m</a><a href="#top" rel="noopener noreferrer">t</a><a>h</a><a>n</a><a>p</a>"##
    );
}

#[test]
fn anchor_rel_is_enforced_only_for_safe_links() {
    assert_eq!(
        html_body(
            r#"<a href="https://example.test/report" target="_blank" rel="author noopener">report</a><a rel="author" href="javascript:x">r</a><a rel="nofollow">s</a><svg><a xlink:href="https://x.test">z</a></svg>"#
        ),
        r#"<a href="https://example.test/report" target="_blank" rel="author noopener noreferrer">report</a><a rel="author">r</a><a rel="nofollow">s</a><svg><a xlink:href="https://x.test" rel="noopener noreferrer">z</a></svg>"#
    );
}

#[test]
fn parser_quirks_are_pinned() {
    assert_eq!(
        [
            html_body(
                r#"<b title="t" class="c" id="i">x</b><a target="_blank" href="https://x.test/a b" class="k">y</a>"#
            ),
            html_body("\u{feff}<p>x</p>"),
            html_body(
                "<p>a\r\nb\rc</p><pre>\nfirst</pre><textarea>t</textarea><select><option>o</option></select>after"
            ),
            html_body(
                "<table><tr><td>a<td>b<tr><td>c</table><p>para<div>block</div><ul><li>one<li>two</ul>"
            ),
            html_body("<x\u{130}>i</x\u{130}><x\u{3a3}>s</x\u{3a3}>"),
        ],
        [
            r#"<b class="c" id="i" title="t">x</b><a class="k" href="https://x.test/a%20b" target="_blank" rel="noopener noreferrer">y</a>"#,
            "\u{feff}<p>x</p>",
            "<p>a\nb\nc</p><pre>first</pre>after",
            "<table><tbody><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></tbody></table><p>para</p><div>block</div><ul><li>one</li><li>two</li></ul>",
            "<xi>i</xi><x\u{3c3}>s</x\u{3c3}>",
        ]
    );
}

#[test]
fn text_and_foreign_names_are_escaped_and_lowercased() {
    assert_eq!(
        html_body(
            r#"<P CLASS="x" Data-Y="1">한국어 &amp; &lt;태그&gt; "따옴표" '홑'</P><svg viewbox="0 0 1 1"><clipPath id="c"><rect/></clipPath><foreignObject><p>f</p></foreignObject></svg>"#
        ),
        r#"<p class="x" data-y="1">한국어 &amp; &lt;태그&gt; &#34;따옴표&#34; &#39;홑&#39;</p><svg viewBox="0 0 1 1"><clippath id="c"><rect></rect></clippath><foreignobject><p>f</p></foreignobject></svg>"#
    );
}

#[test]
fn open_element_limit_and_output_size_are_enforced() {
    assert!(html_body(&"<div>".repeat(511)).ends_with("</div>"));
    assert_eq!(
        [
            try_prepare(Format::Html, "x.html", "", &"<div>".repeat(512)).err(),
            try_prepare(Format::Html, "x.html", "", &"&".repeat(30_000)).err(),
        ],
        [
            Some(Error::TooManyOpenElements),
            Some(Error::SanitizedTooLarge)
        ]
    );
}

#[test]
fn max_source_fits_stored_limit() {
    let output = html(&"x".repeat(MAX_SOURCE_BYTES));
    assert!(output.len() <= MAX_STORED_BYTES);
    let paragraphs = html(&"<p>bounded artifact content</p>".repeat(3800));
    assert!(paragraphs.ends_with("<p>bounded artifact content</p></body></html>"));
}

#[test]
fn maximal_nesting_is_rejected_before_the_whole_source_is_parsed() {
    let source = "<ul><li>".repeat(MAX_SOURCE_BYTES / "<ul><li>".len());
    let started = Instant::now();
    let rejected = try_prepare(Format::Html, "x.html", "", &source).err();
    let elapsed = started.elapsed();
    assert_eq!(rejected, Some(Error::TooManyOpenElements));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[test]
fn tags_and_characters_split_across_parse_chunks_are_kept() {
    for lead in ["", "xx"] {
        let source = format!("{lead}{}<b>굵게</b>", "가".repeat(1365));
        assert_eq!(html_body(&source), source, "{lead:?}");
    }
}
