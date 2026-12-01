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
fn wait(e: &Engine, mut want: impl FnMut(&Event) -> bool) -> Event {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let ev = e
            .events
            .recv_timeout(left)
            .expect("timed out waiting for engine event");
        if want(&ev) {
            return ev;
        }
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
    let url = page_file(
        "open.html",
        r#"<style>.x{display:none}</style>
        <p class=x>secret</p><p id=t>static</p>
        <script>document.getElementById('t').textContent = 'from js'</script>"#,
    );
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
    assert!(
        t.elapsed() < Duration::from_millis(100),
        "back took {:?}",
        t.elapsed()
    );
}

#[test]
fn late_dom_change_offers_redraw() {
    let url = page_file(
        "late.html",
        r#"<p id=t>early</p>
        <script>setTimeout(() => document.getElementById('t').textContent = 'late', 2500)</script>"#,
    );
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
    let rows: String = (0..100)
        .map(|i| format!("<p style='height:100px;margin:0'>row {i}</p>"))
        .collect();
    let url = page_file(
        "lazy.html",
        &format!(
            r#"{rows}<p id=t>waiting</p>
        <script>new IntersectionObserver(es => es.forEach(x => x.isIntersecting && (x.target.textContent = 'loaded')))
            .observe(document.getElementById('t'))</script>"#
        ),
    );
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_text(&e);
    assert!(lines.contains(&"waiting".to_string()), "{lines:?}");
    e.send(Cmd::Scroll(lines.len() - 5));
    wait(&e, |ev| matches!(ev, Event::Updated));
    e.send(Cmd::Redraw);
    let after = page_text(&e);
    assert!(
        after.contains(&"loaded".to_string()),
        "{:?}",
        &after[after.len() - 3..]
    );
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
    wait(
        &e,
        |ev| matches!(ev, Event::Page { lines, early: false, .. } if lines.first().is_some_and(|l| l.text == "next")),
    );
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "took {:?}",
        t.elapsed()
    );
}

