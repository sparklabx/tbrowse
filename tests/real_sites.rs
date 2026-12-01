//! Real-site smoke tests, loose asserts. Run with `cargo nextest run --run-ignored only`.
use std::time::{Duration, Instant};
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::Line;

fn next_page(e: &Engine, timeout: Duration) -> Option<Vec<Line>> {
    let end = Instant::now() + timeout;
    loop {
        match e
            .events
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .ok()?
        {
            Event::Page {
                lines,
                early: false,
                ..
            } => return Some(lines),
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    }
}

#[test]
#[ignore]
fn github_release_assets_open() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open(
        "https://github.com/h4ckf0r0day/obscura/releases".into(),
    ));
    let lines = next_page(&e, Duration::from_secs(60)).expect("releases page");
    let assets = lines
        .iter()
        .find(|l| l.text.starts_with('▸') && l.text.contains("Assets"))
        .expect("an Assets summary");
    e.send(Cmd::Click(assets.links[0].expect("summary is clickable")));
    let has_download = |ls: &[Line]| {
        ls.iter()
            .any(|l| l.text.contains(".tar.gz") || l.text.contains(".zip"))
    };
    let mut lines = next_page(&e, Duration::from_secs(60)).expect("after click");
    let end = Instant::now() + Duration::from_secs(30);
    while !has_download(&lines) && Instant::now() < end {
        e.send(Cmd::Redraw);
        lines = next_page(&e, Duration::from_secs(10)).expect("redraw");
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(
        has_download(&lines),
        "no download links after opening Assets"
    );
}

#[test]
#[ignore]
// Known failure: GitHub's React boundary never hydrates on Obscura. See docs/known-issues.md.
fn github_release_show_all_assets() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open(
        "https://github.com/BurntSushi/ripgrep/releases".into(),
    ));
    let lines = next_page(&e, Duration::from_secs(60)).expect("releases page");
    let assets = |ls: &[Line]| ls.iter().filter(|l| l.text.contains("ripgrep-")).count();
    let before = assets(&lines);
    let show_all = lines
        .iter()
        .find(|l| l.text.contains("Show all"))
        .expect("a Show all button");
    e.send(Cmd::Click(
        show_all
            .links
            .iter()
            .flatten()
            .next()
            .copied()
            .expect("button is clickable"),
    ));
    let mut lines = next_page(&e, Duration::from_secs(60)).expect("after click");
    let end = Instant::now() + Duration::from_secs(30);
    while assets(&lines) <= before && Instant::now() < end {
        e.send(Cmd::Redraw);
        lines = next_page(&e, Duration::from_secs(10)).expect("redraw");
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(
        assets(&lines) > before,
        "still {before} assets after Show all"
    );
}

#[test]
#[ignore]
fn github_org_repo_link_navigates() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open(
        "https://github.com/orgs/sparklabx/repositories".into(),
    ));
    let lines = next_page(&e, Duration::from_secs(60)).expect("org page");
    let link = lines
        .iter()
        .find(|l| l.text.contains("drawio-ai-kit"))
        .expect("a drawio-ai-kit line");
    e.send(Cmd::Click(
        link.links
            .iter()
            .flatten()
            .next()
            .copied()
            .expect("repo name is a link"),
    ));
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        match e
            .events
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .expect("page after click")
        {
            Event::Page {
                url, early: false, ..
            } => {
                assert_eq!(url, "https://github.com/sparklabx/drawio-ai-kit");
                break;
            }
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    }
}

#[test]
#[ignore]
fn github_early_render_comes_first_and_hides_menus() {
    let e = Engine::spawn(100);
    let start = Instant::now();
    e.send(Cmd::Open(
        "https://github.com/BurntSushi/ripgrep/releases".into(),
    ));
    let lines = loop {
        match e
            .events
            .recv_timeout(Duration::from_secs(60))
            .expect("an early render")
        {
            Event::Page {
                lines, early: true, ..
            } => break lines,
            Event::Page { .. } => panic!("the real page came before the early render"),
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    };
    println!(
        "early render after {:?}, {} lines",
        start.elapsed(),
        lines.len()
    );
    assert!(
        lines.iter().any(|l| l.text.contains("ripgrep")),
        "no page text"
    );
    // GitHub's header menus are hidden only by external CSS
    assert!(
        !lines.iter().any(|l| l.text.contains("Customer Stories")),
        "CSS-hidden menus showing"
    );
    assert!(
        next_page(&e, Duration::from_secs(60)).is_some(),
        "no real page after the early one"
    );
}

/// Asset rows (name, digest, size, date; 300 columns so they fit) are a flex row on GitHub: they must join on one line, cheaply.
#[test]
#[ignore]
fn github_release_asset_rows_join_and_layout_is_fast() {
    use obscura_browser::{BrowserContext, Page, WaitUntil};
    // same thread setup as Engine: V8 on a big stack
    let out = std::thread::Builder::new().stack_size(512 << 20).spawn(|| {
        obscura_js::set_v8_flags("--stack-size=100000");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let mut p = Page::new("p".into(), std::sync::Arc::new(BrowserContext::new("p".into())));
            p.set_viewport((1280.0, 4000.0));
            p.navigate_with_wait("https://github.com/BurntSushi/ripgrep/releases", WaitUntil::Load).await.unwrap();
            p.settle(2000).await;
            p.evaluate("[...document.querySelectorAll('button')].find(b => b.textContent.includes('Show all'))?.click()");
            p.settle(2000).await;
            let t = Instant::now();
            let styles = p.js.as_ref().unwrap().accessibility_styles();
            let styles_ms = t.elapsed();
            let t = Instant::now();
            let lines = p.with_dom(|d| tbrowse::layout::layout(d, &styles, 300)).unwrap();
            (styles_ms, t.elapsed(), lines)
        })
    }).unwrap().join().unwrap();
    let (styles_ms, layout_ms, lines) = out;
    println!(
        "accessibility_styles {styles_ms:?}, layout {layout_ms:?}, {} lines",
        lines.len()
    );
    let row = lines.iter().find(|l| {
        let parts: Vec<&str> = l.text.split("  ").collect();
        parts.len() >= 3
            && parts[0].trim_start_matches("• ").starts_with("ripgrep-")
            && parts.iter().any(|p| p.contains("MB"))
            && parts[parts.len() - 1].starts_with("20")
    });
    assert!(
        row.is_some(),
        "no one-line asset row; ripgrep lines: {:?}",
        lines
            .iter()
            .filter(|l| l.text.contains("ripgrep-"))
            .take(5)
            .map(|l| &l.text)
            .collect::<Vec<_>>()
    );
    assert!(
        layout_ms < Duration::from_millis(20),
        "layout took {layout_ms:?}"
    );
}

