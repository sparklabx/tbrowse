//! DOM → terminal lines, directly in cells. CSS sizes, grid and floats are ignored; flex
//! rows of one-line items are joined.
use obscura_dom::{DomTree, NodeId};
use obscura_js::runtime::AccessibilityStyle;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub bold: bool,
    /// One entry per terminal cell: the link (or other clickable) under it.
    pub links: Vec<Option<NodeId>>,
    /// `id`s and `<a name>`s of the elements that start on this line (`#section` jump targets).
    pub anchors: Vec<String>,
}

/// A field the reader edits in the bottom line. Checkboxes, radios and buttons have none: they just click.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    Text(String),
    Password(String),
    /// (text, value) of each option and the selected one.
    Select {
        options: Vec<(String, String)>,
        selected: usize,
    },
}

fn attr(dom: &DomTree, id: NodeId, name: &str) -> Option<String> {
    dom.with_node(id, |n| n.get_attribute(name).map(str::to_string))
        .flatten()
}

fn tag_of(dom: &DomTree, id: NodeId) -> String {
    dom.with_node(id, |n| n.as_element().map(|q| q.local.to_string()))
        .flatten()
        .unwrap_or_default()
}

/// The live value (set by scripts or the reader) wins over the `value` attribute.
fn value_of(dom: &DomTree, id: NodeId) -> String {
    dom.form_control_state(id)
        .and_then(|s| s.value)
        .or_else(|| attr(dom, id, "value"))
        .unwrap_or_default()
}

pub fn field(dom: &DomTree, id: NodeId) -> Option<Field> {
    match tag_of(dom, id).as_str() {
        "select" => {
            let opts: Vec<NodeId> = dom
                .descendants(id)
                .into_iter()
                .filter(|&o| tag_of(dom, o) == "option")
                .collect();
            let options = opts
                .iter()
                .map(|&o| {
                    let text = dom
                        .text_content(o)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    (text.clone(), attr(dom, o, "value").unwrap_or(text))
                })
                .collect();
            let selected = opts
                .iter()
                .position(|&o| attr(dom, o, "selected").is_some())
                .unwrap_or(0);
            Some(Field::Select { options, selected })
        }
        "input" => match input_type(dom, id).as_str() {
            "checkbox" | "radio" | "submit" | "button" | "reset" | "image" | "hidden" => None,
            "password" => Some(Field::Password(value_of(dom, id))),
            _ => Some(Field::Text(value_of(dom, id))),
        },
        _ => None,
    }
}

fn input_type(dom: &DomTree, id: NodeId) -> String {
    attr(dom, id, "type")
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// `s` cut or padded with `_` to `n` cells.
fn fit(s: &str, n: usize) -> String {
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > n {
            break;
        }
        out.push(c);
        w += cw;
    }
    out + &"_".repeat(n - w)
}

pub fn layout(
    dom: &DomTree,
    styles: &HashMap<NodeId, AccessibilityStyle>,
    width: usize,
) -> Vec<Line> {
    let mut l = Layout::new(dom, styles, width);
    l.walk(dom.document(), false);
    l.flush();
    l.lines
}

struct Layout<'a> {
    dom: &'a DomTree,
    styles: &'a HashMap<NodeId, AccessibilityStyle>,
    width: usize,
    lines: Vec<Line>,
    cur: Line,
    space: bool,
    blank: bool,
    heading: usize,
    link: Option<NodeId>,
    indent: usize,
    /// list marker waiting for the item's first character
    marker: Option<String>,
    /// open lists: Some(next number) for <ol>, None for <ul>
    lists: Vec<Option<usize>>,
    pre: usize,
    details_open: bool,
    /// flex items already measured on one endless line (shared by all sub-layouts): nested
    /// rows would otherwise be re-measured at every level
    items: Rc<RefCell<HashMap<NodeId, Item>>>,
    /// anchors seen but not yet placed: they go on the next line that gets content
    anchors: Vec<String>,
}

#[derive(Clone)]
enum Item {
    Empty,
    One(Line),
    Many,
}

const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "dialog",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tr",
    "ul",
];
const SPACED: &[&str] = &[
    "blockquote",
    "dl",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ol",
    "p",
    "pre",
    "table",
    "ul",
];
const SKIP: &[&str] = &[
    "head", "script", "style", "template", "noscript", "svg", "iframe", "object",
];