#[test]
fn lazy_content_loads_after_click_far_down_then_scroll_up() {
    // the click's scrollIntoView moves Obscura's window to ~9 900 px; scrolling back to the top must move it back
    let rows: String = (0..100)
        .map(|i| format!("<p style='height:100px;margin:0'>row {i}</p>"))
        .collect();
    let url = page_file(
        "click-lazy.html",
        &format!(
            r##"<p id=t>waiting</p>{rows}
        <a href="#" onclick="new IntersectionObserver(es => es.forEach(x => x.isIntersecting && (x.target.textContent = 'loaded')))
            .observe(document.getElementById('t')); return false">more</a>"##
        ),
    );
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_lines(&e);
    let link = lines
        .iter()
        .find(|l| l.text == "more")
        .and_then(|l| l.links[0])
        .expect("link cell");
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
    let refused = format!(
        "http://{}/",
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
    );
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

#[test]
fn back_and_forward_with_nowhere_to_go_say_so() {
    let e = Engine::spawn(80);
    e.send(Cmd::Open(page_file("ends.html", "<p>only page</p>")));
    page_text(&e);
    e.send(Cmd::Back);
    assert!(
        matches!(wait(&e, |ev| matches!(ev, Event::Error(_))), Event::Error(s) if s == "no earlier page")
    );
    e.send(Cmd::Forward);
    assert!(
        matches!(wait(&e, |ev| matches!(ev, Event::Error(_))), Event::Error(s) if s == "no later page")
    );
}

/// A 30-line page with a link to `b.html` at the end and a `#end` target in the middle.
fn long_page(name: &str) -> String {
    page_file("b.html", "<p>page b</p>");
    let rows: String = (0..30).map(|i| format!("<div>row {i}</div>")).collect();
    page_file(
        name,
        &format!(
            r##"<a id=top href="#end">jump</a>{rows}<h2 id=end>The end</h2><a href="b.html">to b</a>"##
        ),
    )
}

fn link_to(lines: &[tbrowse::layout::Line], text: &str) -> obscura_dom::NodeId {
    lines
        .iter()
        .find(|l| l.text == text)
        .and_then(|l| l.links[0])
        .expect("link cell")
}

fn anchor_at(lines: &[tbrowse::layout::Line], id: &str) -> usize {
    lines
        .iter()
        .position(|l| l.anchors.iter().any(|a| a == id))
        .expect("anchor")
}

/// Debug text of every event up to and including the next one matching `want`.
fn until(e: &Engine, want: impl Fn(&Event) -> bool) -> Vec<String> {
    let mut seen = vec![];
    wait(e, |ev| {
        seen.push(format!("{ev:?}"));
        want(ev)
    });
    seen
}

fn page_event(ev: &Event) -> bool {
    matches!(ev, Event::Page { early: false, .. })
}

#[test]
fn click_loads_like_open() {
    let a = page_file("ca.html", r#"<a href="b.html">to b</a>"#);
    page_file("b.html", "<p>page b</p>");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    let lines = page_lines(&e);
    e.send(Cmd::Click(link_to(&lines, "to b")));
    let log = until(&e, page_event);
    assert!(
        log.iter()
            .any(|s| s.starts_with("Loading") && s.contains("b.html")),
        "{log:?}"
    );
    e.send(Cmd::Back);
    assert_eq!(page_text(&e), [r#"to b"#]);
}

#[test]
fn open_during_a_hung_load_cancels_it() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hung = format!("http://{}/", server.local_addr().unwrap());
    let next = page_file("during.html", "<p>next</p>");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(hung));
    wait(&e, |ev| matches!(ev, Event::Loading(_)));
    e.send(Cmd::Open(next)); // no Esc first
    let t = Instant::now();
    wait(
        &e,
        |ev| matches!(ev, Event::Page { lines, early: false, .. } if lines.first().is_some_and(|l| l.text == "next")),
    );
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "took {:?}",
        t.elapsed()
    );
}

#[test]
fn back_restores_the_scroll_line_and_forward_returns() {
    let a = long_page("sa.html");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    let lines = page_lines(&e);
    e.send(Cmd::Scroll(7));
    e.send(Cmd::Click(link_to(&lines, "to b")));
    assert_eq!(page_text(&e), ["page b"]);
    e.send(Cmd::Back);
    match wait(&e, page_event) {
        Event::Page { top, .. } => assert_eq!(top, Some(7)), // the cached page, instantly
        _ => unreachable!(),
    }
    page_text(&e); // then the reloaded one
    e.send(Cmd::Forward);
    assert_eq!(page_text(&e), ["page b"]);
}

#[test]
fn a_new_navigation_clears_forward() {
    let a = page_file("fwa.html", r#"<a href="b.html">to b</a>"#);
    page_file("b.html", "<p>page b</p>");
    let c = page_file("fwc.html", "<p>page c</p>");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    let lines = page_lines(&e);
    e.send(Cmd::Click(link_to(&lines, "to b")));
    page_text(&e);
    e.send(Cmd::Back);
    page_text(&e);
    page_text(&e);
    e.send(Cmd::Open(c));
    assert_eq!(page_text(&e), ["page c"]);
    e.send(Cmd::Forward); // nothing ahead
    e.send(Cmd::Redraw);
    assert_eq!(page_text(&e), ["page c"]);
}

#[test]
fn same_page_link_jumps_and_back_only_scrolls() {
    let a = long_page("ja.html");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    let lines = page_lines(&e);
    let end = anchor_at(&lines, "end");
    e.send(Cmd::Click(link_to(&lines, "jump")));
    let log = until(&e, page_event);
    assert!(
        !log.iter().any(|s| s.starts_with("Loading")),
        "no reload: {log:?}"
    );
    assert!(
        log.last().unwrap().contains(&format!("top: Some({end})")),
        "{log:?}"
    );
    e.send(Cmd::Back);
    let log = until(&e, |ev| matches!(ev, Event::Scroll(0)));
    assert!(
        !log.iter()
            .any(|s| s.starts_with("Loading") || s.starts_with("Page")),
        "scroll only: {log:?}"
    );
    e.send(Cmd::Forward);
    wait(&e, |ev| matches!(ev, Event::Scroll(t) if *t == end));
}

#[test]
fn open_with_a_fragment_lands_on_the_anchor() {
    let a = long_page("fa2.html");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{a}#end")));
    match wait(&e, page_event) {
        Event::Page { lines, top, .. } => assert_eq!(top, Some(anchor_at(&lines, "end"))),
        _ => unreachable!(),
    }
    e.send(Cmd::Open(format!("{a}#nope")));
    match wait(&e, page_event) {
        Event::Page { top, .. } => assert_eq!(top, Some(0)),
        _ => unreachable!(),
    }
}

// ---- downloads: a raw HTTP server on 127.0.0.1 (Obscura blocks private addresses unless told not to)

/// Routes that take over from `serve`'s own from now on: a URL that changes what it serves.
static SWAPPED: std::sync::Mutex<Vec<(&'static str, Resp)>> = std::sync::Mutex::new(Vec::new());

#[derive(Clone)]
struct Resp {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// Send only this many body bytes, then hold the connection open.
    stall_after: Option<usize>,
}

fn resp(headers: &[(&'static str, &str)], body: impl Into<Vec<u8>>) -> Resp {
    Resp {
        status: "200 OK",
        headers: headers.iter().map(|(k, v)| (*k, v.to_string())).collect(),
        body: body.into(),
        stall_after: None,
    }
}

/// Serves `routes` by request path (404 otherwise) until the test process exits.
fn serve(routes: Vec<(&'static str, Resp)>) -> String {
    use std::io::{Read, Write};
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let routes = std::sync::Arc::new(routes);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let routes = routes.clone();
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut req = vec![];
                let mut buf = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&req)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                let path = line.split(' ').nth(1).unwrap_or("/").to_string();
                let swapped = SWAPPED
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map(|(_, r)| r.clone());
                let Some(r) = swapped.or_else(|| {
                    routes
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map(|(_, r)| r.clone())
                }) else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                };
                let mut head = format!("HTTP/1.1 {}\r\nConnection: close\r\n", r.status);
                for (k, v) in &r.headers {
                    head += &format!("{k}: {v}\r\n")
                }
                if !r.headers.iter().any(|(k, _)| *k == "Content-Length") {
                    head += &format!("Content-Length: {}\r\n", r.body.len())
                }
                let n = r.stall_after.unwrap_or(r.body.len());
                let _ = stream.write_all(format!("{head}\r\n").as_bytes());
                let _ = stream.write_all(&r.body[..n]);
                let _ = stream.flush();
                if r.stall_after.is_some() {
                    std::thread::sleep(Duration::from_secs(120))
                }
            });
        }
    });
    base
}

