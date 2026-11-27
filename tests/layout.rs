use obscura_dom::tree_sink::parse_html;
use std::collections::HashMap;
use tbrowse::layout::layout;

fn text(html: &str, width: usize) -> Vec<String> {
    let dom = parse_html(html);
    layout(&dom, &HashMap::new(), width).into_iter().map(|l| l.text).collect()
}

#[test]
fn blocks_start_lines_and_text_wraps() {
    assert_eq!(
        text("<h1>Title</h1><p>one two three four</p><div>x <b>bold</b> y</div>", 9),
        ["Title", "", "one two", "three", "four", "", "x bold y"]
    );
}

fn by_id(dom: &obscura_dom::DomTree, id: &str) -> obscura_dom::NodeId {
    dom.descendants(dom.document()).into_iter()
        .find(|&n| dom.with_node(n, |n| n.get_attribute("id") == Some(id)).unwrap())
        .unwrap()
}

#[test]
fn hidden_elements_are_skipped() {
    use obscura_js::runtime::AccessibilityStyle;
    let dom = parse_html(r#"<p>a</p><p id=gone>b</p><div id=inv>c <span id=vis>d</span></div>"#);
    let styles = HashMap::from([
        (by_id(&dom, "gone"), AccessibilityStyle { display_none: true, visibility_hidden: None }),
        (by_id(&dom, "inv"), AccessibilityStyle { display_none: false, visibility_hidden: Some(true) }),
        (by_id(&dom, "vis"), AccessibilityStyle { display_none: false, visibility_hidden: Some(false) }),
    ]);
    let lines: Vec<_> = layout(&dom, &styles, 80).into_iter().map(|l| l.text).collect();
    assert_eq!(lines, ["a", "", "d"]);
}

#[test]
fn link_cells_record_the_link() {
    let dom = parse_html(r#"<p>go <a id=l href="/x">here now</a>!</p>"#);
    let line = &layout(&dom, &HashMap::new(), 80)[0];
    let l = Some(by_id(&dom, "l"));
    assert_eq!(line.text, "go here now!");
    assert_eq!(line.links, [None, None, None, l, l, l, l, l, l, l, l, None]);
}

#[test]
fn buttons_are_clickable() {
    let dom = parse_html(r#"<p>x <button id=b>more</button></p>"#);
    let line = &layout(&dom, &HashMap::new(), 80)[0];
    let b = Some(by_id(&dom, "b"));
    assert_eq!(line.text, "x more");
    assert_eq!(line.links, [None, None, b, b, b, b]);
}

#[test]
fn lists_get_markers_and_indent() {
    assert_eq!(
        text("<ul><li>apple pie</li><li><p>pear</p><ol><li>one</li><li>two</li></ol></li></ul>", 9),
        ["• apple", "  pie", "• pear", "  1. one", "  2. two"]
    );
}

#[test]
fn pre_keeps_spacing() {
    assert_eq!(text("<p>x</p><pre>a  b\n\n\tc</pre>", 80), ["x", "", "a  b", "", "        c"]);
}

#[test]
fn tables_become_column_grids() {
    let t = "<table><tr><th>Name</th><th>Size</th></tr><tr><td>a.zip</td><td>10 MB</td></tr></table>";
    assert_eq!(text(t, 80), ["Name  Size", "a.zip 10 MB"]);
}

#[test]
fn narrow_tables_wrap_the_widest_column() {
    assert_eq!(text("<table><tr><td>aaaa bbbb</td><td>cc</td></tr></table>", 8), ["aaaa  cc", "bbbb"]);
}

#[test]
fn closed_details_show_only_a_clickable_summary() {
    let html = |open| format!("<details {open} id=d><summary id=s>Assets</summary><a href=x>file.zip</a></details>");
    assert_eq!(text(&html(""), 80), ["▸ Assets"]);
    assert_eq!(text(&html("open"), 80), ["▾ Assets", "file.zip"]);
    let dom = parse_html(&html(""));
    assert!(layout(&dom, &HashMap::new(), 80)[0].links.iter().all(|&l| l == Some(by_id(&dom, "s"))));
}
