//! tbrowse UI thread: keys, mouse and drawing. The engine thread does everything else.
use crossterm::event::{self, Event as Term, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use crossterm::style::{Attribute, Stylize};
use crossterm::{cursor, execute, queue, terminal};
use obscura_dom::NodeId;
use std::io::{stdout, Write};
use std::time::Duration;
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::Line;
use unicode_width::UnicodeWidthChar;

const HELP: &str = "g go  Tab/Enter links  ←/Backspace back  r redraw  Esc cancel  Ctrl+Q quit";

struct Ui {
    engine: Engine,
    lines: Vec<Line>,
    url: String,
    top: usize,
    focus: Option<NodeId>,
    /// The lines on screen are an early render; its link ids aren't in the real DOM.
    early: bool,
    status: String,
    /// The "Go to" line while it is open.
    prompt: Option<String>,
    drawn: Vec<String>,
    size: (u16, u16),
}

fn main() -> std::io::Result<()> {
    let start = std::env::args().nth(1);
    let size = terminal::size()?;
    let engine = Engine::spawn(size.0 as usize);
    let mut ui = Ui { engine, lines: vec![], url: String::new(), top: 0, focus: None, early: false, status: HELP.into(), prompt: None, drawn: vec![], size };
    match start {
        Some(u) => ui.engine.send(Cmd::Open(normalize(&u))),
        None => ui.prompt = Some(String::new()),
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

impl Ui {
    fn run(&mut self) -> std::io::Result<()> {
        loop {
            self.draw()?;
            if event::poll(Duration::from_millis(50))? {
                let quit = match event::read()? {
                    Term::Key(k) if k.kind != event::KeyEventKind::Release => self.key(k),
                    Term::Mouse(m) => {
                        match m.kind {
                            MouseEventKind::ScrollDown => self.scroll_by(3),
                            MouseEventKind::ScrollUp => self.scroll_by(-3),
                            MouseEventKind::Down(MouseButton::Left) if (m.row as usize) < self.rows() => {
                                let link = self.lines.get(self.top + m.row as usize).and_then(|l| l.links.get(m.column as usize)).copied().flatten();
                                if let Some(nid) = link { self.focus = Some(nid) } // select only; Enter activates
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
                    Event::Loading(url) => self.status = format!("loading {url} … (Esc cancels)"),
                    Event::Page { url, title, lines, early } => {
                        if url != self.url { self.top = 0; self.focus = None }
                        if self.early { self.focus = None }
                        self.early = early;
                        self.status = if title.is_empty() { url.clone() } else { format!("{title} — {url}") };
                        self.url = url;
                        self.lines = lines;
                        self.scroll_by(0);
                    }
                    Event::Updated => self.status = "page updated — r".into(),
                    Event::Error(e) => self.status = e,
                }
            }
        }
    }

    /// Returns true to quit.
    fn key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('q') { return true }
        if let Some(p) = &mut self.prompt {
            match k.code {
                KeyCode::Enter => {
                    let url = normalize(p);
                    self.prompt = None;
                    if !url.ends_with("://") { self.engine.send(Cmd::Open(url)) }
                }
                KeyCode::Esc => self.prompt = None,
                KeyCode::Backspace => { p.pop(); }
                KeyCode::Char(c) => p.push(c),
                _ => {}
            }
            return false;
        }
        let page = self.size.1.saturating_sub(2) as isize;
        match k.code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc => self.engine.send(Cmd::Cancel),
            KeyCode::Char('g') => self.prompt = Some(self.url.clone()),
            KeyCode::Char('r') => self.engine.send(Cmd::Redraw),
            KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => self.engine.send(Cmd::Back),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(page),
            KeyCode::PageUp => self.scroll_by(-page),
            KeyCode::Home => self.scroll_to(0),
            KeyCode::End => self.scroll_to(self.lines.len()),
            KeyCode::Tab => self.cycle(1),
            KeyCode::BackTab => self.cycle(-1),
            KeyCode::Enter => if let Some(nid) = self.focus { self.engine.send(Cmd::Click(nid)) },
            _ => {}
        }
        false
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
            let s = if row + 1 == h { self.status_line(w) } else { self.lines.get(self.top + row).map(|l| self.styled(l, w)).unwrap_or_default() };
            if self.drawn[row] != s {
                queue!(out, cursor::MoveTo(0, row as u16), terminal::Clear(terminal::ClearType::CurrentLine))?;
                write!(out, "{s}")?;
                self.drawn[row] = s;
            }
        }
        out.flush()
    }

    fn status_line(&self, w: usize) -> String {
        let text = match &self.prompt {
            Some(p) => format!("Go to: {p}█"),
            None => format!("{}  [{}/{}]", self.status, (self.top + 1).min(self.lines.len()), self.lines.len()),
        };
        let clipped: String = text.chars().rev().scan(0, |n, c| { *n += c.width().unwrap_or(0); (*n <= w).then_some(c) }).collect::<Vec<_>>().into_iter().rev().collect();
        format!("{}", clipped.reverse())
    }

    /// One line in terminal styles: links underlined, the focused link reversed, headings bold.
    fn styled(&self, l: &Line, w: usize) -> String {
        let mut out = String::new();
        let (mut col, mut seg, mut seg_link) = (0, String::new(), None);
        let mut flush = |seg: &mut String, link: Option<NodeId>| {
            let mut s = std::mem::take(seg).stylize();
            if l.bold { s = s.attribute(Attribute::Bold) }
            if link.is_some() { s = s.attribute(Attribute::Underlined) }
            if link.is_some() && link == self.focus { s = s.attribute(Attribute::Reverse) }
            out.push_str(&s.to_string());
        };
        for c in l.text.chars() {
            let cw = c.width().unwrap_or(0);
            if col + cw > w { break }
            let link = l.links.get(col).copied().flatten();
            if link != seg_link && !seg.is_empty() { flush(&mut seg, seg_link) }
            seg_link = link;
            seg.push(c);
            col += cw;
        }
        if !seg.is_empty() { flush(&mut seg, seg_link) }
        out
    }
}
