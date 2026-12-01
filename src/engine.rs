//! Engine thread: owns the Obscura `Page` (DOM, V8, network) and sends laid-out lines to the UI.
use crate::download::{self, file_name, is_download, Taken};
use crate::layout::{field, layout, Field, Line};
use obscura_browser::page::PendingNavigationOutcome;
use obscura_browser::{BrowserContext, Page, WaitUntil};
use obscura_dom::{parse_html, DomTree, NodeId};
use obscura_net::ObscuraHttpClient;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use url::Url;

const SETTLE_MS: u64 = 2000;
/// Like Chrome's paint holding: keep the old screen this long before showing the early render.
/// shortcut: guessed value (Chrome's real timeout unverified), tune after use.
const EARLY_MS: u64 = 500;
/// Per-stylesheet budget for the early render.
const CSS_MS: u64 = 1000;
const CACHED_PAGES: usize = 10;
/// DuckDuckGo's HTML search form, the target of `Cmd::Search`.
const DDG: &str = "https://html.duckduckgo.com/html/";

pub enum Cmd {
    Open(String),
    /// Search DuckDuckGo's HTML site for this text (POST: its GET results are a bot check).
    Search(String),
    Click(NodeId),
    /// Set a field's value like typing it and leaving the field. `submit`: then press Enter in it.
    Fill {
        nid: NodeId,
        value: String,
        submit: bool,
    },
    Back,
    Forward,
    /// Re-render from the current DOM (`r`).
    Redraw,
    Resize(usize),
    /// The UI's top visible line, for lazy batches.
    Scroll(usize),
    /// Abort the running load or download (Esc).
    Cancel,
    /// The answer to `Event::SaveAs` or `Event::Exists`: save here (a leading `~` is the home dir),
    /// replacing what's there if `overwrite`.
    Save {
        path: String,
        overwrite: bool,
    },
    /// Yes to `Event::Resend`: send the cached page's form again.
    Resend,
}

#[derive(Debug)]
pub enum Event {
    Loading(String),
    /// `early`: a render of the HTML + CSS without page scripts; the real `Page` follows.
    /// `links`: absolute URL of each link in `lines` (buttons and summaries have none).
    /// `fields`: what the UI needs to edit each text field and select in `lines`.
    /// `top`: the line to show at the top of the screen; `None` keeps the reader's position.
    Page {
        url: String,
        title: String,
        lines: Vec<Line>,
        links: HashMap<NodeId, String>,
        fields: HashMap<NodeId, Field>,
        early: bool,
        top: Option<usize>,
    },
    /// Back/Forward to another `#section` of the same page: only scroll.
    Scroll(usize),
    /// The DOM changed since the last `Page`; `Redraw` shows it.
    Updated,
    Error(String),
    /// A download's status line, at most ~10 a second.
    Downloading(String),
    /// A download finished; the status line says so.
    Saved(String),
    /// A download starts: the path to prefill "Save as" with (absolute, home as `~`); waiting for
    /// `Cmd::Save` or `Cmd::Cancel`.
    SaveAs(String),
    /// The download's file exists; waiting for `Cmd::Save` or `Cmd::Cancel`.
    Exists(String),
    /// Back/Forward showed a POST page's cached copy (links and fields off): ask whether to resend the form.
    /// Waits for `Cmd::Resend`; anything else leaves the cached copy.
    Resend,
}

pub struct Engine {
    cmds: UnboundedSender<Cmd>,
    pub events: mpsc::Receiver<Event>,
}

/// Obscura main runs V8 on 512 MiB stacks (its own CLI does); the default 2 MiB is too small.
fn big_stack_thread(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(f)
        .expect("spawn thread");
}

impl Engine {
    pub fn spawn(width: usize) -> Engine {
        let (cmds, cmd_rx) = unbounded_channel();
        let (tx, events) = mpsc::channel();
        big_stack_thread(move || {
            // Obscura main's JS bootstrap overflows V8's default ~1 MB limit; the thread stack above allows this.
            obscura_js::set_v8_flags("--stack-size=100000");
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(run(cmd_rx, tx, width));
        });
        Engine { cmds, events }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmds.send(cmd);
    }
}

/// A laid-out page: its lines, the resolved href of each link and its fields.
type Shown = (Vec<Line>, HashMap<NodeId, String>, HashMap<NodeId, Field>);

