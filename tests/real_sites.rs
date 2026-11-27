//! Real-site smoke tests, loose asserts. Run with `cargo nextest run --run-ignored only`.
use std::time::{Duration, Instant};
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::Line;

fn next_page(e: &Engine, timeout: Duration) -> Option<Vec<Line>> {
    let end = Instant::now() + timeout;
    loop {
        match e.events.recv_timeout(end.saturating_duration_since(Instant::now())).ok()? {
            Event::Page { lines, early: false, .. } => return Some(lines),
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    }
}

#[test]
#[ignore]
fn github_release_assets_open() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open("https://github.com/h4ckf0r0day/obscura/releases".into()));
    let lines = next_page(&e, Duration::from_secs(60)).expect("releases page");
    let assets = lines.iter().find(|l| l.text.starts_with('▸') && l.text.contains("Assets")).expect("an Assets summary");
    e.send(Cmd::Click(assets.links[0].expect("summary is clickable")));
    let has_download = |ls: &[Line]| ls.iter().any(|l| l.text.contains(".tar.gz") || l.text.contains(".zip"));
    let mut lines = next_page(&e, Duration::from_secs(60)).expect("after click");
    let end = Instant::now() + Duration::from_secs(30);
    while !has_download(&lines) && Instant::now() < end {
        e.send(Cmd::Redraw);
        lines = next_page(&e, Duration::from_secs(10)).expect("redraw");
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(has_download(&lines), "no download links after opening Assets");
}

#[test]
#[ignore]
fn github_release_show_all_assets() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open("https://github.com/BurntSushi/ripgrep/releases".into()));
    let lines = next_page(&e, Duration::from_secs(60)).expect("releases page");
    let assets = |ls: &[Line]| ls.iter().filter(|l| l.text.contains("ripgrep-")).count();
    let before = assets(&lines);
    let show_all = lines.iter().find(|l| l.text.contains("Show all")).expect("a Show all button");
    e.send(Cmd::Click(show_all.links.iter().flatten().next().copied().expect("button is clickable")));
    let mut lines = next_page(&e, Duration::from_secs(60)).expect("after click");
    let end = Instant::now() + Duration::from_secs(30);
    while assets(&lines) <= before && Instant::now() < end {
        e.send(Cmd::Redraw);
        lines = next_page(&e, Duration::from_secs(10)).expect("redraw");
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(assets(&lines) > before, "still {before} assets after Show all");
}

#[test]
#[ignore]
fn github_org_repo_link_navigates() {
    let e = Engine::spawn(100);
    e.send(Cmd::Open("https://github.com/orgs/sparklabx/repositories".into()));
    let lines = next_page(&e, Duration::from_secs(60)).expect("org page");
    let link = lines.iter().find(|l| l.text.contains("drawio-ai-kit")).expect("a drawio-ai-kit line");
    e.send(Cmd::Click(link.links.iter().flatten().next().copied().expect("repo name is a link")));
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        match e.events.recv_timeout(end.saturating_duration_since(Instant::now())).expect("page after click") {
            Event::Page { url, early: false, .. } => { assert_eq!(url, "https://github.com/sparklabx/drawio-ai-kit"); break }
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
    e.send(Cmd::Open("https://github.com/BurntSushi/ripgrep/releases".into()));
    let lines = loop {
        match e.events.recv_timeout(Duration::from_secs(60)).expect("an early render") {
            Event::Page { lines, early: true, .. } => break lines,
            Event::Page { .. } => panic!("the real page came before the early render"),
            Event::Error(err) => panic!("{err}"),
            _ => {}
        }
    };
    println!("early render after {:?}, {} lines", start.elapsed(), lines.len());
    assert!(lines.iter().any(|l| l.text.contains("ripgrep")), "no page text");
    // GitHub's header menus are hidden only by external CSS
    assert!(!lines.iter().any(|l| l.text.contains("Customer Stories")), "CSS-hidden menus showing");
    assert!(next_page(&e, Duration::from_secs(60)).is_some(), "no real page after the early one");
}
