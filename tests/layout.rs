use obscura_dom::tree_sink::parse_html;
use std::collections::HashMap;
use tbrowse::layout::layout;

fn text(html: &str, width: usize) -> Vec<String> {
    let dom = parse_html(html);
    layout(&dom, &HashMap::new(), width)
        .into_iter()
        .map(|l| l.text)
        .collect()
}

#[test]
fn blocks_start_lines_and_text_wraps() {
    assert_eq!(
        text(
            "<h1>Title</h1><p>one two three four</p><div>x <b>bold</b> y</div>",
            9
        ),
        ["Title", "", "one two", "three", "four", "", "x bold y"]
    );
}

fn by_id(dom: &obscura_dom::DomTree, id: &str) -> obscura_dom::NodeId {
    dom.descendants(dom.document())
        .into_iter()
        .find(|&n| {
            dom.with_node(n, |n| n.get_attribute("id") == Some(id))
                .unwrap()
        })
        .unwrap()
}

#[test]
fn hidden_elements_are_skipped() {
    use obscura_js::runtime::AccessibilityStyle;
    let dom = parse_html(r#"<p>a</p><p id=gone>b</p><div id=inv>c <span id=vis>d</span></div>"#);
    let styles = HashMap::from([
        (
            by_id(&dom, "gone"),
            AccessibilityStyle {
                display_none: true,
                visibility_hidden: None,
                ..Default::default()
            },
        ),
        (
            by_id(&dom, "inv"),
            AccessibilityStyle {
                display_none: false,
                visibility_hidden: Some(true),
                ..Default::default()
            },
        ),
        (
            by_id(&dom, "vis"),
            AccessibilityStyle {
                display_none: false,
                visibility_hidden: Some(false),
                ..Default::default()
            },
        ),
    ]);
    let lines: Vec<_> = layout(&dom, &styles, 80)
        .into_iter()
        .map(|l| l.text)
        .collect();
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
        text(
            "<ul><li>apple pie</li><li><p>pear</p><ol><li>one</li><li>two</li></ol></li></ul>",
            9
        ),
        ["• apple", "  pie", "• pear", "  1. one", "  2. two"]
    );
}

#[test]
fn pre_keeps_spacing() {
    assert_eq!(
        text("<p>x</p><pre>a  b\n\n\tc</pre>", 80),
        ["x", "", "a  b", "", "        c"]
    );
}

#[test]
fn tables_become_column_grids() {
    let t =
        "<table><tr><th>Name</th><th>Size</th></tr><tr><td>a.zip</td><td>10 MB</td></tr></table>";
    assert_eq!(text(t, 80), ["Name  Size", "a.zip 10 MB"]);
}

#[test]
fn narrow_tables_wrap_the_widest_column() {
    assert_eq!(
        text("<table><tr><td>aaaa bbbb</td><td>cc</td></tr></table>", 8),
        ["aaaa  cc", "bbbb"]
    );
}

#[test]
fn closed_details_show_only_a_clickable_summary() {
    let html = |open| {
        format!(
            "<details {open} id=d><summary id=s>Assets</summary><a href=x>file.zip</a></details>"
        )
    };
    assert_eq!(text(&html(""), 80), ["▸ Assets"]);
    assert_eq!(text(&html("open"), 80), ["▾ Assets", "file.zip"]);
    let dom = parse_html(&html(""));
    assert!(layout(&dom, &HashMap::new(), 80)[0]
        .links
        .iter()
        .all(|&l| l == Some(by_id(&dom, "s"))));
}

/// Lines for `html` where each `(id, inline, flex_row)` gets a computed style.
fn styled(
    html: &str,
    spec: &[(&str, bool, bool)],
    width: usize,
) -> (obscura_dom::DomTree, Vec<tbrowse::layout::Line>) {
    use obscura_js::runtime::AccessibilityStyle;
    let dom = parse_html(html);
    let styles = spec
        .iter()
        .map(|&(id, inline, flex_row)| {
            (
                by_id(&dom, id),
                AccessibilityStyle {
                    inline,
                    flex_row,
                    ..Default::default()
                },
            )
        })
        .collect();
    let lines = layout(&dom, &styles, width);
    (dom, lines)
}

fn texts(lines: &[tbrowse::layout::Line]) -> Vec<&str> {
    lines.iter().map(|l| l.text.as_str()).collect()
}

#[test]
fn flex_row_of_one_line_items_joins() {
    let (_, l) = styled(
        "<div id=r><div>a.zip</div><div>2 MB</div><div>Jul 15</div></div>",
        &[("r", false, true)],
        80,
    );
    assert_eq!(texts(&l), ["a.zip  2 MB  Jul 15"]);
}

#[test]
fn flex_row_with_a_multi_line_item_stacks() {
    let (_, l) = styled(
        "<div id=r><div>a</div><div>b<br>c</div></div>",
        &[("r", false, true)],
        80,
    );
    assert_eq!(texts(&l), ["a", "b", "c"]);
}