/// `Shown` with the title first.
type EarlyPage = (
    String,
    Vec<Line>,
    HashMap<NodeId, String>,
    HashMap<NodeId, Field>,
);

/// A page in the history: its URL and, for a POST page, the method and body (never resent unasked), plus what's needed to show it at once.
#[derive(Clone)]
struct Entry {
    url: String,
    post: Option<(String, String)>,
    /// Only the newest CACHED_PAGES keep their lines (and the link and field maps that go with them).
    shown: Option<Shown>,
    top: usize,
}

/// What the screen should do with its scroll position after a render.
enum Top {
    Keep,
    At(usize),
    /// The `#fragment` of this URL, or the top of the page.
    Fragment(String),
}

struct State {
    page: Page,
    cmds: UnboundedReceiver<Cmd>,
    /// Commands that arrived during a load, run after it.
    queued: VecDeque<Cmd>,
    tx: mpsc::Sender<Event>,
    width: usize,
    /// What the UI shows (or is about to): the page's URL, lines, link map and top line.
    url: String,
    lines: Vec<Line>,
    links: HashMap<NodeId, String>,
    fields: HashMap<NodeId, Field>,
    top: usize,
    /// Pages behind and ahead of the current one.
    back: Vec<Entry>,
    forward: Vec<Entry>,
    /// The last load showed its early render, so the reader may already have scrolled.
    early_shown: bool,
    generation: u64,
    /// Text of the DOM at the last render, without the hidden check.
    snapshot: Vec<Line>,
    updated_sent: bool,
    batch_px: f64,
    batch_top: f64,
    doc_height: f64,
    /// Document responses the page's HTTP client handed over as files (see `run`).
    taken: UnboundedReceiver<Taken>,
    /// The last load ended in a download: the old page stays as it is.
    downloaded: bool,
    /// How the page on screen was loaded, if by a POST.
    post: Option<(String, String)>,
    /// The screen shows a POST entry's cached lines; the loaded DOM is another page's, so leave it alone.
    cached: bool,
}

async fn run(cmds: UnboundedReceiver<Cmd>, tx: mpsc::Sender<Event>, width: usize) {
    // Obscura waits up to 1 s per phase for images/fonts; text layout doesn't need them
    for k in [
        "OBSCURA_RENDER_RESOURCE_WARMUP_MS",
        "OBSCURA_RENDER_RESOURCE_POST_SCRIPT_WARMUP_MS",
        "OBSCURA_RENDER_RESOURCE_SETTLE_WARMUP_MS",
    ] {
        std::env::set_var(k, "0");
    }
    let mut ctx = BrowserContext::new("tbrowse".into());
    ctx.set_allow_file_access(true); // the user opens local files on purpose; pages still can't reach file://
    let mut page = Page::new("tbrowse".into(), Arc::new(ctx));
    // shortcut: Obscura (0ecc417) keeps currentTarget as a plain field, so GitHub's delegated-events
    // handlers (e.g. "Show all assets") break; remove when Obscura puts it on Event.prototype.
    // delegated-events also gives events an own getter-only currentTarget, and Obscura's next
    // `event.currentTarget = node` then throws and aborts the click; Chrome lets the page's getter win.
    page.add_preload_script("(()=>{const m=new WeakMap(),dp=Object.defineProperty;dp(Event.prototype,'currentTarget',{configurable:true,get(){return m.get(this)??null},set(v){m.set(this,v)}});Object.defineProperty=function(o,k,d){if(k==='currentTarget'&&o instanceof Event&&d&&d.get&&!d.set)d={...d,set(){}};return dp.call(this,o,k,d)}})()");
    let batch_px = std::env::var("TBROWSE_BATCH_PX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4000.0);
    page.set_viewport((1280.0, batch_px as f32));
    // Obscura decides nothing: files are told apart here, and the body stays unread for `download`.
    let (taken_tx, taken) = unbounded_channel();
    *page.http_client.document_hook.write().unwrap() = Some(Box::new(move |url, headers, resp| {
        if !is_download(headers) {
            return Some(resp);
        }
        let _ = taken_tx.send(Taken {
            name: file_name(headers, url),
            resp,
        });
        None
    }));
    let mut s = State {
        page,
        cmds,
        queued: VecDeque::new(),
        tx,
        width,
        url: String::new(),
        lines: vec![],
        links: HashMap::new(),
        fields: HashMap::new(),
        top: 0,
        back: vec![],
        forward: vec![],
        early_shown: false,
        generation: 0,
        snapshot: vec![],
        updated_sent: false,
        batch_px,
        batch_top: 0.0,
        doc_height: 0.0,
        taken,
        downloaded: false,
        post: None,
        cached: false,
    };
    let mut idle = false;
    loop {
        let cmd = match s.queued.pop_front() {
            Some(c) => c,
            // between commands the page's JS keeps running (timers, fetches, observers)
            None => tokio::select! {
                biased;
                c = s.cmds.recv() => match c { Some(c) => c, None => return },
                turn = s.page.run_autonomous_event_loop_turn(), if !idle => {
                    idle = turn.unwrap_or(true);
                    s.check_updated();
                    continue;
                }
            },
        };
        idle = false;
        s.handle(cmd).await;
    }
}

/// The page's `<link rel=stylesheet>` sheets as inline `<style>` blocks, fetched in parallel.
/// A sheet that misses CSS_MS is skipped: Obscura's client waits 30 s, and one hung sheet would stall the early render.
/// shortcut: ignores @import and media=, upgrade if early renders show junk those would hide.
async fn stylesheets(client: &Arc<ObscuraHttpClient>, base: &Url, dom: &DomTree) -> String {
    let hrefs = dom
        .query_selector_all("link[rel~=stylesheet]")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| {
            dom.get_node(id)?
                .get_attribute("href")
                .and_then(|h| base.join(h).ok())
        });
    let tasks: Vec<_> = hrefs
        .map(|u| {
            let c = client.clone();
            tokio::spawn(async move {
                tokio::time::timeout(std::time::Duration::from_millis(CSS_MS), c.fetch(&u)).await
            })
        })
        .collect();
    let mut css = String::new();
    for t in tasks {
        if let Ok(Ok(Ok(r))) = t.await {
            css += &format!("<style>{}</style>\n", r.text())
        }
    }
    css
}