/// A fresh empty directory as the current one (each nextest test is its own process).
fn workdir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tbrowse-dl-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

fn files(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Wait for the "Save as" question and answer it with `to`; returns the prefilled path.
fn save_as(e: &Engine, to: &str) -> String {
    let Event::SaveAs(prefill) = wait(e, |ev| matches!(ev, Event::SaveAs(_))) else {
        unreachable!()
    };
    e.send(Cmd::Save {
        path: to.into(),
        overwrite: false,
    });
    prefill
}

fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

const ATTACHMENT: &str = "attachment; filename=\"f.bin\"";

#[test]
fn attachment_via_open_is_saved_and_leaves_the_page_and_history() {
    let dir = workdir("open");
    let body = bytes(300_000);
    let base = serve(vec![(
        "/get",
        resp(
            &[
                ("Content-Disposition", ATTACHMENT),
                ("Content-Type", "application/octet-stream"),
            ],
            body.clone(),
        ),
    )]);
    let (a, b) = (
        page_file("da.html", "<p>page a</p>"),
        page_file("db.html", "<p>page b</p>"),
    );
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    page_text(&e);
    e.send(Cmd::Open(b));
    page_text(&e);
    e.send(Cmd::Open(format!("{base}/get")));
    let mut log = vec![];
    wait(&e, |ev| {
        match ev {
            Event::Page { lines, .. } => assert_eq!(
                lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
                ["page b"]
            ),
            Event::SaveAs(_) => e.send(Cmd::Save {
                path: "f.bin".into(),
                overwrite: false,
            }),
            other => log.push(format!("{other:?}")),
        }
        matches!(ev, Event::Saved(_))
    });
    assert!(!log.iter().any(|s| s.starts_with("Error")), "{log:?}");
    assert!(log.iter().any(|s| s.starts_with("Downloading")), "{log:?}");
    assert!(
        log.last().unwrap().contains("saved f.bin (293.0 KB)"),
        "{log:?}"
    );
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), body);
    assert_eq!(files(&dir), ["f.bin"]);
    e.send(Cmd::Back);
    assert_eq!(page_text(&e), ["page a"]); // the download was no history entry
}

