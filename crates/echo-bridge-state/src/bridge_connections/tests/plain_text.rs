//! T0: email HTML to the plain text the screen shows (MCP connections Task 14).
use super::plain_text;

#[test]
fn plain_text_strips_tags_scripts_styles_and_keeps_paragraphs_and_links_as_text() {
    let html = concat!(
        "<!DOCTYPE html><html><head><title>Newsletter</title>",
        "<style>p { color: red; } .x > a { margin: 0 }</style>",
        "<script>alert('<b>x</b>');</script></head><body>",
        "<!-- a comment with <p>markup</p> -->",
        "<h1>Weekly&nbsp;notes</h1>",
        "<p>Hello <b>Sam</b>,<br>the plan&#39;s ready &amp; signed &lt;today&gt;.</p>",
        "<div>Second   line\n   wraps</div>",
        "<ul><li>One</li><li>Two &mdash; done</li></ul>",
        "<p>Read <a href=\"https://notes.example.test/plan?a=1&amp;b=2\">the plan</a> now.</p>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<p><a href='https://notes.example.test/x'>https://notes.example.test/x</a></p>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<p><a href=\"mailto:someone@example.test\">Write back</a> &#x2192; 3 &lt; 4</p>",
        "<table><tr><td>Total</td><td>&euro;5</td></tr></table>",
        "</body></html>",
    );
    let expected = concat!(
        "Weekly notes\n\n",
        "Hello Sam,\nthe plan's ready & signed <today>.\n\n",
        "Second line wraps\n\n",
        "- One\n- Two \u{2014} done\n\n",
        "Read the plan (https://notes.example.test/plan?a=1&b=2) now.\n\n", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "https://notes.example.test/x\n\n", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "Write back \u{2192} 3 < 4\n\n",
        "Total \u{20ac}5",
    );
    assert_eq!(plain_text(html), expected);
}

#[test]
fn plain_text_drops_images_and_tracking_pixels() {
    let html = concat!(
        "<div style=\"display:none\">&#847;&zwnj;&nbsp;&#847;&zwnj;&nbsp;</div>",
        "<p><img src=\"https://cdn.example.test/logo.png\" alt=\"Logo\">Your order shipped.</p>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<a href=\"https://track.example.test/c?id=1\"><img src=\"https://cdn.example.test/banner.png\" alt=\"Sale\"></a>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<p>Thanks!</p>",
        "<img src=\"https://track.example.test/open.gif\" width=\"1\" height=\"1\" alt=\"\" style=\"display:block\"/>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<IMG SRC=https://track.example.test/p2.gif WIDTH=1 HEIGHT=1>", // lint-rules: allow-literal inert URL in a plain-text fixture, never fetched
        "<svg width=\"1\" height=\"1\"><text>pixel</text></svg>",
    );
    let text = plain_text(html);
    assert_eq!(text, "Your order shipped.\n\nThanks!");
    for dropped in ["Logo", "Sale", "track.", "cdn.", ".gif", ".png", "pixel"] {
        assert!(!text.contains(dropped), "{dropped} in {text:?}");
    }
}

#[test]
fn plain_text_keeps_a_lone_angle_bracket_and_unknown_references_as_text() {
    assert_eq!(plain_text("a < b && c &unknown; d"), "a < b && c &unknown; d");
    assert_eq!(
        plain_text("<pre>line 1\n  line 2</pre>after"),
        "line 1\n  line 2\n\nafter"
    );
    assert_eq!(plain_text("<style>never closed"), "");
    assert_eq!(plain_text(""), "");
}