/// The absolute href of each link in `lines`.
fn link_map(dom: &DomTree, lines: &[Line], base: &Url) -> HashMap<NodeId, String> {
    lines
        .iter()
        .flat_map(|l| l.links.iter().flatten())
        .filter_map(|&id| {
            Some((
                id,
                base.join(dom.get_node(id)?.get_attribute("href")?)
                    .ok()?
                    .to_string(),
            ))
        })
        .collect()
}

/// The editable fields in `lines`.
fn field_map(dom: &DomTree, lines: &[Line]) -> HashMap<NodeId, Field> {
    lines
        .iter()
        .flat_map(|l| l.links.iter().flatten())
        .filter_map(|&id| Some((id, field(dom, id)?)))
        .collect()
}

/// `s` as a double-quoted JS string literal.
fn js_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c < ' ' || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out + "\""
}

/// The line where `url`'s `#fragment` starts, or 0 (no fragment, or no such anchor).
/// shortcut: the fragment isn't percent-decoded, so non-ASCII ids don't match; upgrade if one matters.
fn anchor_line(lines: &[Line], url: &str) -> usize {
    let fragment = Url::parse(url)
        .ok()
        .and_then(|u| u.fragment().map(str::to_string));
    fragment
        .and_then(|f| lines.iter().position(|l| l.anchors.contains(&f)))
        .unwrap_or(0)
}

/// Pages with no URL yet are not history.
fn keep(e: &Entry) -> bool {
    !e.url.is_empty() && e.url != "about:blank"
}

/// Only the newest CACHED_PAGES entries keep their lines.
fn trim(stack: &mut [Entry]) {
    let n = stack.len();
    for e in stack.iter_mut().take(n.saturating_sub(CACHED_PAGES)) {
        e.shown = None
    }
}

/// Same document: URLs that differ only in `#fragment`.
fn same_page(a: &str, b: &str) -> bool {
    a.split('#').next() == b.split('#').next()
}

