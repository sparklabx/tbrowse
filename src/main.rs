//! tbrowse UI thread: keys, mouse and drawing. The engine thread does everything else.
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{
    self, Event as Term, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::style::{Attribute, Color, Stylize};
use crossterm::{cursor, execute, queue, terminal};
use obscura_dom::NodeId;
use std::collections::HashMap;
use std::io::{stdout, Write};
use std::time::Duration;
use tbrowse::edit::Edit;
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::{Field, Line};
use tbrowse::search::{find, Match};
use unicode_width::UnicodeWidthChar;

const HELP: &str = "o/O go  / find  Tab/Enter links+fields  h/l back/forward  y copy  ? help  Esc cancel  Ctrl+Q quit";

/// The full-screen `?` help; the same keys as the table in docs/design.md.
const HELP_PAGE: &[&str] = &[
    "tbrowse keys",
    "",
    "q / Ctrl+Q            Quit",
    "o                     Go to a URL or file (empty line)",
    "O                     Go to a URL or file (starts with the current URL)",
    "r                     Redraw from the current DOM",
    "h / Left / Backspace  Back",
    "l / Right             Forward",
    "j / Down, k / Up      Scroll 1 line",
    "d / u                 Scroll half a screen down / up",
    "g / G, Home / End     Top / bottom",
    "w / b                 Select next / previous link or field",
    "Tab / Shift+Tab       Same as w / b",
    "< / >                 Select the first / last link or field on screen",
    "Enter                 Open the selected link, edit the selected field, toggle a checkbox",
    "Esc                   Cancel a load, close an edit line, clear search highlights",
    "/                     Find in the page",
    "n / N                 Next / previous match",
    "y                     Copy the selected link's URL",
    "Y                     Copy the page URL",
    "?                     This help",
    "",
    "Mouse: the wheel scrolls, a click opens a link or field, Shift+drag selects text.",
    "",
    "In a field's edit line",
    "Enter                 Submit the form",
    "Tab                   Keep the text and select the next link or field",
    "Esc                   Cancel",
    "In a select list: j/k or Up/Down move, Enter picks, Esc cancels.",
    "",
    "Any key closes this help.",
];

/// The bottom edit line: `o`/`O` (go to), `/` (find), Save as (every download asks first, and again when the reader said n to an overwrite),
/// or a text field (`field`: its node and kind).
struct Prompt {
    search: bool,
    save: bool,
    field: Option<(NodeId, Field)>,
    edit: Edit,
}

/// The full-screen option list of a select: its node, the options and the cursor.
struct Select {
    nid: NodeId,
    options: Vec<(String, String)>,
    at: usize,
}

struct Ui {
    engine: Engine,
    lines: Vec<Line>,
    /// Absolute URL of each link in `lines`.
    links: HashMap<NodeId, String>,
    /// The text fields and selects in `lines`.
    fields: HashMap<NodeId, Field>,
    url: String,
    top: usize,
    focus: Option<NodeId>,
    /// The lines on screen are an early render; its link ids aren't in the real DOM.
    early: bool,
    /// A page is loading (or a click was just sent): link clicks open by URL, other clicks wait.
    loading: bool,
    status: String,
    prompt: Option<Prompt>,
    /// The file a download would replace, while the reader answers "Overwrite? y/n".
    exists: Option<String>,
    /// Answering "Resend form? (y/n)": only y, n and Esc count.
    resend: bool,
    /// Search matches in `lines` and the one jumped to last; cleared with the next page.
    query: String,
    matches: Vec<Match>,
    current: usize,
    help: bool,
    select: Option<Select>,
    drawn: Vec<String>,
    size: (u16, u16),
}

fn main() -> std::io::Result<()> {
    let start = std::env::args().nth(1);
    let size = terminal::size()?;
    let engine = Engine::spawn(size.0 as usize);
    let mut ui = Ui {
        engine,
        lines: vec![],
        links: HashMap::new(),
        fields: HashMap::new(),
        url: String::new(),
        top: 0,
        focus: None,
        early: false,
        loading: false,
        status: HELP.into(),
        prompt: None,
        exists: None,
        resend: false,
        query: String::new(),
        matches: vec![],
        current: 0,
        help: false,
        select: None,
        drawn: vec![],
        size,
    };
    match start {
        Some(u) => {
            if let Some(c) = command(&u) {
                ui.engine.send(c)
            }
        }
        None => {
            ui.prompt = Some(Prompt {
                search: false,
                save: false,
                field: None,
                edit: Edit::default(),
            })
        }
    }
    terminal::enable_raw_mode()?;
    execute!(
        stdout(),
        terminal::EnterAlternateScreen,
        event::EnableMouseCapture,
        cursor::Hide
    )?;
    let r = ui.run();
    execute!(
        stdout(),
        event::DisableMouseCapture,
        terminal::LeaveAlternateScreen,
        cursor::Show
    )?;
    terminal::disable_raw_mode()?;
    r
}

/// What the address bar asks for, like Chrome: a leading `?` forces a search (nothing after it: no request);
/// a URL or an existing path opens; text with whitespace, or without a `.` (other than `localhost[:port]`), searches;
/// anything else gets https.
fn command(input: &str) -> Option<Cmd> {
    let input = input.trim();
    if let Some(q) = input.strip_prefix('?') {
        let q = q.trim();
        return (!q.is_empty()).then(|| Cmd::Search(q.into()));
    }
    if input.contains("://") || input.starts_with("about:") {
        return Some(Cmd::Open(input.into()));
    }
    if let Ok(p) = std::fs::canonicalize(input) {
        return Some(Cmd::Open(format!("file://{}", p.display())));
    }
    let local = input == "localhost"
        || input
            .strip_prefix("localhost:")
            .is_some_and(|p| p.parse::<u16>().is_ok());
    if input.is_empty() {
        return None;
    }
    if input.contains(char::is_whitespace) || !(input.contains('.') || local) {
        return Some(Cmd::Search(input.into()));
    }
    Some(Cmd::Open(format!("https://{input}")))
}

/// The links and fields in reading order as `(line, node)`, each once, at its first line.
fn link_list(lines: &[Line]) -> Vec<(usize, NodeId)> {
    let mut links: Vec<(usize, NodeId)> = vec![];
    for (i, l) in lines.iter().enumerate() {
        for &n in l.links.iter().flatten() {
            if !links.iter().any(|&(_, m)| m == n) {
                links.push((i, n))
            }
        }
    }
    links
}

/// Index of the first (or `last`) link whose line is in `top..top + rows`.
fn visible_link(links: &[(usize, NodeId)], top: usize, rows: usize, last: bool) -> Option<usize> {
    let on = |&(i, _): &(usize, NodeId)| (top..top + rows).contains(&i);
    if last {
        links.iter().rposition(on)
    } else {
        links.iter().position(on)
    }
}

/// The longest tail of `s` that fits `w` cells.
fn clip_left(s: &str, w: usize) -> String {
    s.chars()
        .rev()
        .scan(0, |n, c| {
            *n += c.width().unwrap_or(0);
            (*n <= w).then_some(c)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// The longest head of `s` that fits `w` cells.
fn clip_right(s: &str, w: usize) -> String {
    s.chars()
        .scan(0, |n, c| {
            *n += c.width().unwrap_or(0);
            (*n <= w).then_some(c)
        })
        .collect()
}

/// Row `row` of the select list on a screen `h` rows high: a header, then the page of options holding the cursor.
fn select_row(s: &Select, row: usize, h: usize) -> String {
    if row == 0 {
        return "Pick an option: j/k or Up/Down move, Enter picks, Esc cancels".into();
    }
    let per = h.saturating_sub(1).max(1);
    let i = s.at / per * per + row - 1;
    match s.options.get(i) {
        Some((text, _)) => format!("{} {text}", if i == s.at { '>' } else { ' ' }),
        None => String::new(),
    }
}

fn text_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

impl Ui {
    fn run(&mut self) -> std::io::Result<()> {
        loop {
            self.draw()?;
            if event::poll(Duration::from_millis(50))? {
                let quit = match event::read()? {
                    Term::Key(k) if k.kind != event::KeyEventKind::Release => self.key(k),
                    Term::Mouse(m) if !self.help && self.select.is_none() => {
                        match m.kind {
                            MouseEventKind::ScrollDown => self.scroll_by(3),
                            MouseEventKind::ScrollUp => self.scroll_by(-3),
                            MouseEventKind::Down(MouseButton::Left)
                                if (m.row as usize) < self.rows() =>
                            {
                                let link = self
                                    .lines
                                    .get(self.top + m.row as usize)
                                    .and_then(|l| l.links.get(m.column as usize))
                                    .copied()
                                    .flatten();
                                if let Some(nid) = link {
                                    self.activate(nid)
                                }
                            }
                            _ => {}
                        }
                        false
                    }
                    Term::Resize(w, h) => {
                        self.size = (w, h);
                        self.drawn.clear();
                        self.engine.send(Cmd::Resize(w as usize));
                        false
                    }
                    _ => false,
                };
                if quit {
                    return Ok(());
                }
            }
            while let Ok(ev) = self.engine.events.try_recv() {
                match ev {
                    Event::Loading(url) => {
                        self.loading = true;
                        self.exists = None;
                        if self.prompt.as_ref().is_some_and(|p| p.save) {
                            self.prompt = None
                        }
                        self.status = format!("loading {url} … (Esc cancels)");
                    }
                    Event::Page {
                        url,
                        title,
                        lines,
                        links,
                        fields,
                        early,
                        top,
                    } => {
                        if url != self.url {
                            self.top = 0;
                            self.focus = None
                        }
                        if self.early {
                            self.focus = None
                        }
                        self.early = early;
                        if !early {
                            self.loading = false
                        }
                        self.status = if title.is_empty() {
                            url.clone()
                        } else {
                            format!("{title} — {url}")
                        };
                        self.url = url;
                        self.lines = lines;
                        self.links = links;
                        self.fields = fields;
                        self.matches.clear();
                        match top {
                            Some(t) => self.set_top(t),
                            None => self.scroll_by(0),
                        }
                    }
                    Event::Scroll(t) => self.set_top(t),
                    Event::Updated => self.status = "page updated — r".into(),
                    Event::Error(e) => {
                        self.loading = false;
                        self.status = e;
                    }
                    Event::Downloading(s) => self.status = s,
                    Event::Saved(s) => {
                        self.loading = false;
                        self.status = s;
                    }
                    Event::SaveAs(path) => {
                        self.prompt = Some(Prompt {
                            search: false,
                            save: true,
                            field: None,
                            edit: Edit::new(path),
                        })
                    }
                    Event::Resend => {
                        self.resend = true;
                        self.status = "Resend form? (y/n)".into();
                    }
                    Event::Exists(path) => {
                        self.status = format!("{path} exists. Overwrite? y/n");
                        self.exists = Some(path);
                    }
                }
            }
        }
    }

    /// Returns true to quit.
    fn key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('q') {
            return true;
        }
        if self.help {
            self.help = false;
            return false;
        }
        if self.resend {
            match k.code {
                KeyCode::Char('y') => {
                    self.resend = false;
                    self.engine.send(Cmd::Resend);
                }
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.resend = false;
                    self.status = "cached copy — r to resend".into();
                }
                _ => {}
            }
            return false;
        }
        if let Some(s) = &mut self.select {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => s.at = (s.at + 1).min(s.options.len() - 1),
                KeyCode::Up | KeyCode::Char('k') => s.at = s.at.saturating_sub(1),
                KeyCode::Enter => {
                    let s = self.select.take().unwrap();
                    self.fill(s.nid, s.options[s.at].1.clone(), false);
                }
                KeyCode::Esc => self.select = None,
                _ => {}
            }
            return false;
        }
        if let Some(path) = self.exists.clone() {
            match k.code {
                KeyCode::Char('y') => {
                    self.exists = None;
                    self.engine.send(Cmd::Save {
                        path,
                        overwrite: true,
                    });
                }
                KeyCode::Char('n') => {
                    self.exists = None;
                    self.prompt = Some(Prompt {
                        search: false,
                        save: true,
                        field: None,
                        edit: Edit::new(path),
                    });
                }
                KeyCode::Esc => {
                    self.exists = None;
                    self.engine.send(Cmd::Cancel);
                }
                _ => {}
            }
            return false;
        }
        if let Some(p) = &mut self.prompt {
            match (k.code, &p.field) {
                (KeyCode::Enter | KeyCode::Tab, Some(_)) => {
                    let submit = k.code == KeyCode::Enter;
                    let p = self.prompt.take().unwrap();
                    let (nid, was) = p.field.unwrap();
                    // Chrome fires `change` only when the text changed
                    if submit
                        || !matches!(&was, Field::Text(v) | Field::Password(v) if *v == p.edit.text)
                    {
                        self.fill(nid, p.edit.text, submit);
                    }
                    if !submit {
                        self.cycle(1)
                    }
                }
                (KeyCode::Enter, _) => {
                    let p = self.prompt.take().unwrap();
                    if p.save {
                        self.engine.send(Cmd::Save {
                            path: p.edit.text,
                            overwrite: false,
                        });
                    } else if p.search {
                        self.search(p.edit.text);
                    } else {
                        match command(&p.edit.text) {
                            Some(Cmd::Open(url)) if url.ends_with("://") => {}
                            Some(c) => self.engine.send(c),
                            None => {}
                        }
                    }
                }
                (KeyCode::Esc, _) => {
                    // the engine is waiting for a Save as answer
                    if p.save {
                        self.engine.send(Cmd::Cancel)
                    }
                    self.prompt = None;
                }
                _ => {
                    p.edit.key(k);
                }
            }
            return false;
        }
        match k.code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc => {
                self.matches.clear(); // the query stays, so `n` brings them back (like less)
                self.engine.send(Cmd::Cancel);
            }
            KeyCode::Char('o') => {
                self.prompt = Some(Prompt {
                    search: false,
                    save: false,
                    field: None,
                    edit: Edit::default(),
                })
            }
            KeyCode::Char('O') => {
                self.prompt = Some(Prompt {
                    search: false,
                    save: false,
                    field: None,
                    edit: Edit::new(self.url.clone()),
                })
            }
            KeyCode::Char('/') => {
                self.prompt = Some(Prompt {
                    search: true,
                    save: false,
                    field: None,
                    edit: Edit::default(),
                })
            }
            KeyCode::Char('n') => self.step(1),
            KeyCode::Char('N') => self.step(-1),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('y') => self.copy_link(),
            KeyCode::Char('Y') => self.copy_page(),
            KeyCode::Char('r') => self.engine.send(Cmd::Redraw),
            KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => self.engine.send(Cmd::Back),
            KeyCode::Right | KeyCode::Char('l') => self.engine.send(Cmd::Forward),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Char('d') => self.scroll_by((self.rows() / 2) as isize),
            KeyCode::Char('u') => self.scroll_by(-((self.rows() / 2) as isize)),
            KeyCode::Home | KeyCode::Char('g') => self.scroll_to(0),
            KeyCode::End | KeyCode::Char('G') => self.scroll_to(self.lines.len()),
            KeyCode::Tab | KeyCode::Char('w') => self.cycle(1),
            KeyCode::BackTab | KeyCode::Char('b') => self.cycle(-1),
            KeyCode::Char('<') => self.select_visible(false),
            KeyCode::Char('>') => self.select_visible(true),
            KeyCode::Enter => {
                if let Some(nid) = self.focus {
                    self.activate(nid)
                }
            }
            _ => {}
        }
        false
    }

    /// Select and open what the reader clicked (or pressed Enter on). The link shows reversed and
    /// the status shows loading at once. During a load a link opens by URL, because the page's node ids
    /// are about to change; anything else has to wait.
    fn activate(&mut self, nid: NodeId) {
        self.focus = Some(nid);
        if let Some(f) = self.fields.get(&nid).cloned() {
            match f {
                _ if self.loading => self.status = "still loading — Esc first".into(),
                Field::Select { options, selected } => {
                    if !options.is_empty() {
                        self.select = Some(Select {
                            nid,
                            options,
                            at: selected,
                        })
                    }
                }
                Field::Text(ref v) | Field::Password(ref v) => {
                    self.prompt = Some(Prompt {
                        search: false,
                        save: false,
                        edit: Edit::new(v.clone()),
                        field: Some((nid, f)),
                    });
                }
            }
            return;
        }
        let href = self.links.get(&nid).cloned();
        match (self.loading, href) {
            (true, Some(href)) => {
                self.status = format!("loading {href} … (Esc cancels)");
                self.engine.send(Cmd::Open(href));
            }
            (true, None) => self.status = "still loading — Esc first".into(),
            (false, href) => {
                self.loading = true;
                self.status = format!(
                    "loading {}… (Esc cancels)",
                    href.map(|h| h + " ").unwrap_or_default()
                );
                self.engine.send(Cmd::Click(nid));
            }
        }
    }

    /// Commit a field's value; the engine sets it like the reader typed it, and with `submit` presses Enter in it.
    fn fill(&mut self, nid: NodeId, value: String, submit: bool) {
        if self.loading {
            self.status = "still loading — Esc first".into();
            return;
        }
        self.loading = true;
        self.status = if submit {
            "submitting… (Esc cancels)".into()
        } else {
            "updating… (Esc cancels)".into()
        };
        self.engine.send(Cmd::Fill { nid, value, submit });
    }

    fn copy(&mut self, text: String) {
        let _ = execute!(stdout(), CopyToClipboard::to_clipboard_from(&text));
        self.status = format!("copied {text}");
    }

    fn copy_link(&mut self) {
        if self.url.is_empty() {
            self.status = "no page".into()
        } else if let Some(href) = self.focus.and_then(|n| self.links.get(&n)).cloned() {
            self.copy(href)
        } else {
            self.status = "no link selected — Y copies the page URL".into()
        }
    }

    fn copy_page(&mut self) {
        if self.url.is_empty() {
            self.status = "no page".into()
        } else {
            self.copy(self.url.clone())
        }
    }

    /// Jump to the first match at or below the top line, wrapping to the start.
    fn search(&mut self, query: String) {
        self.query = query;
        self.matches = find(&self.lines, &self.query);
        self.current = self
            .matches
            .iter()
            .position(|m| m.line >= self.top)
            .unwrap_or(0);
        self.show_match();
    }

    /// `n` / `N`. Matches are gone after a new page or a redraw, so search again.
    fn step(&mut self, d: isize) {
        if self.matches.is_empty() {
            if !self.query.is_empty() {
                self.search(self.query.clone())
            }
            return;
        }
        self.current = (self.current as isize + d).rem_euclid(self.matches.len() as isize) as usize;
        self.show_match();
    }

    fn show_match(&mut self) {
        match self.matches.get(self.current) {
            Some(m) => {
                self.status = format!(
                    "/{}  [match {}/{}]",
                    self.query,
                    self.current + 1,
                    self.matches.len()
                );
                self.scroll_to(m.line);
            }
            None => self.status = format!("not found: {}", self.query),
        }
    }

    fn rows(&self) -> usize {
        self.size.1.saturating_sub(1).max(1) as usize
    }

    fn scroll_by(&mut self, d: isize) {
        self.scroll_to(self.top.saturating_add_signed(d))
    }

    fn scroll_to(&mut self, top: usize) {
        let top = top.min(self.lines.len().saturating_sub(self.rows()));
        if top != self.top {
            self.engine.send(Cmd::Scroll(top))
        }
        self.top = top;
    }

    /// The engine chose the top line (restored or an anchor); tell it where that really landed.
    fn set_top(&mut self, top: usize) {
        self.top = top.min(self.lines.len().saturating_sub(self.rows()));
        self.engine.send(Cmd::Scroll(self.top));
    }

    /// Tab/Shift+Tab through links in reading order, scrolling to the one picked.
    /// A focus that scrolled off screen counts as unset: restart from the visible links.
    fn cycle(&mut self, dir: isize) {
        let links = link_list(&self.lines);
        if links.is_empty() {
            return;
        }
        let (top, rows) = (self.top, self.rows());
        let focused = self
            .focus
            .and_then(|f| links.iter().position(|&(_, n)| n == f))
            .filter(|&p| (top..top + rows).contains(&links[p].0));
        let at = match focused {
            Some(p) => (p as isize + dir).rem_euclid(links.len() as isize) as usize,
            None => visible_link(&links, top, rows, dir < 0)
                .or_else(|| links.iter().position(|&(i, _)| i >= top))
                .unwrap_or(0),
        };
        let (line, nid) = links[at];
        self.focus = Some(nid);
        if line < self.top || line >= self.top + self.rows() {
            self.scroll_to(line.saturating_sub(self.rows() / 2))
        }
    }

    /// `<` / `>`: select the first / last link or field on screen, without scrolling.
    fn select_visible(&mut self, last: bool) {
        let links = link_list(&self.lines);
        if let Some(at) = visible_link(&links, self.top, self.rows(), last) {
            self.focus = Some(links[at].1)
        }
    }

    fn draw(&mut self) -> std::io::Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        self.drawn.resize(h, String::new());
        let mut out = stdout().lock();
        for row in 0..h {
            let s = if self.help {
                clip_right(HELP_PAGE.get(row).copied().unwrap_or(""), w)
            } else if let Some(sel) = &self.select {
                clip_right(&select_row(sel, row, h), w)
            } else if row + 1 == h {
                self.status_line(w)
            } else {
                let i = self.top + row;
                let first = self.matches.partition_point(|m| m.line < i);
                let hits: Vec<Match> = self.matches[first..]
                    .iter()
                    .take_while(|m| m.line == i)
                    .copied()
                    .collect();
                let cur = self.matches.get(self.current).copied();
                self.lines
                    .get(i)
                    .map(|l| self.styled(l, w, &hits, cur))
                    .unwrap_or_default()
            };
            if self.drawn[row] != s {
                queue!(
                    out,
                    cursor::MoveTo(0, row as u16),
                    terminal::Clear(terminal::ClearType::CurrentLine)
                )?;
                write!(out, "{s}")?;
                self.drawn[row] = s;
            }
        }
        out.flush()
    }

    fn status_line(&self, w: usize) -> String {
        if let Some(p) = &self.prompt {
            return self.prompt_line(p, w);
        }
        let text = format!(
            "{}  [{}/{}]",
            self.status,
            (self.top + 1).min(self.lines.len()),
            self.lines.len()
        );
        format!("{}", clip_left(&text, w).reverse())
    }

    /// The edit line on the normal background: bold label, block cursor.
    fn prompt_line(&self, p: &Prompt, w: usize) -> String {
        let shown = match &p.field {
            Some((_, Field::Password(_))) => "*".repeat(p.edit.text.chars().count()),
            _ => p.edit.text.clone(),
        };
        let chars: Vec<char> = shown.chars().collect();
        let label = match &p.field {
            Some(_) => "Field: ",
            None if p.search => "Find: ",
            None if p.save => "Save as: ",
            None => "Go to: ",
        };
        let before: String = chars[..p.edit.cursor].iter().collect();
        let at = chars.get(p.edit.cursor).copied().unwrap_or(' ');
        let after: String = chars.iter().skip(p.edit.cursor + 1).collect();
        let at_w = at.width().unwrap_or(1);
        // the label always shows; only the typed text scrolls
        let before = clip_left(&before, w.saturating_sub(label.len() + at_w));
        let after = clip_right(
            &after,
            w.saturating_sub(label.len() + text_width(&before) + at_w),
        );
        format!(
            "{}{before}{}{after}",
            label.bold(),
            at.to_string().reverse()
        )
    }

    /// One line in terminal styles: links underlined, the focused link reversed, search matches yellow (the current one reversed), headings bold.
    fn styled(&self, l: &Line, w: usize, hits: &[Match], cur: Option<Match>) -> String {
        let mut out = String::new();
        let (mut col, mut seg, mut seg_link, mut seg_hit) = (0, String::new(), None, None);
        let mut flush = |seg: &mut String, link: Option<NodeId>, hit: Option<bool>| {
            let mut s = std::mem::take(seg).stylize();
            if l.bold {
                s = s.attribute(Attribute::Bold)
            }
            if link.is_some() {
                s = s.attribute(Attribute::Underlined)
            }
            match hit {
                Some(true) => s = s.attribute(Attribute::Reverse),
                Some(false) => s = s.on(Color::Yellow).with(Color::Black),
                None => {}
            }
            if link.is_some() && link == self.focus {
                s = s.attribute(Attribute::Reverse)
            }
            out.push_str(&s.to_string());
        };
        for c in l.text.chars() {
            let cw = c.width().unwrap_or(0);
            if col + cw > w {
                break;
            }
            let link = l.links.get(col).copied().flatten();
            let hit = hits
                .iter()
                .find(|m| col >= m.start && col < m.end)
                .map(|&m| Some(m) == cur);
            if (link != seg_link || hit != seg_hit) && !seg.is_empty() {
                flush(&mut seg, seg_link, seg_hit)
            }
            (seg_link, seg_hit) = (link, hit);
            seg.push(c);
            col += cw;
        }
        if !seg.is_empty() {
            flush(&mut seg, seg_link, seg_hit)
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_open(i: &str, url: &str) -> bool {
        matches!(command(i), Some(Cmd::Open(u)) if u == url)
    }
    fn is_search(i: &str, q: &str) -> bool {
        matches!(command(i), Some(Cmd::Search(s)) if s == q)
    }

    #[test]
    fn address_bar_opens_urls_and_searches_the_rest() {
        assert!(is_open("example.com", "https://example.com"));
        assert!(is_open("localhost:8080", "https://localhost:8080"));
        assert!(is_open("https://x.y/z", "https://x.y/z"));
        assert!(is_open("about:blank", "about:blank"));
        assert!(is_search("rust programming", "rust programming"));
        assert!(is_search("rust", "rust"));
        assert!(is_search("?example.com", "example.com"));
        assert!(is_search("? spaced query", "spaced query"));
        assert!(command("?").is_none());
    }

    #[test]
    fn visible_links_are_picked_by_screen_position() {
        let line = |ids: &[u32]| Line {
            text: String::new(),
            bold: false,
            links: ids.iter().map(|&n| Some(NodeId::new(n))).collect(),
            anchors: vec![],
        };
        // lines 0..5 hold links 0..5; a screen of 2 rows at top 2 shows lines 2 and 3
        let lines: Vec<Line> = (0..5).map(|n| line(&[n])).collect();
        let links = link_list(&lines);
        assert_eq!(visible_link(&links, 2, 2, false), Some(2));
        assert_eq!(visible_link(&links, 2, 2, true), Some(3));
        assert_eq!(visible_link(&links, 9, 2, true), None);
    }
}
