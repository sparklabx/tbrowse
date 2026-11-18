//! Real-site smoke tests, loose asserts. Run with `cargo nextest run --run-ignored only`.
use std::time::{Duration, Instant};
use tbrowse::engine::{Cmd, Engine, Event};
use tbrowse::layout::Line;

fn next_page(e: &Engine, timeout: Duration) -> Option<Vec<Line>> {
    let end = Instant::now() + timeout;
    loop {
        match e.events.recv_timeout(end.saturating_duration_since(Instant::now())).ok()? {
            Event::Page { lines, .. } => return Some(lines),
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