/// Lay out HTML (stylesheets inlined) without running page scripts, on its own thread: V8 requires
/// isolates on one thread to drop in reverse creation order, and the main Page swaps its isolate mid-load.
/// Returns the title, lines, the resolved href of each link in them and their fields.
fn early_render(
    url: Url,
    html: String,
    width: usize,
    batch_px: f64,
) -> tokio::sync::oneshot::Receiver<EarlyPage> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    big_stack_thread(move || {
        let mut p = Page::new(
            "tbrowse-early".into(),
            Arc::new(BrowserContext::new("tbrowse-early".into())),
        );
        p.set_viewport((1280.0, batch_px as f32));
        p.url = Some(url.clone());
        p.dom = Some(parse_html(&html));
        p.resume_js(); // starts V8 on the DOM; page scripts don't run
        let styles =
            p.js.as_ref()
                .map(|js| js.accessibility_styles())
                .unwrap_or_default();
        let r = p.with_dom(|d| {
            let title = d
                .query_selector("title")
                .ok()
                .flatten()
                .map(|t| d.text_content(t))
                .unwrap_or_default();
            let lines = layout(d, &styles, width);
            let hrefs = link_map(d, &lines, &url);
            let fields = field_map(d, &lines);
            (title.trim().to_string(), lines, hrefs, fields)
        });
        if let Some(r) = r {
            let _ = tx.send(r);
        }
    });
    rx
}

/// Run `f` unless Esc arrives first. Open/Back/Forward also cancel it and run next, like a
/// browser; a Click or Fill is dropped (the UI opens links itself while loading, and the page's node ids
/// are about to change); other commands wait in `queued`.
/// shortcut: a cancelled load leaves whatever DOM Obscura had so far, upgrade if that shows broken pages.
async fn cancellable<T>(
    cmds: &mut UnboundedReceiver<Cmd>,
    queued: &mut VecDeque<Cmd>,
    f: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(f);
    loop {
        tokio::select! {
            r = &mut f => return Some(r),
            c = cmds.recv() => match c {
                Some(Cmd::Cancel) | None => return None,
                Some(Cmd::Click(_) | Cmd::Fill { .. }) => {}
                Some(c @ (Cmd::Open(_) | Cmd::Search(_) | Cmd::Back | Cmd::Forward)) => {
                    queued.push_back(c);
                    return None;
                }
                Some(c) => queued.push_back(c),
            },
        }
    }
}

/// `Page::settle` can overrun its budget by seconds inside one long JS task, so stop V8 at the budget.
/// The caller must `cancel_v8_termination` afterwards.
async fn settle(page: &mut Page) {
    struct Done(Arc<Mutex<bool>>);
    impl Drop for Done {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = true
        }
    }
    let done = Done(Arc::new(Mutex::new(false)));
    if let Some(isolate) = page.isolate_handle() {
        let done = done.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(SETTLE_MS));
            // under the lock, so it can't fire after settle returned and other JS started
            let done = done.lock().unwrap();
            if !*done {
                isolate.terminate_execution();
            }
        });
    }
    page.settle(SETTLE_MS).await;
}

