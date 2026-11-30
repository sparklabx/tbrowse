//! tbrowse UI thread: keys, mouse and drawing. The engine thread does everything else.
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{self, Event as Term, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use crossterm::style::{Attribute, Stylize};
use crossterm::{cursor, execute, queue, terminal};
use obscura_dom::NodeId;
use std::collections::HashMap;
use std::io::{stdout, Write};
use std::time::Duration;
use tbrowse::edit::Edit;
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::Line;
use tbrowse::search::{find, Match};
use unicode_width::UnicodeWidthChar;

const HELP: &str = "g go  / find  Tab/Enter links  h/l back/forward  y copy  ? help  Esc cancel  Ctrl+Q quit";

/// The full-screen `?` help; the same keys as the table in docs/design.md.
const HELP_PAGE: &[&str] = &[
    "tbrowse keys",
    "",
    "q / Ctrl+Q            Quit",
    "g                     Go to a URL or file (starts with the current URL)",
    "r                     Redraw from the current DOM",
    "h / Left / Backspace  Back",
    "l / Right             Forward",
    "j / Down, k / Up      Scroll 1 line",
    "Space / PageDown      Scroll one screen down",
    "PageUp                Scroll one screen up",
    "Home / End            Top / bottom",
    "Tab / Shift+Tab       Select next / previous link or field",
    "Enter                 Open the selected link",
    "Esc                   Cancel a load, close an edit line, clear search highlights",
    "/                     Find in the page",
    "n / N                 Next / previous match",
    "y                     Copy the selected link's URL",
    "Y                     Copy the page URL",
    "?                     This help",
    "",
    "Mouse: the wheel scrolls, a click opens a link, Shift+drag selects text.",
    "",
    "Any key closes this help.",
];

/// The bottom edit line: `g` (go to), `/` (find), or Save as (every download asks first, and again when the reader said n to an overwrite).
struct Prompt {
    search: bool,
    save: bool,
    edit: Edit,
}

struct Ui {
    engine: Engine,
    lines: Vec<Line>,
    /// Absolute URL of each link in `lines`.
    links: HashMap<NodeId, String>,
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
    /// Search matches in `lines` and the one jumped to last; cleared with the next page.
    query: String,
    matches: Vec<Match>,
    current: usize,
    help: bool,
    drawn: Vec<String>,
    size: (u16, u16),
}

fn main() -> std::io::Result<()> {
    let start = std::env::args().nth(1);
    let size = terminal::size()?;
    let engine = Engine::spawn(size.0 as usize);
    let mut ui = Ui {
        engine, lines: vec![], links: HashMap::new(), url: String::new(), top: 0, focus: None, early: false, loading: false,
        status: HELP.into(), prompt: None, exists: None, query: String::new(), matches: vec![], current: 0, help: false, drawn: vec![], size,
    };
    match start {
        Some(u) => ui.engine.send(Cmd::Open(normalize(&u))),
        None => ui.prompt = Some(Prompt { search: false, save: false, edit: Edit::default() }),
    }
    terminal::enable_raw_mode()?;
    execute!(stdout(), terminal::EnterAlternateScreen, event::EnableMouseCapture, cursor::Hide)?;
    let r = ui.run();
    execute!(stdout(), event::DisableMouseCapture, terminal::LeaveAlternateScreen, cursor::Show)?;
    terminal::disable_raw_mode()?;
    r
}

/// A bare path opens a local file, anything else without a scheme gets https.
fn normalize(input: &str) -> String {
    let input = input.trim();
    if input.contains("://") || input.starts_with("about:") { return input.into() }
    match std::fs::canonicalize(input) {
        Ok(p) => format!("file://{}", p.display()),
        Err(_) => format!("https://{input}"),
    }
}

/// The longest tail of `s` that fits `w` cells.
fn clip_left(s: &str, w: usize) -> String {
    s.chars().rev().scan(0, |n, c| { *n += c.width().unwrap_or(0); (*n <= w).then_some(c) }).collect::<Vec<_>>().into_iter().rev().collect()
}

/// The longest head of `s` that fits `w` cells.
fn clip_right(s: &str, w: usize) -> String {
    s.chars().scan(0, |n, c| { *n += c.width().unwrap_or(0); (*n <= w).then_some(c) }).collect()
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
                    Term::Mouse(m) if !self.help => {
                        match m.kind {
                            MouseEventKind::ScrollDown => self.scroll_by(3),
                            MouseEventKind::ScrollUp => self.scroll_by(-3),
                            MouseEventKind::Down(MouseButton::Left) if (m.row as usize) < self.rows() => {
                                let link = self.lines.get(self.top + m.row as usize).and_then(|l| l.links.get(m.column as usize)).copied().flatten();
                                if let Some(nid) = link { self.activate(nid) }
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
                if quit { return Ok(()) }
            }
            while let Ok(ev) = self.engine.events.try_recv() {
                match ev {
                    Event::Loading(url) => {
                        self.loading = true;
                        self.exists = None;
                        if self.prompt.as_ref().is_some_and(|p| p.save) { self.prompt = None }
                        self.status = format!("loading {url} … (Esc cancels)");
                    }
                    Event::Page { url, title, lines, links, early, top } => {
                        if url != self.url { self.top = 0; self.focus = None }
                        if self.early { self.focus = None }
                        self.early = early;
                        if !early { self.loading = false }
                        self.status = if title.is_empty() { url.clone() } else { format!("{title} — {url}") };
                        self.url = url;
                        self.lines = lines;
                        self.links = links;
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
                    Event::SaveAs(path) => self.prompt = Some(Prompt { search: false, save: true, edit: Edit::new(path) }),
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
        if ctrl && k.code == KeyCode::Char('q') { return true }
        if self.help {
            self.help = false;
            return false;
        }
        if let Some(path) = self.exists.clone() {
            match k.code {
                KeyCode::Char('y') => {
                    self.exists = None;
                    self.engine.send(Cmd::Save { path, overwrite: true });
                }
                KeyCode::Char('n') => {
                    self.exists = None;
                    self.prompt = Some(Prompt { search: false, save: true, edit: Edit::new(path) });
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
            match k.code {
                KeyCode::Enter => {
                    let p = self.prompt.take().unwrap();
                    if p.save {
                        self.engine.send(Cmd::Save { path: p.edit.text, overwrite: false });
                    } else if p.search {
                        self.search(p.edit.text);
                    } else {
                        let url = normalize(&p.edit.text);
                        if !url.ends_with("://") { self.engine.send(Cmd::Open(url)) }
                    }
                }
                KeyCode::Esc => {
                    // the engine is waiting for a Save as answer
                    if p.save { self.engine.send(Cmd::Cancel) }
                    self.prompt = None;
                }
                _ => { p.edit.key(k); }
            }
            return false;
        }
        let page = self.size.1.saturating_sub(2) as isize;
        match k.code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc => {
                self.matches.clear(); // the query stays, so `n` brings them back (like less)
                self.engine.send(Cmd::Cancel);
            }
            KeyCode::Char('g') => self.prompt = Some(Prompt { search: false, save: false, edit: Edit::new(self.url.clone()) }),
            KeyCode::Char('/') => self.prompt = Some(Prompt { search: true, save: false, edit: Edit::default() }),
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
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(page),
            KeyCode::PageUp => self.scroll_by(-page),
            KeyCode::Home => self.scroll_to(0),
            KeyCode::End => self.scroll_to(self.lines.len()),
            KeyCode::Tab => self.cycle(1),
            KeyCode::BackTab => self.cycle(-1),
            KeyCode::Enter => if let Some(nid) = self.focus { self.activate(nid) },
            _ => {}
        }
        false
    }

    /// Select and open what the reader clicked (or pressed Enter on). The link shows reversed and
    /// the status shows loading at once. During a load a link opens by URL, because the page's node ids
    /// are about to change; anything else has to wait.
    fn activate(&mut self, nid: NodeId) {
        self.focus = Some(nid);
        let href = self.links.get(&nid).cloned();
        match (self.loading, href) {
            (true, Some(href)) => {
                self.status = format!("loading {href} … (Esc cancels)");
                self.engine.send(Cmd::Open(href));
            }
            (true, None) => self.status = "still loading — Esc first".into(),
            (false, href) => {
                self.loading = true;
                self.status = format!("loading {}… (Esc cancels)", href.map(|h| h + " ").unwrap_or_default());
                self.engine.send(Cmd::Click(nid));
            }
        }
    }

    fn copy(&mut self, text: String) {
        let _ = execute!(stdout(), CopyToClipboard::to_clipboard_from(&text));
        self.status = format!("copied {text}");
    }

    fn copy_link(&mut self) {
        if self.url.is_empty() { self.status = "no page".into() }
        else if let Some(href) = self.focus.and_then(|n| self.links.get(&n)).cloned() { self.copy(href) }
        else { self.status = "no link selected — Y copies the page URL".into() }
    }

    fn copy_page(&mut self) {
        if self.url.is_empty() { self.status = "no page".into() } else { self.copy(self.url.clone()) }
    }

    /// Jump to the first match at or below the top line, wrapping to the start.
    fn search(&mut self, query: String) {
        self.query = query;
        self.matches = find(&self.lines, &self.query);
        self.current = self.matches.iter().position(|m| m.line >= self.top).unwrap_or(0);
        self.show_match();
    }

    /// `n` / `N`. Matches are gone after a new page or a redraw, so search again.
    fn step(&mut self, d: isize) {
        if self.matches.is_empty() {
            if !self.query.is_empty() { self.search(self.query.clone()) }
            return;
        }
        self.current = (self.current as isize + d).rem_euclid(self.matches.len() as isize) as usize;
        self.show_match();
    }

    fn show_match(&mut self) {
        match self.matches.get(self.current) {
            Some(m) => {
                self.status = format!("/{}  [match {}/{}]", self.query, self.current + 1, self.matches.len());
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
        if top != self.top { self.engine.send(Cmd::Scroll(top)) }
        self.top = top;
    }

    /// The engine chose the top line (restored or an anchor); tell it where that really landed.
    fn set_top(&mut self, top: usize) {
        self.top = top.min(self.lines.len().saturating_sub(self.rows()));
        self.engine.send(Cmd::Scroll(self.top));
    }

    /// Tab/Shift+Tab through links in reading order, scrolling to the one picked.
    fn cycle(&mut self, dir: isize) {
        let mut links: Vec<(usize, NodeId)> = vec![];
        for (i, l) in self.lines.iter().enumerate() {
            for &n in l.links.iter().flatten() {
                if !links.iter().any(|&(_, m)| m == n) { links.push((i, n)) }
            }
        }
        if links.is_empty() { return }
        let at = match self.focus.and_then(|f| links.iter().position(|&(_, n)| n == f)) {
            Some(p) => (p as isize + dir).rem_euclid(links.len() as isize) as usize,
            None => links.iter().position(|&(i, _)| i >= self.top).unwrap_or(0),
        };
        let (line, nid) = links[at];
        self.focus = Some(nid);
        if line < self.top || line >= self.top + self.rows() { self.scroll_to(line.saturating_sub(self.rows() / 2)) }
    }

    fn draw(&mut self) -> std::io::Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        self.drawn.resize(h, String::new());
        let mut out = stdout().lock();
        for row in 0..h {
            let s = if self.help {
                clip_right(HELP_PAGE.get(row).copied().unwrap_or(""), w)
            } else if row + 1 == h {
                self.status_line(w)
            } else {
                let i = self.top + row;
                let first = self.matches.partition_point(|m| m.line < i);
                let hits: Vec<Match> = self.matches[first..].iter().take_while(|m| m.line == i).copied().collect();
                self.lines.get(i).map(|l| self.styled(l, w, &hits)).unwrap_or_default()
            };
            if self.drawn[row] != s {
                queue!(out, cursor::MoveTo(0, row as u16), terminal::Clear(terminal::ClearType::CurrentLine))?;
                write!(out, "{s}")?;
                self.drawn[row] = s;
            }
        }
        out.flush()
    }

    fn status_line(&self, w: usize) -> String {
        if let Some(p) = &self.prompt { return self.prompt_line(p, w) }
        let text = format!("{}  [{}/{}]", self.status, (self.top + 1).min(self.lines.len()), self.lines.len());
        format!("{}", clip_left(&text, w).reverse())
    }

    /// The edit line: the label and text on the bar, the cursor cell drawn unreversed.
    fn prompt_line(&self, p: &Prompt, w: usize) -> String {
        let chars: Vec<char> = p.edit.text.chars().collect();
        let before: String = (if p.search { "Find: " } else if p.save { "Save as: " } else { "Go to: " }).chars().chain(chars[..p.edit.cursor].iter().copied()).collect();
        let at = chars.get(p.edit.cursor).copied().unwrap_or(' ');
        let after: String = chars.iter().skip(p.edit.cursor + 1).collect();
        let before = clip_left(&before, w.saturating_sub(1));
        let after = clip_right(&after, w.saturating_sub(text_width(&before) + at.width().unwrap_or(1)));
        format!("{}{at}{}", before.reverse(), after.reverse())
    }

    /// One line in terminal styles: links underlined, the focused link and search matches reversed, headings bold.
    fn styled(&self, l: &Line, w: usize, hits: &[Match]) -> String {
        let mut out = String::new();
        let (mut col, mut seg, mut seg_link, mut seg_hit) = (0, String::new(), None, false);
        let mut flush = |seg: &mut String, link: Option<NodeId>, hit: bool| {
            let mut s = std::mem::take(seg).stylize();
            if l.bold { s = s.attribute(Attribute::Bold) }
            if link.is_some() { s = s.attribute(Attribute::Underlined) }
            if hit || (link.is_some() && link == self.focus) { s = s.attribute(Attribute::Reverse) }
            out.push_str(&s.to_string());
        };
        for c in l.text.chars() {
            let cw = c.width().unwrap_or(0);
            if col + cw > w { break }
            let link = l.links.get(col).copied().flatten();
            let hit = hits.iter().any(|m| col >= m.start && col < m.end);
            if (link != seg_link || hit != seg_hit) && !seg.is_empty() { flush(&mut seg, seg_link, seg_hit) }
            (seg_link, seg_hit) = (link, hit);
            seg.push(c);
            col += cw;
        }
        if !seg.is_empty() { flush(&mut seg, seg_link, seg_hit) }
        out
    }
}