#[test]
fn a_file_type_without_disposition_is_named_by_the_url() {
    let dir = workdir("zip");
    let base = serve(vec![(
        "/files/my%20archive.zip",
        resp(&[("Content-Type", "application/zip")], b"PK-bytes".to_vec()),
    )]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/files/my%20archive.zip")));
    save_as(&e, "my archive.zip");
    wait(
        &e,
        |ev| matches!(ev, Event::Saved(s) if s == "saved my archive.zip (8 B)"),
    );
    assert_eq!(
        std::fs::read(dir.join("my archive.zip")).unwrap(),
        b"PK-bytes"
    );
}

#[test]
fn a_redirect_to_an_attachment_is_saved_under_the_final_name() {
    let dir = workdir("redirect");
    let mut redirect = resp(&[], vec![]);
    redirect.status = "302 Found";
    redirect.headers.push(("Location", "/final".into()));
    let base = serve(vec![
        ("/start", redirect),
        (
            "/final",
            resp(
                &[
                    (
                        "Content-Disposition",
                        "attachment; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf",
                    ),
                    ("Content-Type", "application/pdf"),
                ],
                b"%PDF".to_vec(),
            ),
        ),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/start")));
    assert!(save_as(&e, "résumé.pdf").ends_with("résumé.pdf"));
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(std::fs::read(dir.join("résumé.pdf")).unwrap(), b"%PDF");
}

#[test]
fn back_to_a_url_that_now_serves_a_file_saves_it_and_stays() {
    let dir = workdir("back");
    let base = serve(vec![
        (
            "/a",
            resp(&[("Content-Type", "text/html")], "<p>page a</p>"),
        ),
        (
            "/b",
            resp(
                &[("Content-Type", "text/html")],
                r#"<p>page b</p><p><a href="/c">c</a></p>"#,
            ),
        ),
        (
            "/c",
            resp(&[("Content-Type", "text/html")], "<p>page c</p>"),
        ),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/a")));
    page_text(&e);
    e.send(Cmd::Open(format!("{base}/b")));
    page_text(&e);
    SWAPPED.lock().unwrap().push((
        "/a",
        resp(
            &[("Content-Disposition", ATTACHMENT)],
            b"now a file".to_vec(),
        ),
    ));
    e.send(Cmd::Back);
    save_as(&e, "f.bin");
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"now a file");
    let lines = page_lines(&e);
    assert_eq!(
        lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        ["page b", "", "c"]
    ); // the page we left
    e.send(Cmd::Click(link_to(&lines, "c"))); // its links still match the DOM
    assert_eq!(page_text(&e), ["page c"]);
    e.send(Cmd::Back);
    assert_eq!(page_text(&e)[0], "page b");
    e.send(Cmd::Back); // `a` is still in history: it downloads again and finds f.bin
    save_as(&e, "f.bin");
    wait(&e, |ev| matches!(ev, Event::Exists(_)));
    e.send(Cmd::Cancel);
}

fn download_site() -> String {
    serve(vec![
        (
            "/",
            resp(
                &[("Content-Type", "text/html")],
                r#"<p><a href="/dl.bin">get</a></p><p><a href="/other">other</a></p>"#,
            ),
        ),
        (
            "/other",
            resp(&[("Content-Type", "text/html")], "<p>other page</p>"),
        ),
        (
            "/dl.bin",
            resp(
                &[("Content-Type", "application/octet-stream")],
                b"clicked".to_vec(),
            ),
        ),
    ])
}

#[test]
fn a_clicked_link_to_a_file_is_saved_and_the_old_page_keeps_working() {
    let dir = workdir("click");
    let base = download_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    e.send(Cmd::Click(link_to(&lines, "get")));
    save_as(&e, "dl.bin");
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(std::fs::read(dir.join("dl.bin")).unwrap(), b"clicked");
    e.send(Cmd::Click(link_to(&lines, "other")));
    assert_eq!(page_text(&e), ["other page"]);
}

#[test]
fn back_after_a_download_and_another_page_returns_to_the_page_with_the_link() {
    workdir("click-back");
    let base = download_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    e.send(Cmd::Click(link_to(&lines, "get")));
    save_as(&e, "dl.bin");
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    e.send(Cmd::Redraw); // like `r`, a scroll batch or a JS update re-rendering the page we stayed on
    page_text(&e);
    e.send(Cmd::Open(format!("{base}/other")));
    assert_eq!(page_text(&e), ["other page"]);
    e.send(Cmd::Back);
    let Event::Page { url, .. } = wait(&e, |ev| matches!(ev, Event::Page { .. })) else {
        unreachable!()
    };
    assert_eq!(url, format!("{base}/"));
}

#[test]
fn text_and_untyped_responses_are_pages_not_files() {
    let dir = workdir("pages");
    let base = serve(vec![
        (
            "/plain",
            resp(&[("Content-Type", "text/plain")], "just words"),
        ),
        ("/untyped", resp(&[], "<p>untyped page</p>")),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/plain")));
    assert!(page_text(&e).iter().any(|l| l.contains("just words")));
    e.send(Cmd::Open(format!("{base}/untyped")));
    assert_eq!(page_text(&e), ["untyped page"]);
    assert!(files(&dir).is_empty(), "{:?}", files(&dir));
}

fn attachment_site() -> String {
    serve(vec![(
        "/get",
        resp(&[("Content-Disposition", ATTACHMENT)], b"new".to_vec()),
    )])
}

#[test]
fn an_existing_file_is_replaced_only_when_told_to() {
    let dir = workdir("exists");
    std::fs::write(dir.join("f.bin"), "old").unwrap();
    let base = attachment_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    save_as(&e, "f.bin");
    wait(
        &e,
        |ev| matches!(ev, Event::Exists(p) if p.ends_with("f.bin")),
    );
    e.send(Cmd::Save {
        path: "f.bin".into(),
        overwrite: true,
    });
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"new");
    assert_eq!(files(&dir), ["f.bin"]);
}

#[test]
fn cancelling_the_overwrite_question_keeps_the_old_file() {
    let dir = workdir("exists-cancel");
    std::fs::write(dir.join("f.bin"), "old").unwrap();
    let base = attachment_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    save_as(&e, "f.bin");
    wait(&e, |ev| matches!(ev, Event::Exists(_)));
    e.send(Cmd::Cancel);
    wait(&e, page_event);
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"old");
    assert_eq!(files(&dir), ["f.bin"]);
}

#[test]
fn save_as_is_prefilled_with_an_absolute_path_and_esc_writes_nothing() {
    let dir = workdir("ask-cancel");
    let base = attachment_site();
    let (a, b) = (page_file("sa.html", "<p>old page</p>"), base.clone());
    let e = Engine::spawn(80);
    e.send(Cmd::Open(a));
    page_text(&e);
    e.send(Cmd::Open(format!("{b}/get")));
    let Event::SaveAs(prefill) = wait(&e, |ev| matches!(ev, Event::SaveAs(_))) else {
        unreachable!()
    };
    assert!(
        prefill.starts_with(['/', '~']) || prefill.contains(":\\"),
        "{prefill}"
    );
    assert!(prefill.ends_with("f.bin"), "{prefill}");
    e.send(Cmd::Cancel);
    wait(&e, page_event);
    assert!(files(&dir).is_empty(), "{:?}", files(&dir));
    e.send(Cmd::Redraw); // the old page stays
    assert_eq!(
        page_lines(&e)
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>(),
        ["old page"]
    );
}

#[test]
fn save_as_saves_under_the_chosen_name() {
    let dir = workdir("ask-name");
    let base = attachment_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    save_as(&e, "chosen.bin");
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(files(&dir), ["chosen.bin"]);
}

#[test]
#[ignore = "slow: waits past Obscura's 30 s request timeout"]
fn a_save_as_answered_after_30_seconds_still_saves() {
    let dir = workdir("slow-answer");
    let base = attachment_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    wait(&e, |ev| matches!(ev, Event::SaveAs(_)));
    std::thread::sleep(Duration::from_secs(31));
    e.send(Cmd::Save {
        path: "late.bin".into(),
        overwrite: false,
    });
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(files(&dir), ["late.bin"]);
}

#[test]
fn save_as_asks_again_when_the_new_name_exists_too() {
    let dir = workdir("save-as");
    std::fs::write(dir.join("f.bin"), "old").unwrap();
    std::fs::write(dir.join("g.bin"), "also old").unwrap();
    let base = attachment_site();
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    save_as(&e, "f.bin");
    wait(
        &e,
        |ev| matches!(ev, Event::Exists(p) if p.ends_with("f.bin")),
    );
    e.send(Cmd::Save {
        path: "g.bin".into(),
        overwrite: false,
    });
    wait(
        &e,
        |ev| matches!(ev, Event::Exists(p) if p.ends_with("g.bin")),
    );
    e.send(Cmd::Save {
        path: "h.bin".into(),
        overwrite: false,
    });
    wait(&e, |ev| matches!(ev, Event::Saved(_)));
    assert_eq!(files(&dir), ["f.bin", "g.bin", "h.bin"]);
    assert_eq!(std::fs::read(dir.join("h.bin")).unwrap(), b"new");
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"old");
}

#[test]
fn cancel_mid_download_leaves_no_part_file() {
    let dir = workdir("stall");
    let mut r = resp(&[("Content-Disposition", ATTACHMENT)], bytes(1_000_000));
    r.stall_after = Some(100_000);
    let base = serve(vec![("/get", r)]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/get")));
    save_as(&e, "f.bin");
    wait(&e, |ev| matches!(ev, Event::Downloading(_)));
    assert_eq!(files(&dir), ["f.bin.part"]);
    e.send(Cmd::Cancel);
    wait(&e, page_event);
    assert!(files(&dir).is_empty(), "{:?}", files(&dir));
}

// ---- forms

fn html(body: &str) -> Resp {
    resp(&[("Content-Type", "text/html")], body)
}

/// The first cell id on the first line containing `needle`.
fn control(lines: &[tbrowse::layout::Line], needle: &str) -> obscura_dom::NodeId {
    lines
        .iter()
        .find(|l| l.text.contains(needle))
        .and_then(|l| l.links.iter().flatten().next().copied())
        .expect("control cell")
}

fn page_url_and_text(e: &Engine) -> (String, Vec<String>) {
    match wait(e, page_event) {
        Event::Page { url, lines, .. } => (url, lines.into_iter().map(|l| l.text).collect()),
        _ => unreachable!(),
    }
}

fn fill(e: &Engine, lines: &[tbrowse::layout::Line], needle: &str, value: &str, submit: bool) {
    e.send(Cmd::Fill {
        nid: control(lines, needle),
        value: value.into(),
        submit,
    });
}

#[test]
fn fill_and_submit_with_a_submit_button_navigates() {
    let base = serve(vec![
        (
            "/",
            html(
                r#"<form action="/s"><div><input name=q></div><div><input type=submit value=Go></div></form>"#,
            ),
        ),
        ("/s?q=hello+world", html("<p>results</p>")),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "hello world", true);
    let (url, text) = page_url_and_text(&e);
    assert_eq!(
        (url, text),
        (
            format!("{base}/s?q=hello+world"),
            vec!["results".to_string()]
        )
    );
}

#[test]
fn fill_and_submit_without_a_button_submits_a_lone_text_field() {
    let base = serve(vec![
        ("/", html(r#"<form action="/s"><input name=q></form>"#)),
        ("/s?q=x", html("<p>results</p>")),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "x", true);
    assert_eq!(page_text(&e), ["results"]);
}

#[test]
fn two_fields_and_no_button_do_not_submit() {
    let base = serve(vec![(
        "/",
        html(r#"<form action="/s"><div><input name=q></div><div><input name=r></div></form>"#),
    )]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "x", true);
    let (url, _) = page_url_and_text(&e);
    assert_eq!(url, format!("{base}/"));
}

#[test]
fn prevent_default_on_keydown_stops_the_submit() {
    let base = serve(vec![
        (
            "/",
            html(
                r#"<form action="/s"><div><input name=q onkeydown="event.preventDefault()"></div><div><input type=submit></div></form>"#,
            ),
        ),
        ("/s?q=x", html("<p>results</p>")),
    ]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "x", true);
    let (url, text) = page_url_and_text(&e);
    assert_eq!(url, format!("{base}/"));
    assert!(text[0].starts_with("[x_"), "{text:?}");
}

#[test]
fn fill_uses_the_native_setter_and_fires_input_then_change() {
    // like React's value tracker: the instance setter records the value, so a change looks like none to it
    let url = page_file(
        "native.html",
        r#"<input id=q><p id=out>idle</p><script>
        const q = document.getElementById('q'), d = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
        let tracked = '', log = [];
        Object.defineProperty(q, 'value', { get() { return d.get.call(this) }, set(v) { tracked = v; d.set.call(this, v) } });
        q.addEventListener('input', () => log.push(d.get.call(q) !== tracked ? 'input:seen' : 'input:swallowed'));
        q.addEventListener('change', () => { log.push('change'); document.getElementById('out').textContent = log.join(' ') });
    </script>"#,
    );
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "typed", false);
    assert_eq!(
        page_text(&e),
        ["[typed_______________]", "", "input:seen change"]
    );
}

#[test]
fn fill_without_submit_rerenders_with_the_value() {
    let base = serve(vec![(
        "/",
        html(r#"<form action="/s"><input name=q><input type=submit></form>"#),
    )]);
    let e = Engine::spawn(80);
    e.send(Cmd::Open(format!("{base}/")));
    let lines = page_lines(&e);
    fill(&e, &lines, "[___", "kept", false);
    let (url, text) = page_url_and_text(&e);
    assert_eq!(
        (url, text[0].as_str()),
        (format!("{base}/"), "[kept________________][ Submit ]")
    );
}

#[test]
fn select_fill_changes_the_selection_and_fires_change() {
    let url = page_file(
        "select.html",
        r#"<select id=s><option value=a>Apple</option><option value=b>Berry</option></select>
        <p id=out>none</p><script>s.onchange = () => out.textContent = 'changed ' + s.value</script>"#,
    );
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_lines(&e);
    fill(&e, &lines, "▾", "b", false);
    assert_eq!(page_text(&e), ["[Berry ▾]", "", "changed b"]);
}

#[test]
fn clicking_a_checkbox_toggles_it() {
    let url = page_file("check.html", "<input type=checkbox>");
    let e = Engine::spawn(80);
    e.send(Cmd::Open(url));
    let lines = page_lines(&e);
    assert_eq!(lines[0].text, "[ ]");
    e.send(Cmd::Click(control(&lines, "[ ]")));
    assert_eq!(page_text(&e), ["[x]"]);
}

/// GET `/` is a form posting q=one; every POST to `/s` answers "result <body>" with a link and a form posting q=two.
/// Returns the base URL and the POST bodies received so far.
fn post_site() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    std::env::set_var("OBSCURA_ALLOW_PRIVATE_NETWORK", "1");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let seen = bodies.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, seen) = (stream.unwrap(), seen.clone());
            std::thread::spawn(move || {
                let mut req = vec![];
                let mut buf = [0u8; 1024];
                let head_end = loop {
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                while req.len() < head_end + len {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let body = String::from_utf8_lossy(&req[head_end..]).to_string();
                let html = if head.starts_with("POST /s") {
                    seen.lock().unwrap().push(body.clone());
                    format!("result {body} <a href=\"/\">home</a> <form method=post action=/s><input type=hidden name=q value=two><button>Next</button></form>")
                } else {
                    "<form method=post action=/s><input type=hidden name=q value=one><button>Go</button></form>".into()
                };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len()).as_bytes());
            });
        }
    });
    (base, bodies)
}

/// Open `/`, submit to result q=one, then its Next to result q=two, then Back: the cached q=one copy and the resend ask.
fn back_to_a_post_page(e: &Engine, base: String) {
    e.send(Cmd::Open(base));
    e.send(Cmd::Click(control(&page_lines(e), "Go")));
    let one = page_lines(e);
    assert!(one[0].text.contains("result q=one"));
    e.send(Cmd::Click(control(&one, "Next")));
    assert!(page_text(e)[0].contains("result q=two"));
    e.send(Cmd::Back);
    match wait(e, page_event) {
        Event::Page {
            lines,
            links,
            fields,
            ..
        } => {
            assert!(lines[0].text.contains("result q=one"));
            assert!(
                links.is_empty()
                    && fields.is_empty()
                    && lines.iter().all(|l| l.links.iter().all(Option::is_none))
            );
        }
        _ => unreachable!(),
    }
    wait(e, |ev| matches!(ev, Event::Resend));
}

#[test]
fn back_to_a_post_page_shows_a_cached_copy_and_resends_on_yes() {
    let (base, bodies) = post_site();
    let e = Engine::spawn(80);
    back_to_a_post_page(&e, base);
    assert_eq!(*bodies.lock().unwrap(), ["q=one", "q=two"]);
    e.send(Cmd::Resend);
    let fresh = page_lines(&e);
    assert!(
        fresh[0].text.contains("result q=one")
            && fresh.iter().any(|l| l.links.iter().any(Option::is_some))
    );
    assert_eq!(*bodies.lock().unwrap(), ["q=one", "q=two", "q=one"]);
}

#[test]
fn back_to_a_post_page_sends_nothing_without_a_yes() {
    let (base, bodies) = post_site();
    let e = Engine::spawn(80);
    back_to_a_post_page(&e, base);
    e.send(Cmd::Redraw); // asks again instead of drawing the loaded DOM
    wait(&e, |ev| matches!(ev, Event::Resend));
    assert_eq!(*bodies.lock().unwrap(), ["q=one", "q=two"]);
}