impl<'a> Layout<'a> {
    fn new(
        dom: &'a DomTree,
        styles: &'a HashMap<NodeId, AccessibilityStyle>,
        width: usize,
    ) -> Self {
        Layout {
            dom,
            styles,
            width: width.max(1),
            lines: vec![],
            cur: Line::default(),
            space: false,
            blank: false,
            heading: 0,
            link: None,
            indent: 0,
            marker: None,
            lists: vec![],
            pre: 0,
            details_open: false,
            items: Default::default(),
            anchors: vec![],
        }
    }

    fn tag(&self, id: NodeId) -> String {
        self.dom
            .with_node(id, |n| n.as_element().map(|q| q.local.to_string()))
            .flatten()
            .unwrap_or_default()
    }

    fn shown(&self, id: NodeId) -> bool {
        !self.styles.get(&id).is_some_and(|s| s.display_none)
    }

    fn walk(&mut self, id: NodeId, hidden: bool) {
        let Some((tag, text, href, open, anchors)) = self.dom.with_node(id, |n| {
            let has = |a| n.get_attribute(a).is_some();
            let tag = n.as_element().map(|q| q.local.to_string());
            let anchors: Vec<String> = [
                "id",
                if tag.as_deref() == Some("a") {
                    "name"
                } else {
                    ""
                },
            ]
            .into_iter()
            .filter_map(|a| n.get_attribute(a))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect();
            (
                tag,
                n.text_content_of_text_node().map(str::to_string),
                has("href"),
                has("open"),
                anchors,
            )
        }) else {
            return;
        };
        if let Some(t) = text {
            if !hidden {
                self.text(&t)
            }
            return;
        }
        let tag = tag.unwrap_or_default();
        if SKIP.contains(&tag.as_str()) {
            return;
        }
        let style = self.styles.get(&id);
        if style.is_some_and(|s| s.display_none) {
            return;
        }
        let hidden = style.and_then(|s| s.visibility_hidden).unwrap_or(hidden);
        self.anchors.extend(anchors);
        if matches!(tag.as_str(), "input" | "select") {
            if !hidden {
                self.control(id)
            }
            return;
        }

        // computed display wins; the tag list is only the fallback when there is no style
        let block = style.map_or_else(|| BLOCK.contains(&tag.as_str()), |s| !s.inline);
        // lists stay tight: no blank lines inside them
        let spaced = SPACED.contains(&tag.as_str()) && self.lists.is_empty();
        let heading = matches!(tag.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
        if block {
            self.flush()
        }
        if spaced {
            self.blank = true
        }
        if tag == "br" {
            self.flush_force();
            return;
        }
        if tag == "table" {
            self.table(id, hidden);
            self.blank |= spaced;
            return;
        }
        let saved_link = self.link;
        if (tag == "a" && href) || tag == "button" {
            self.link = Some(id)
        }
        self.heading += heading as usize;
        self.pre += (tag == "pre") as usize;
        let list = matches!(tag.as_str(), "ul" | "ol");
        if list {
            self.lists.push((tag == "ol").then_some(1))
        }
        let mut marker_width = 0;
        if tag == "li" {
            let m = match self.lists.last_mut() {
                Some(Some(n)) => {
                    *n += 1;
                    format!("{}. ", *n - 1)
                }
                _ => "• ".to_string(),
            };
            marker_width = m.chars().count();
            self.indent += marker_width;
            self.marker = Some(m);
        }

        let mut children = self.dom.children(id);
        if tag == "details" {
            self.details_open = open;
            if !open {
                children.retain(|&c| self.tag(c) == "summary")
            }
        }
        if tag == "summary" {
            self.link = Some(id);
            self.push(if self.details_open { '▾' } else { '▸' });
            self.space = true;
        }

        if !style.is_some_and(|s| s.flex_row) || !self.flex_row(&children, hidden) {
            for c in children {
                self.walk(c, hidden)
            }
        }

        if tag == "li" {
            self.indent -= marker_width;
            self.marker = None;
        }
        if list {
            self.lists.pop();
        }
        self.pre -= (tag == "pre") as usize;
        self.heading -= heading as usize;
        self.link = saved_link;
        if block {
            self.flush()
        }
        if spaced {
            self.blank = true
        }
    }

    /// A form control as one clickable cell run: `[value___]`, `[x]`, `(*)`, `[ Search ]`, `[option ▾]`.
    fn control(&mut self, id: NodeId) {
        let a = |name| attr(self.dom, id, name).filter(|v| !v.is_empty());
        let text = match field(self.dom, id) {
            Some(f @ (Field::Text(_) | Field::Password(_))) => {
                let size = a("size")
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0)
                    .unwrap_or(20);
                let shown = match f {
                    Field::Password(v) => "*".repeat(v.chars().count()),
                    Field::Text(v) => v,
                    _ => unreachable!(),
                };
                format!(
                    "[{}]",
                    fit(&shown, size.min(self.width.saturating_sub(2)).max(1))
                )
            }
            Some(Field::Select { options, selected }) => {
                format!("[{} ▾]", options.get(selected).map_or("", |o| o.0.as_str()))
            }
            None => {
                let ty = input_type(self.dom, id);
                let checked = self
                    .dom
                    .form_control_checked(id)
                    .unwrap_or_else(|| attr(self.dom, id, "checked").is_some());
                match ty.as_str() {
                    "hidden" => return,
                    "checkbox" => (if checked { "[x]" } else { "[ ]" }).into(),
                    "radio" => (if checked { "(*)" } else { "( )" }).into(),
                    _ => {
                        let kind = if ty == "reset" { "Reset" } else { "Submit" };
                        let label = a("value")
                            .or_else(|| a("title"))
                            .or_else(|| a("alt"))
                            .unwrap_or_else(|| kind.into());
                        format!("[ {label} ]")
                    }
                }
            }
        };
        let saved = self.link;
        self.link = Some(id);
        self.word(&text);
        self.link = saved;
    }

