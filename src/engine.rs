//! Engine thread: owns the Obscura `Page` (DOM, V8, network) and sends laid-out lines to the UI.
use crate::layout::{layout, Line};
use obscura_browser::{BrowserContext, Page, WaitUntil};
use obscura_dom::NodeId;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const SETTLE_MS: u64 = 2000;
const CACHED_PAGES: usize = 10;

pub enum Cmd {
    Open(String),
    Click(NodeId),
    Back,
    /// Re-render from the current DOM (`r`).
    Redraw,
    Resize(usize),
    /// The UI's top visible line, for lazy batches.
    Scroll(usize),
    /// Abort the running load (Esc).
    Cancel,
}

#[derive(Debug)]
pub enum Event {
    Loading(String),
    Page { url: String, title: String, lines: Vec<Line> },
    /// The DOM changed since the last `Page`; `Redraw` shows it.
    Updated,
    Error(String),
}

pub struct Engine {
    cmds: UnboundedSender<Cmd>,
    pub events: mpsc::Receiver<Event>,
}

impl Engine {
    pub fn spawn(width: usize) -> Engine {
        let (cmds, cmd_rx) = unbounded_channel();
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            rt.block_on(run(cmd_rx, tx, width));
        });
        Engine { cmds, events }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmds.send(cmd);
    }
}

struct State {
    page: Page,
    cmds: UnboundedReceiver<Cmd>,
    /// Commands that arrived during a load, run after it.
    queued: VecDeque<Cmd>,
    tx: mpsc::Sender<Event>,
    width: usize,
    lines: Vec<Line>,
    /// Pages behind the current one; only the newest CACHED_PAGES keep their lines.
    back: Vec<(String, Option<Vec<Line>>)>,
    generation: u64,
    /// Text of the DOM at the last render, without the hidden check.
    snapshot: Vec<Line>,
    updated_sent: bool,
    batch_px: f64,
    batch_top: f64,
    doc_height: f64,
}