#[test]
fn joined_row_wraps_at_item_boundaries() {
    let (_, l) = styled(
        "<div id=r><div>aaaa</div><div>bbbb</div><div>cccc</div></div>",
        &[("r", false, true)],
        11,
    );
    assert_eq!(texts(&l), ["aaaa  bbbb", "cccc"]);
    let (_, l) = styled(
        "<div id=r><div>a</div><div>bbbbbbbb</div></div>",
        &[("r", false, true)],
        5,
    );
    assert_eq!(texts(&l), ["a", "bbbbb", "bbb"]);
}

#[test]
fn computed_display_overrides_the_tag() {
    let (_, l) = styled(
        "<div>a<div id=i>b</div>c<span id=k>d</span>e</div>",
        &[("i", true, false), ("k", false, false)],
        80,
    );
    assert_eq!(texts(&l), ["abc", "d", "e"]);
}

#[test]
fn flex_column_stays_stacked() {
    let (_, l) = styled(
        "<div id=r><div>a</div><div>b</div></div>",
        &[("r", false, false)],
        80,
    );
    assert_eq!(texts(&l), ["a", "b"]);
}

#[test]
fn links_in_a_joined_row_keep_their_cells() {
    let (dom, l) = styled(
        r#"<div id=r><a id=x href=/x>ab</a><span id=s>cd</span><a id=y href=/y>e</a></div>"#,
        &[
            ("r", false, true),
            ("s", true, false),
            ("x", true, false),
            ("y", true, false),
        ],
        80,
    );
    let (x, y) = (Some(by_id(&dom, "x")), Some(by_id(&dom, "y")));
    assert_eq!(texts(&l), ["ab  cd  e"]);
    assert_eq!(l[0].links, [x, x, None, None, None, None, None, None, y]);
}

#[test]
fn anchors_land_on_the_line_where_the_element_starts() {
    let dom = parse_html(
        r#"<p>intro</p><h2 id=sec>Section</h2><p>one two <span id=mid>three</span></p>
        <a name=old></a><p>last</p><table><tr><td id=cell>x</td></tr></table>"#,
    );
    let anchors: Vec<Vec<String>> = layout(&dom, &HashMap::new(), 80)
        .into_iter()
        .map(|l| l.anchors)
        .collect();
    let at = |a: &str| anchors.iter().position(|v| v.iter().any(|x| x == a));
    assert_eq!(at("sec"), Some(2));
    assert_eq!(at("mid"), Some(4)); // mid-line: same line as the text before it
    assert_eq!(at("old"), Some(6)); // empty element: the next line with content
    assert_eq!(at("cell"), Some(8));
    assert_eq!(at("missing"), None);
}

// ---- form controls

fn field_lines(html: &str, width: usize) -> Vec<String> {
    text(html, width)
}

#[test]
fn text_inputs_show_value_padded_to_size() {
    assert_eq!(
        field_lines(
            r#"<input value="hi"> <input size=5 value="abcdefgh"> <input type=search>"#,
            80
        ),
        ["[hi__________________] [abcde] [____________________]"]
    );
    // capped to fit the line
    assert_eq!(field_lines(r#"<input size=50>"#, 12), ["[__________]"]);
}

#[test]
fn password_masks_and_hidden_is_skipped() {
    assert_eq!(
        field_lines(
            r#"<input type=password size=6 value="abc"><input type=hidden value="secret">"#,
            80
        ),
        ["[***___]"]
    );
}

#[test]
fn checkbox_and_radio_show_state() {
    assert_eq!(
        field_lines(
            r#"<input type=checkbox checked><input type=checkbox><input type=radio checked><input type=radio>"#,
            80
        ),
        ["[x][ ](*)( )"]
    );
}

#[test]
fn buttons_label_from_value_then_title_then_alt_then_default() {
    assert_eq!(
        field_lines(
            r#"<input type=submit value="Go"> <input type=submit value="" title="Search"> <input type=image alt="Pic"> <input type=submit> <input type=reset> <input type=button title="T">"#,
            80
        ),
        ["[ Go ] [ Search ] [ Pic ] [ Submit ] [ Reset ] [ T ]"]
    );
}

#[test]
fn select_shows_the_selected_option() {
    assert_eq!(
        field_lines(
            r#"<select><option>one</option><option selected> two  x </option></select>"#,
            80
        ),
        ["[two x ▾]"]
    );
    assert_eq!(
        field_lines(
            r#"<select><option>one</option><option>two</option></select>"#,
            80
        ),
        ["[one ▾]"]
    );
}

#[test]
fn live_form_state_beats_attributes_and_cells_are_clickable() {
    let dom = parse_html(r#"<input id=a value="old"><input id=c type=checkbox checked>"#);
    let (a, c) = (by_id(&dom, "a"), by_id(&dom, "c"));
    dom.update_form_control_state(a, |s| s.value = Some("new".into()));
    dom.update_form_control_state(c, |s| s.checked = Some(false));
    let line = &layout(&dom, &HashMap::new(), 80)[0];
    assert_eq!(line.text, "[new_________________][ ]");
    assert_eq!(line.links[1], Some(a));
    assert_eq!(line.links[22], Some(c));
    assert_eq!(
        line.links[0..22].iter().filter(|l| **l == Some(a)).count(),
        22
    );
}