    /// Flex row whose items each fit on one line: join them on the flow, two spaces apart,
    /// wrapping between items. Returns false (nothing emitted) if any item needs several lines.
    /// shortcut: source order, row-reverse and justify-content ignored.
    fn flex_row(&mut self, children: &[NodeId], hidden: bool) -> bool {
        let items: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|&c| {
                self.dom
                    .with_node(c, |n| {
                        n.is_element()
                            || n.text_content_of_text_node()
                                .is_some_and(|t| !t.trim().is_empty())
                    })
                    .unwrap_or(false)
            })
            .collect();
        if items.len() < 2 {
            return false;
        }
        let mut cells = vec![];
        for c in items {
            let cached = self.items.borrow().get(&c).cloned();
            let item = cached.unwrap_or_else(|| {
                let mut l = Layout::new(self.dom, self.styles, 1 << 20);
                (l.link, l.heading, l.items) = (self.link, self.heading, self.items.clone());
                l.walk(c, hidden);
                l.flush();
                let mut lines: Vec<Line> = l
                    .lines
                    .into_iter()
                    .filter(|x| !x.links.is_empty())
                    .collect();
                let item = match lines.len() {
                    0 => Item::Empty,
                    1 => Item::One(lines.remove(0)),
                    _ => Item::Many,
                };
                self.items.borrow_mut().insert(c, item.clone());
                item
            });
            match item {
                Item::Empty => {}
                Item::One(line) => cells.push(line),
                Item::Many => return false,
            }
        }
        let saved = self.link;
        for cell in cells {
            self.anchors.extend(cell.anchors);
            if !self.cur.links.is_empty() {
                if self.cur.links.len() + 2 + cell.links.len() <= self.width {
                    self.link = None;
                    self.push(' ');
                    self.push(' ');
                } else {
                    self.flush();
                }
            }
            let mut pos = 0;
            for ch in cell.text.chars() {
                let w = ch.width().unwrap_or(0);
                if self.cur.links.len() + w > self.width {
                    self.flush()
                }
                self.link = cell.links.get(pos).copied().flatten();
                self.push(ch);
                pos += w;
            }
            self.cur.bold |= cell.bold;
        }
        self.link = saved;
        self.space = false;
        true
    }

    /// Column grid. shortcut: colspan/rowspan ignored, upgrade if real tables look broken.
    fn table(&mut self, table: NodeId, hidden: bool) {
        let mut rows = vec![];
        for c in self.dom.children(table) {
            match self.tag(c).as_str() {
                "tr" => rows.push(c),
                "thead" | "tbody" | "tfoot" if self.shown(c) => rows.extend(
                    self.dom
                        .children(c)
                        .into_iter()
                        .filter(|&r| self.tag(r) == "tr"),
                ),
                _ => {}
            }
        }
        let rows: Vec<Vec<NodeId>> = rows
            .into_iter()
            .filter(|&r| self.shown(r))
            .map(|r| {
                self.dom
                    .children(r)
                    .into_iter()
                    .filter(|&c| matches!(self.tag(c).as_str(), "td" | "th") && self.shown(c))
                    .collect()
            })
            .collect();
        let (dom, styles, link, items) = (self.dom, self.styles, self.link, self.items.clone());
        let cell = |c: NodeId, width: usize| {
            let mut l = Layout::new(dom, styles, width);
            l.link = link;
            l.items = items.clone();
            l.walk(c, hidden);
            l.flush();
            l.lines
        };
        let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut nat = vec![0; ncols];
        for row in &rows {
            for (j, &c) in row.iter().enumerate() {
                nat[j] = nat[j].max(
                    cell(c, 1 << 20)
                        .iter()
                        .map(|l| l.links.len())
                        .max()
                        .unwrap_or(0),
                );
            }
        }
        // too wide: narrow columns keep their width, wide ones share what's left
        let avail = self
            .width
            .saturating_sub(self.indent + ncols.saturating_sub(1))
            .max(ncols);
        let mut w = nat.clone();
        if nat.iter().sum::<usize>() > avail {
            let mut order: Vec<usize> = (0..ncols).collect();
            order.sort_by_key(|&j| nat[j]);
            let mut left = avail;
            for (k, &j) in order.iter().enumerate() {
                w[j] = nat[j].min(left / (ncols - k)).max(1);
                left = left.saturating_sub(w[j]);
            }
        }

        self.flush();
        for row in &rows {
            let cells: Vec<Vec<Line>> = row
                .iter()
                .enumerate()
                .map(|(j, &c)| cell(c, w[j]))
                .collect();
            for k in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
                let mut line = Line::default();
                for _ in 0..self.indent {
                    line.text.push(' ');
                    line.links.push(None)
                }
                for (j, c) in cells.iter().enumerate() {
                    if j > 0 {
                        line.text.push(' ');
                        line.links.push(None)
                    }
                    let start = line.links.len();
                    if let Some(l) = c.get(k) {
                        line.text.push_str(&l.text);
                        line.links.extend(&l.links);
                        line.bold |= l.bold;
                        line.anchors.extend(l.anchors.iter().cloned());
                    }
                    while line.links.len() < start + w[j] {
                        line.text.push(' ');
                        line.links.push(None)
                    }
                }
                while line.text.ends_with(' ') {
                    line.text.pop();
                    line.links.pop();
                }
                self.emit(line);
            }
        }
    }

    fn text(&mut self, s: &str) {
        if self.pre > 0 {
            for (i, part) in s.split('\n').enumerate() {
                if i > 0 {
                    self.flush_force()
                }
                for c in part.chars() {
                    if c != '\t' {
                        self.push(c);
                        continue;
                    }
                    self.push(' ');
                    while !self.cur.links.len().is_multiple_of(8) {
                        self.push(' ')
                    }
                }
            }
            return;
        }
        let mut words = s.split_whitespace().peekable();
        if words.peek().is_none() {
            self.space |= !s.is_empty();
            return;
        }
        self.space |= s.starts_with(char::is_whitespace);
        for w in words {
            self.word(w);
            self.space = true;
        }
        self.space = s.ends_with(char::is_whitespace);
    }

    fn word(&mut self, w: &str) {
        let wlen: usize = w.chars().map(|c| c.width().unwrap_or(0)).sum();
        if !self.cur.links.is_empty() && self.space {
            if self.cur.links.len() + 1 + wlen > self.width {
                self.flush()
            } else {
                // a space belongs to a link only between two of its words
                let link = self.link;
                if self.cur.links.last() != Some(&link) {
                    self.link = None
                }
                self.push(' ');
                self.link = link;
            }
        }
        for c in w.chars() {
            if self.cur.links.len() + c.width().unwrap_or(0) > self.width {
                self.flush()
            }
            self.push(c);
        }
        self.space = false;
    }

    fn push(&mut self, c: char) {
        self.cur.anchors.append(&mut self.anchors);
        if self.cur.links.is_empty() {
            self.blank_if_pending();
            let marker = self.marker.take().unwrap_or_default();
            for _ in 0..self.indent - marker.chars().count() {
                self.put(' ', None)
            }
            for m in marker.chars() {
                self.put(m, None)
            }
        }
        self.cur.bold |= self.heading > 0;
        self.put(c, self.link);
    }

    fn put(&mut self, c: char, link: Option<NodeId>) {
        self.cur.text.push(c);
        for _ in 0..c.width().unwrap_or(0) {
            self.cur.links.push(link)
        }
    }

    fn blank_if_pending(&mut self) {
        if self.blank && self.lines.last().is_some_and(|l| !l.text.is_empty()) {
            self.lines.push(Line::default())
        }
        self.blank = false;
    }

    fn emit(&mut self, mut line: Line) {
        self.blank_if_pending();
        line.anchors.splice(0..0, self.anchors.drain(..));
        self.lines.push(line);
    }

    fn flush(&mut self) {
        if !self.cur.links.is_empty() {
            self.flush_force()
        }
        self.space = false;
    }

    fn flush_force(&mut self) {
        self.lines.push(std::mem::take(&mut self.cur));
        self.space = false;
    }
}
