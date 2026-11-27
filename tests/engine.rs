use std::time::{Duration, Instant};
use tbrowse::engine::{Cmd, Engine, Event};

fn page_file(name: &str, html: &str) -> String {
    let dir = std::env::temp_dir().join(format!("tbrowse-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, html).unwrap();
    format!("file://{}", path.display())
}

/// Next event matching `want`, skipping others. Panics after 20 s.
fn wait(e: &Engine, want: impl Fn(&Event) -> bool) -> Event {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let ev = e.events.recv_timeout(left).expect("timed out waiting for engine event");
        if want(&ev) { return ev }
    }
}

fn page_text(e: &Engine) -> Vec<String> {
    match wait(e, |ev| matches!(ev, Event::Page { early: false, .. })) {
        Event::Page { lines, .. } => lines.into_iter().map(|l| l.text).collect(),
        _ => unreachable!(),
    }
}

#[test]
fn open_runs_js_and_skips_css_hidden() {
    let url = page_file("open.html", r#"<style>.x{display:none}</style>
        <p class=x>secret</p><p id=t>static</p>
        <script>document.getElementById('t').textContent = 'from js'</script>"#);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    assert_eq!(page_text(&e), ["from js"]);
}

fn page_lines(e: &Engine) -> Vec<tbrowse::layout::Line> {
    match wait(e, |ev| matches!(ev, Event::Page { early: false, .. })) {
        Event::Page { lines, .. } => lines,
        _ => unreachable!(),
    }
}

#[test]
fn click_follows_link_and_back_is_instant() {
    page_file("b.html", "<p>page b</p>");
    let a = page_file("a.html", r#"<p>page a</p><a href="b.html">to b</a>"#);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    let lines = page_lines(&e);
    let link = lines[2].links[0].expect("link cell");
    e.send(Cmd::Click(link));
    assert_eq!(page_text(&e), ["page b"]);
    let t = Instant::now();
    e.send(Cmd::Back);
    assert_eq!(page_text(&e), ["page a", "", "to b"]);
    assert!(t.elapsed() < Duration::from_millis(100), "back took {:?}", t.elapsed());
}

#[test]
fn late_dom_change_offers_redraw() {
    let url = page_file("late.html", r#"<p id=t>early</p>
        <script>setTimeout(() => document.getElementById('t').textContent = 'late', 2500)</script>"#);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    assert_eq!(page_text(&e), ["early"]);
    wait(&e, |ev| matches!(ev, Event::Updated));
    e.send(Cmd::Redraw);
    assert_eq!(page_text(&e), ["late"]);
}

#[test]
fn lazy_content_loads_when_the_screen_reaches_its_batch() {
    // 100 lines of 100 px; the observed target sits at ~9 900 px, beyond the first 4 000 px batch
    let rows: String = (0..100).map(|i| format!("<p style='height:100px;margin:0'>row {i}</p>")).collect();
    let url = page_file("lazy.html", &format!(r#"{rows}<p id=t>waiting</p>
        <script>new IntersectionObserver(es => es.forEach(x => x.isIntersecting && (x.target.textContent = 'loaded')))
            .observe(document.getElementById('t'))</script>"#));
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_text(&e);
    assert!(lines.contains(&"waiting".to_string()), "{lines:?}");
    e.send(Cmd::Scroll(lines.len() - 5));
    wait(&e, |ev| matches!(ev, Event::Updated));
    e.send(Cmd::Redraw);
    let after = page_text(&e);
    assert!(after.contains(&"loaded".to_string()), "{:?}", &after[after.len() - 3..]);
}

#[test]
fn cancel_abandons_a_hung_load() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); // accepts, never answers
    let hung = format!("http://{}/", server.local_addr().unwrap());
    let next = page_file("next.html", "<p>next</p>");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(hung));
    wait(&e, |ev| matches!(ev, Event::Loading(_)));
    e.send(Cmd::Cancel);
    e.send(Cmd::Open(next));
    let t = Instant::now();
    wait(&e, |ev| matches!(ev, Event::Page { lines, early: false, .. } if lines.first().is_some_and(|l| l.text == "next")));
    assert!(t.elapsed() < Duration::from_secs(5), "took {:?}", t.elapsed());
}

#[test]
fn lazy_content_loads_after_click_far_down_then_scroll_up() {
    // the click's scrollIntoView moves Obscura's window to ~9 900 px; scrolling back to the top must move it back
    let rows: String = (0..100).map(|i| format!("<p style='height:100px;margin:0'>row {i}</p>")).collect();
    let url = page_file("click-lazy.html", &format!(r##"<p id=t>waiting</p>{rows}
        <a href="#" onclick="new IntersectionObserver(es => es.forEach(x => x.isIntersecting && (x.target.textContent = 'loaded')))
            .observe(document.getElementById('t')); return false">more</a>"##));
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_lines(&e);
    let link = lines.iter().find(|l| l.text == "more").and_then(|l| l.links[0]).expect("link cell");
    e.send(Cmd::Click(link));
    page_lines(&e);
    e.send(Cmd::Scroll(0));
    wait(&e, |ev| matches!(ev, Event::Updated));
    e.send(Cmd::Redraw);
    assert_eq!(page_text(&e)[0], "loaded");
}

#[test]
fn failed_open_adds_no_back_entry() {
    let a = page_file("fa.html", "<p>page a</p>");
    let b = page_file("fb.html", "<p>page b</p>");
    let refused = format!("http://{}/", std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    page_text(&e);
    e.send(Cmd::Open(b));
    page_text(&e);
    e.send(Cmd::Open(refused));
    wait(&e, |ev| matches!(ev, Event::Error(_)));
    page_text(&e); // the failed open still re-renders
    e.send(Cmd::Back);
    assert_eq!(page_text(&e), ["page a"]);
}