impl State {
    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Open(url) => self.navigate(url, None).await,
            Cmd::Search(q) => {
                let body = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("q", &q)
                    .finish();
                if !self.warm(DDG).await {
                    return;
                }
                self.navigate(DDG.into(), Some(("POST".into(), body))).await
            }
            Cmd::Click(_) | Cmd::Fill { .. } if self.cached => {}
            Cmd::Click(nid) => self.click(nid).await,
            Cmd::Fill { nid, value, submit } => self.fill(nid, &value, submit).await,
            Cmd::Back => match self.back.pop() {
                Some(e) => self.travel(e, true).await,
                None => self.send(Event::Error("no earlier page".into())),
            },
            Cmd::Forward => match self.forward.pop() {
                Some(e) => self.travel(e, false).await,
                None => self.send(Event::Error("no later page".into())),
            },
            Cmd::Redraw if self.cached => self.send(Event::Resend), // a redraw would show the loaded DOM, the wrong page
            Cmd::Redraw => self.render(Top::Keep),
            Cmd::Resize(w) => {
                self.width = w;
                // shortcut: a cached copy isn't re-laid-out, upgrade if narrow windows matter there
                if !self.cached {
                    self.render(Top::Keep)
                }
            }
            Cmd::Scroll(top) => {
                self.top = top;
                if !self.cached {
                    self.scroll(top)
                }
            }
            Cmd::Resend if self.cached => {
                let (url, post) = (self.url.clone(), self.post.clone());
                if self.warm(&url).await && self.load(&url, false, post).await {
                    if !self.nav_queued() {
                        self.render(Top::Keep)
                    }
                } else if !self.downloaded && !self.nav_queued() {
                    self.send_page(Some(self.top)) // failed or cancelled: still the cached copy
                }
            }
            Cmd::Cancel | Cmd::Save { .. } | Cmd::Resend => {}
        }
    }

    /// A new page: Open, or a click whose link or form queued a navigation (`from_doc`: method and body).
    /// Only GETs get an early render, since its extra request is a GET.
    async fn navigate(&mut self, url: String, from_doc: Option<(String, String)>) {
        let prev = self.here();
        let get = from_doc
            .as_ref()
            .is_none_or(|(m, _)| m.eq_ignore_ascii_case("GET"));
        let ok = self.load(&url, get, from_doc.clone()).await;
        if ok {
            self.remember(prev);
            self.forward.clear();
            self.post = from_doc.filter(|_| !get);
        }
        if self.nav_queued() || self.downloaded {
            return;
        } // cancelled for another page: don't show this one's debris
        self.render(if ok && !self.early_shown {
            Top::Fragment(url)
        } else {
            Top::Keep
        });
    }

    /// Back (`back`) or Forward to `to`; the page we leave goes on the opposite stack.
    async fn travel(&mut self, to: Entry, back: bool) {
        let here = self.here();
        let target = to.clone();
        let other = if back {
            &mut self.forward
        } else {
            &mut self.back
        };
        if keep(&here) {
            other.push(here.clone())
        }
        trim(&mut self.back);
        trim(&mut self.forward);
        self.top = to.top;
        // the page's DOM is the one we want: just scroll
        if !self.cached && to.post == self.post && same_page(&to.url, &self.page.url_string()) {
            self.url = to.url;
            self.send(Event::Scroll(to.top));
            return;
        }
        self.url = to.url.clone();
        let cached = to.shown.is_some();
        (self.lines, self.links, self.fields) = to.shown.unwrap_or_default();
        if to.post.is_some() {
            // links and fields point into the DOM of the page we left
            self.links.clear();
            self.fields.clear();
            for l in &mut self.lines {
                l.links.fill(None)
            }
            (self.post, self.cached) = (to.post, true);
            self.send_page(Some(to.top));
            self.send(Event::Resend);
            return;
        }
        let was = self.post.take();
        if cached {
            // instant from cache, then the fresh page (the cached link ids point into the old DOM)
            self.send_page(Some(to.top));
        }
        let ok = self.load(&to.url, false, None).await;
        if self.downloaded {
            // the entry now serves a file: like Chrome, stay on the page we left with history as it was
            if keep(&here) {
                (if back {
                    &mut self.forward
                } else {
                    &mut self.back
                })
                .pop();
            }
            (if back {
                &mut self.back
            } else {
                &mut self.forward
            })
            .push(target);
            (self.url, self.top, self.post) = (here.url, here.top, was);
            (self.lines, self.links, self.fields) = here.shown.unwrap_or_default();
            if !self.nav_queued() {
                self.send_page(Some(self.top))
            }
            return;
        }
        if self.nav_queued() {
            return;
        }
        self.render(if ok && !cached {
            Top::At(to.top)
        } else {
            Top::Keep
        });
    }

    /// A POST to DuckDuckGo from another site's page gets its empty form; one after a load of the form page
    /// doesn't, so load that first (no history entry). False if that load failed or was cancelled.
    async fn warm(&mut self, post_to: &str) -> bool {
        let ddg = |u: Option<&Url>| u.and_then(|u| u.host_str()) == Some("html.duckduckgo.com");
        !ddg(Url::parse(post_to).ok().as_ref())
            || ddg(self.page.url.as_ref())
            || self.load(DDG, false, None).await
    }

    fn nav_queued(&self) -> bool {
        self.queued
            .iter()
            .any(|c| matches!(c, Cmd::Open(_) | Cmd::Search(_) | Cmd::Back | Cmd::Forward))
    }

    /// False if the load failed or was cancelled.
    /// With `early`, a slow page first shows its HTML + stylesheets laid out without running page scripts.
    /// `from_doc` is the method and body of a navigation the page itself queued; it keeps the referrer.
    async fn load(&mut self, url: &str, early: bool, from_doc: Option<(String, String)>) -> bool {
        self.send(Event::Loading(url.to_string()));
        self.batch_top = 0.0;
        self.downloaded = false;
        while self.taken.try_recv().is_ok() {} // a previous download's second request
        let start = tokio::time::Instant::now();
        let mut shown = false;
        let (page, tx, width, batch_px, taken) = (
            &mut self.page,
            &self.tx,
            self.width,
            self.batch_px,
            &mut self.taken,
        );
        // the same client as the navigation, so cookies match; documents aren't cached, so this is a second GET
        // shortcut: a one-time link (login, email confirm) gets used up by this second GET, upgrade if that bites
        // (real fix: an Obscura hook handing over the navigation's own HTML)
        let client = page.http_client.clone();
        let r = cancellable(&mut self.cmds, &mut self.queued, async {
            let nav = async {
                match &from_doc {
                    None => page.navigate_with_wait(url, WaitUntil::Load).await?,
                    Some((method, body)) => page.navigate_from_document(url, method, body).await?,
                }
                settle(page).await;
                Ok::<_, obscura_browser::page::PageError>(())
            };
            // the hook sends before the fetch fails, so a failed navigation may have a file waiting
            let done = |r: Result<(), obscura_browser::page::PageError>, taken: &mut UnboundedReceiver<Taken>| match taken.try_recv() {
                Ok(file) => Ok(Some(file)),
                Err(_) => r.map(|()| None),
            };
            tokio::pin!(nav);
            let html = async {
                if !early { return None }
                let resp = client.fetch(&Url::parse(url).ok()?).await.ok().filter(|r| r.is_html())?;
                let html = resp.text();
                let css = stylesheets(&client, &resp.url, &parse_html(&html)).await;
                // Obscura's stylesheet loader is private, so inline the sheets
                let html = match html.find("</head>") { Some(i) => format!("{}{css}{}", &html[..i], &html[i..]), None => css + &html };
                // before the costly layout, so pages that finish fast skip it
                tokio::time::sleep_until(start + std::time::Duration::from_millis(EARLY_MS)).await;
                let (title, lines, hrefs, fields) = early_render(resp.url.clone(), html, width, batch_px).await.ok()?;
                Some((resp.url, title, lines, hrefs, fields))
            };
            tokio::select! {
                biased;
                // the early render's request reaches the hook too; whichever stream comes first wins
                Some(t) = taken.recv() => return Ok(Some(t)),
                r = &mut nav => return done(r, taken),
                Some((final_url, title, lines, hrefs, fields)) = html => {
                    let top = Some(anchor_line(&lines, url));
                    let _ = tx.send(Event::Page { url: final_url.to_string(), title, lines, links: hrefs, fields, early: true, top });
                    let _ = tx.send(Event::Loading(url.to_string()));
                    shown = true;
                }
            }
            done(nav.await, taken)
        }).await;
        self.early_shown = shown;
        self.page.cancel_v8_termination();
        match r {
            Some(Ok(Some(file))) => {
                self.downloaded = true;
                self.download(file).await;
                false
            }
            Some(Err(e)) => {
                self.send(Event::Error(format!("{url}: {e}")));
                false
            }
            r => matches!(r, Some(Ok(None))),
        }
    }

    /// Save a file the hook took, like a load: Esc, Open, Back and Forward cancel it. The old page stays.
    async fn download(&mut self, file: Taken) {
        while self.taken.try_recv().is_ok() {} // the other request for the same file
        let home = std::env::home_dir();
        let home = home.as_deref();
        let cwd = std::env::current_dir().unwrap_or_default();
        self.send(Event::SaveAs(download::tilde(&cwd.join(&file.name), home)));
        let Some((to, mut overwrite)) = self.ask_save().await else {
            return self.send_page(None);
        };
        let mut path = download::untilde(&to, home);
        while path.exists() && !overwrite {
            self.send(Event::Exists(download::tilde(&path, home)));
            let Some((to, o)) = self.ask_save().await else {
                return self.send_page(None);
            };
            (path, overwrite) = (download::untilde(&to, home), o);
        }
        let name = download::tilde(&path, home);
        let tx = &self.tx;
        let r = cancellable(
            &mut self.cmds,
            &mut self.queued,
            download::save(file.resp, &path, |done, total| {
                let _ = tx.send(Event::Downloading(download::progress(&name, done, total)));
            }),
        )
        .await;
        self.send_page(None); // ends the UI's loading state; the status below replaces its page title
        match r {
            Some(Ok(n)) => self.send(Event::Saved(download::saved(&name, n))),
            Some(Err(e)) => self.send(Event::Error(format!("{name}: {e}"))),
            None => {}
        }
    }

    /// Wait for the answer to `Event::SaveAs` or `Event::Exists`; `None` if Esc, Open, Back or Forward cancelled the download.
    /// Same rules as `cancellable` for the other commands.
    async fn ask_save(&mut self) -> Option<(String, bool)> {
        loop {
            match self.cmds.recv().await? {
                Cmd::Save { path, overwrite } => return Some((path, overwrite)),
                Cmd::Cancel => return None,
                Cmd::Click(_) | Cmd::Fill { .. } => {}
                c @ (Cmd::Open(_) | Cmd::Search(_) | Cmd::Back | Cmd::Forward) => {
                    self.queued.push_back(c);
                    return None;
                }
                c => self.queued.push_back(c),
            }
        }
    }

    async fn click(&mut self, nid: NodeId) {
        // scrollIntoView first so whatever the click opens is inside Obscura's window and loads
        self.page.evaluate(&format!(
            "(()=>{{const e=globalThis._wrap({});if(!e)return 0;e.scrollIntoView();e.click();return 1}})()",
            nid.index()
        ));
        self.after_script().await
    }

    /// Set `nid`'s value through the native setter (React-controlled inputs track the instance one),
    /// fire `input` and `change`, and with `submit` press Enter in it like Chrome: the key events,
    /// then implicit submission through the form's first submit button.
    async fn fill(&mut self, nid: NodeId, value: &str, submit: bool) {
        self.page.evaluate(&format!(
            r#"(()=>{{
const e=globalThis._wrap({nid});if(!e)return 0;e.scrollIntoView();
let p=Object.getPrototypeOf(e),d;while(p&&!(d=Object.getOwnPropertyDescriptor(p,'value')))p=Object.getPrototypeOf(p);
d.set.call(e,{value});
e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));
if(!{submit})return 1;
const key=t=>{{const k=new KeyboardEvent(t,{{key:'Enter',code:'Enter',keyCode:13,which:13,bubbles:true,cancelable:true}});e.dispatchEvent(k);return k.defaultPrevented}};
const stop=key('keydown')|key('keypress');key('keyup');
const f=e.form;if(stop||!f)return 1;
const type=x=>(x.getAttribute('type')||'text').toLowerCase();
const all=[...f.elements];
const button=all.find(x=>x.localName==='button'?type(x)==='submit'||!x.hasAttribute('type'):x.localName==='input'&&['submit','image'].includes(type(x)));
if(button){{if(!button.disabled)button.click()}}
else if(all.filter(x=>x.localName==='input'&&['text','search','url','tel','email','password','date','month','week','time','datetime-local','number'].includes(type(x))).length===1)f.requestSubmit();
return 1}})()"#,
            nid = nid.index(), value = js_string(value),
        ));
        self.after_script().await
    }

    /// What a click or fill leaves to do: the navigation it queued, or settle and show the DOM.
    async fn after_script(&mut self) {
        self.batch_top = f64::NAN; // scrollIntoView moved the window, so the next scroll must move it back
                                   // a link or form that queued a navigation loads like Open; the same-tab rule makes target=_blank no different
        if let Some((url, method, body)) = self.page.take_pending_navigation() {
            if self.page.reject_page_initiated_file_navigation(&url) {
                return self.render(Top::Keep);
            }
            return self.navigate(url, Some((method, body))).await;
        }
        // no navigation: a `#section` link or history.pushState moves the URL within the document
        let prev = self.here();
        let page = &mut self.page;
        let r = cancellable(&mut self.cmds, &mut self.queued, async {
            let outcome = page.process_pending_navigation_outcome().await;
            settle(page).await;
            outcome
        })
        .await;
        self.page.cancel_v8_termination();
        let moved = match r {
            Some(Ok(outcome)) => outcome != PendingNavigationOutcome::None,
            Some(Err(e)) => {
                self.send(Event::Error(e.to_string()));
                false
            }
            None => false,
        };
        if moved {
            self.remember(prev);
            self.forward.clear();
        }
        if self.nav_queued() {
            return;
        }
        self.render(if moved {
            Top::Fragment(self.page.url_string())
        } else {
            Top::Keep
        });
    }

    /// The page on screen, as a history entry.
    fn here(&self) -> Entry {
        let shown = (!self.lines.is_empty())
            .then(|| (self.lines.clone(), self.links.clone(), self.fields.clone()));
        Entry {
            url: self.url.clone(),
            post: self.post.clone(),
            shown,
            top: self.top,
        }
    }

    /// Push the page we just left onto the back stack.
    fn remember(&mut self, prev: Entry) {
        if keep(&prev) {
            self.back.push(prev)
        }
        trim(&mut self.back);
    }

    /// Jump Obscura's window to the batch holding the user's screen so lazy loaders there fire.
    /// shortcut: line → page y is proportional (our layout ignores CSS sizes), upgrade to per-element
    /// positions if lazy content near the screen fails to load.
    fn scroll(&mut self, top: usize) {
        if self.lines.is_empty() {
            return;
        }
        let y = top as f64 * self.doc_height / self.lines.len() as f64;
        let batch = (y / self.batch_px).floor() * self.batch_px;
        if batch == self.batch_top {
            return;
        }
        self.batch_top = batch;
        self.page
            .evaluate(&format!("(()=>{{scrollTo(0,{batch});return 1}})()"));
    }

    fn generation(&self) -> u64 {
        self.page
            .js
            .as_ref()
            .map_or(0, |js| js.activity_generation())
    }

    /// Obscura's activity counter also moves on scroll, image loads and hover, so confirm
    /// with a cheap layout that skips the hidden check.
    /// shortcut: a change that only hides/shows elements gets no hint, upgrade if pages miss updates.
    fn check_updated(&mut self) {
        let generation = self.generation();
        // a cached copy's loaded DOM is another page: its changes aren't this one's (and would hide the resend prompt)
        if self.cached || self.updated_sent || generation == self.generation {
            return;
        }
        self.generation = generation;
        if self.unstyled() != self.snapshot {
            self.updated_sent = true;
            self.send(Event::Updated);
        }
    }

    /// Anchors are dropped: scripts set ids after load (React, GitHub), which the reader can't see.
    fn unstyled(&self) -> Vec<Line> {
        let mut lines = self
            .page
            .with_dom(|d| layout(d, &Default::default(), self.width))
            .unwrap_or_default();
        for l in &mut lines {
            l.anchors.clear()
        }
        lines
    }

    fn mark_seen(&mut self) {
        self.generation = self.generation();
        self.snapshot = self.unstyled();
        self.updated_sent = false;
    }

    fn layout(&mut self) -> Vec<Line> {
        let styles = self
            .page
            .js
            .as_ref()
            .map(|js| js.accessibility_styles())
            .unwrap_or_default();
        self.page
            .with_dom(|d| layout(d, &styles, self.width))
            .unwrap_or_default()
    }

    fn render(&mut self, top: Top) {
        self.cached = false;
        self.lines = self.layout();
        self.url = self.page.url_string();
        let base = self.page.url.clone();
        self.links = base
            .and_then(|u| self.page.with_dom(|d| link_map(d, &self.lines, &u)))
            .unwrap_or_default();
        self.fields = self
            .page
            .with_dom(|d| field_map(d, &self.lines))
            .unwrap_or_default();
        // after the hidden check, so this reuses its layout
        self.doc_height = self
            .page
            .evaluate("document.documentElement.scrollHeight")
            .as_f64()
            .unwrap_or(0.0);
        self.mark_seen();
        let top = match top {
            Top::Keep => None,
            Top::At(t) => Some(t),
            Top::Fragment(url) => Some(anchor_line(&self.lines, &url)),
        };
        if let Some(t) = top {
            self.top = t
        }
        self.send_page(top);
    }

    fn send_page(&self, top: Option<usize>) {
        self.send(Event::Page {
            url: self.url.clone(),
            title: self.page.title.clone(),
            lines: self.lines.clone(),
            links: self.links.clone(),
            fields: self.fields.clone(),
            early: false,
            top,
        });
    }

    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }
}