async fn run(cmds: UnboundedReceiver<Cmd>, tx: mpsc::Sender<Event>, width: usize) {
    // Obscura waits up to 1 s per phase for images/fonts; text layout doesn't need them
    for k in ["OBSCURA_RENDER_RESOURCE_WARMUP_MS", "OBSCURA_RENDER_RESOURCE_POST_SCRIPT_WARMUP_MS", "OBSCURA_RENDER_RESOURCE_SETTLE_WARMUP_MS"] {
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
    let batch_px = std::env::var("TBROWSE_BATCH_PX").ok().and_then(|v| v.parse().ok()).unwrap_or(4000.0);
    page.set_viewport((1280.0, batch_px as f32));
    let mut s = State {
        page, cmds, queued: VecDeque::new(), tx, width, lines: vec![], back: vec![],
        generation: 0, snapshot: vec![], updated_sent: false, batch_px, batch_top: 0.0, doc_height: 0.0,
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

/// Run `f` unless Esc arrives first; other commands wait in `queued`.
/// shortcut: a cancelled load leaves whatever DOM Obscura had so far, upgrade if that shows broken pages.
async fn cancellable<T>(cmds: &mut UnboundedReceiver<Cmd>, queued: &mut VecDeque<Cmd>, f: impl Future<Output = T>) -> Option<T> {
    tokio::pin!(f);
    loop {
        tokio::select! {
            r = &mut f => return Some(r),
            c = cmds.recv() => match c {
                Some(Cmd::Cancel) | None => return None,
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
        fn drop(&mut self) { *self.0.lock().unwrap() = true }
    }
    let done = Done(Arc::new(Mutex::new(false)));
    if let Some(isolate) = page.isolate_handle() {
        let done = done.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(SETTLE_MS));
            // under the lock, so it can't fire after settle returned and other JS started
            let done = done.lock().unwrap();
            if !*done { isolate.terminate_execution(); }
        });
    }
    page.settle(SETTLE_MS).await;
}

impl State {
    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Open(url) => {
                let prev = (self.page.url_string(), self.lines.clone());
                if self.load(&url).await { self.remember(prev) }
                self.render();
            }
            Cmd::Click(nid) => self.click(nid).await,
            Cmd::Back => {
                let Some((url, cached)) = self.back.pop() else { return };
                match cached {
                    Some(lines) => {
                        // instant from cache, then the fresh page: cached link ids point into the old DOM
                        self.lines = lines;
                        self.send_page();
                        self.load(&url).await;
                        self.render();
                    }
                    None => {
                        self.load(&url).await;
                        self.render();
                    }
                }
            }
            Cmd::Redraw => self.render(),
            Cmd::Resize(w) => {
                self.width = w;
                self.render();
            }
            Cmd::Scroll(top) => self.scroll(top),
            Cmd::Cancel => {}
        }
    }

    /// False if the load failed or was cancelled.
    async fn load(&mut self, url: &str) -> bool {
        self.send(Event::Loading(url.to_string()));
        self.batch_top = 0.0;
        let page = &mut self.page;
        let r = cancellable(&mut self.cmds, &mut self.queued, async {
            page.navigate_with_wait(url, WaitUntil::Load).await?;
            settle(page).await;
            Ok::<_, obscura_browser::page::PageError>(())
        }).await;
        self.page.cancel_v8_termination();
        if let Some(Err(e)) = &r { self.send(Event::Error(format!("{url}: {e}"))) }
        matches!(r, Some(Ok(())))
    }

    async fn click(&mut self, nid: NodeId) {
        // scrollIntoView first so whatever the click opens is inside Obscura's window and loads
        self.page.evaluate(&format!(
            "(()=>{{const e=globalThis._wrap({});if(!e)return 0;e.scrollIntoView();e.click();return 1}})()",
            nid.index()
        ));
        self.batch_top = f64::NAN; // scrollIntoView moved the window, so the next scroll must move it back
        let prev = (self.page.url_string(), self.lines.clone());
        let page = &mut self.page;
        let r = cancellable(&mut self.cmds, &mut self.queued, async {
            let navigated = page.process_pending_navigation().await;
            settle(page).await;
            navigated
        }).await;
        self.page.cancel_v8_termination();
        match r {
            Some(Ok(true)) => self.remember(prev),
            Some(Err(e)) => self.send(Event::Error(e.to_string())),
            _ => {}
        }
        self.render();
    }

    /// Push the page we just left onto the back stack.
    fn remember(&mut self, (url, lines): (String, Vec<Line>)) {
        if url.is_empty() || url == "about:blank" { return }
        self.back.push((url, Some(lines)));
        self.trim_cache();
    }

    fn trim_cache(&mut self) {
        let n = self.back.len();
        for (_, lines) in self.back.iter_mut().take(n.saturating_sub(CACHED_PAGES)) { *lines = None }
    }

    /// Jump Obscura's window to the batch holding the user's screen so lazy loaders there fire.
    /// shortcut: line → page y is proportional (our layout ignores CSS sizes), upgrade to per-element
    /// positions if lazy content near the screen fails to load.
    fn scroll(&mut self, top: usize) {
        if self.lines.is_empty() { return }
        let y = top as f64 * self.doc_height / self.lines.len() as f64;
        let batch = (y / self.batch_px).floor() * self.batch_px;
        if batch == self.batch_top { return }
        self.batch_top = batch;
        self.page.evaluate(&format!("(()=>{{scrollTo(0,{batch});return 1}})()"));
    }

    fn generation(&self) -> u64 {
        self.page.js.as_ref().map_or(0, |js| js.activity_generation())
    }

    /// Obscura's activity counter also moves on scroll, image loads and hover, so confirm
    /// with a cheap layout that skips the hidden check.
    /// shortcut: a change that only hides/shows elements gets no hint, upgrade if pages miss updates.
    fn check_updated(&mut self) {
        let generation = self.generation();
        if self.updated_sent || generation == self.generation { return }
        self.generation = generation;
        if self.unstyled() != self.snapshot {
            self.updated_sent = true;
            self.send(Event::Updated);
        }
    }

    fn unstyled(&self) -> Vec<Line> {
        self.page.with_dom(|d| layout(d, &Default::default(), self.width)).unwrap_or_default()
    }

    fn mark_seen(&mut self) {
        self.generation = self.generation();
        self.snapshot = self.unstyled();
        self.updated_sent = false;
    }

    fn layout(&mut self) -> Vec<Line> {
        let styles = self.page.js.as_ref().map(|js| js.accessibility_styles()).unwrap_or_default();
        self.page.with_dom(|d| layout(d, &styles, self.width)).unwrap_or_default()
    }

    fn render(&mut self) {
        self.lines = self.layout();
        // after the hidden check, so this reuses its layout
        self.doc_height = self.page.evaluate("document.documentElement.scrollHeight").as_f64().unwrap_or(0.0);
        self.mark_seen();
        self.send_page();
    }

    fn send_page(&self) {
        self.send(Event::Page { url: self.page.url_string(), title: self.page.title.clone(), lines: self.lines.clone() });
    }

    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }
}