/// Open `url`, type `query` into the first text field and press Enter; the URL and lines of the page that follows.
fn search(url: &str, query: &str) -> (String, Vec<Line>) {
    use tbrowse::layout::Field;
    let e = Engine::spawn(100);
    e.send(Cmd::Open(url.into()));
    let end = Instant::now() + Duration::from_secs(60);
    let wait_page = |what: &str| loop {
        match e
            .events
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("no page {what}"))
        {
            Event::Page {
                url,
                lines,
                fields,
                early: false,
                ..
            } => return (url, lines, fields),
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    };
    let (_, lines, fields) = wait_page("on open");
    let nid = lines
        .iter()
        .flat_map(|l| l.links.iter().flatten())
        .find(|id| matches!(fields.get(id), Some(Field::Text(_))))
        .copied()
        .unwrap_or_else(|| {
            panic!(
                "no text field; lines: {:?}",
                lines.iter().map(|l| &l.text).take(20).collect::<Vec<_>>()
            )
        });
    e.send(Cmd::Fill {
        nid,
        value: query.into(),
        submit: true,
    });
    let (now, lines, _) = wait_page("after submit");
    (now, lines)
}

#[test]
#[ignore]
fn duckduckgo_html_search() {
    let (url, lines) = search(
        "https://html.duckduckgo.com/html/",
        "rust programming language",
    );
    println!(
        "{url}\n{:?}",
        lines.iter().map(|l| &l.text).take(30).collect::<Vec<_>>()
    );
    assert!(
        lines.iter().any(|l| l.text.contains("rust-lang.org")),
        "no results: {url}"
    );
}

#[test]
#[ignore]
fn duckduckgo_address_bar_search_next_and_back() {
    let e = Engine::spawn(100);
    let page = |what: &str| {
        next_page(&e, Duration::from_secs(60)).unwrap_or_else(|| panic!("no page {what}"))
    };
    let dump = |lines: &[Line]| {
        lines
            .iter()
            .map(|l| l.text.clone())
            .take(30)
            .collect::<Vec<_>>()
    };
    e.send(Cmd::Search("rust programming language".into()));
    let first = page("for the search");
    assert!(
        first.iter().any(|l| l.text.contains("rust-lang.org")),
        "no results: {:?}",
        dump(&first)
    );
    let next = first
        .iter()
        .find(|l| l.text.contains("[ Next ]"))
        .and_then(|l| l.links.iter().flatten().next().copied())
        .unwrap_or_else(|| panic!("no Next button: {:?}", dump(&first)));
    e.send(Cmd::Click(next));
    let second = page("after Next");
    assert!(
        second.iter().any(|l| l.text.contains("[ Previous ]")) && second != first,
        "not a second results page: {:?}",
        dump(&second)
    );
    // leave DuckDuckGo, so the resend comes from another site's page
    e.send(Cmd::Open("https://example.com/".into()));
    page("example.com");
    e.send(Cmd::Back);
    // Back onto a POST page shows the cached copy and asks; yes resends it
    let cached =
        next_page(&e, Duration::from_secs(10)).unwrap_or_else(|| panic!("Back sent no page"));
    assert!(
        cached.iter().any(|l| l.text.contains("[ Previous ]"))
            && cached.iter().all(|l| l.links.iter().all(Option::is_none)),
        "cached copy: {:?}",
        dump(&cached)
    );
    e.send(Cmd::Resend);
    let back = page("after resend");
    println!("after resend: {:?}", dump(&back));
    assert!(
        back.iter().any(|l| l.text.contains("[ Previous ]"))
            && back.iter().any(|l| l.links.iter().any(Option::is_some)),
        "resend lost the results: {:?}",
        dump(&back)
    );
}
