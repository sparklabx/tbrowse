use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tbrowse::download::{file_name, is_download, progress, saved, size, tilde, untilde};
use url::Url;

fn name(cd: Option<&str>, url: &str) -> String {
    let h: HashMap<String, String> = cd
        .map(|v| ("content-disposition".to_string(), v.to_string()))
        .into_iter()
        .collect();
    file_name(&h, &Url::parse(url).unwrap())
}

fn dl(headers: &[(&str, &str)]) -> bool {
    is_download(
        &headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

#[test]
fn names_are_bare() {
    assert_eq!(
        name(
            Some("attachment; filename=\"../../etc/passwd\""),
            "http://x/a"
        ),
        "passwd"
    );
    assert_eq!(
        name(Some("attachment; filename=\"a\\b\""), "http://x/a"),
        "b"
    );
    assert_eq!(
        name(
            Some("attachment; filename*=UTF-8''..%2F..%2Fx.txt"),
            "http://x/a"
        ),
        "x.txt"
    );
    assert_eq!(
        name(Some("attachment; filename=\"..\""), "http://x/a"),
        "download"
    );
    assert_eq!(
        name(Some("attachment; filename=\".\""), "http://x/a"),
        "download"
    );
    assert_eq!(name(None, "http://x/dir/%2E%2E"), "download");
    assert_eq!(
        name(Some("attachment; filename=\".bashrc\""), "http://x/a"),
        "bashrc"
    );
    assert_eq!(
        name(Some("attachment; filename=\"...\""), "http://x/a"),
        "download"
    );
}

#[test]
fn name_sources_in_order() {
    let both = "attachment; filename=\"plain.txt\"; filename*=UTF-8''caf%C3%A9.txt";
    assert_eq!(name(Some(both), "http://x/u.bin"), "café.txt");
    assert_eq!(
        name(Some("attachment; filename=a b.txt"), "http://x/u.bin"),
        "a b.txt"
    );
    assert_eq!(
        name(
            Some("attachment; filename=\"semi;colon.txt\""),
            "http://x/u.bin"
        ),
        "semi;colon.txt"
    );
    assert_eq!(
        name(Some("attachment"), "http://x/files/my%20file.zip?x=1"),
        "my file.zip"
    );
    assert_eq!(name(None, "http://x/files/last.zip/"), "last.zip");
}

#[test]
fn empty_names_become_download() {
    assert_eq!(name(None, "http://x/"), "download");
    assert_eq!(
        name(Some("attachment; filename=\"\""), "http://x"),
        "download"
    );
}

#[test]
fn detection_follows_the_response() {
    assert!(dl(&[
        ("content-disposition", "Attachment; filename=a.txt"),
        ("content-type", "text/plain")
    ]));
    assert!(dl(&[("content-type", "application/zip")]));
    assert!(dl(&[("content-type", "application/octet-stream")]));
    assert!(dl(&[("content-type", "image/png")]));
    assert!(!dl(&[]));
    assert!(!dl(&[("content-type", "text/html; charset=utf-8")]));
    assert!(!dl(&[("content-type", "text/plain")]));
    assert!(!dl(&[("content-type", "application/xhtml+xml")]));
    assert!(!dl(&[("content-type", "application/json")]));
    assert!(!dl(&[("content-type", "application/ld+json")]));
    assert!(!dl(&[("content-type", "application/xml")]));
    assert!(!dl(&[("content-type", "image/svg+xml")]));
    assert!(!dl(&[
        ("content-disposition", "inline"),
        ("content-type", "text/html")
    ]));
}

#[test]
fn tilde_replaces_home_only_as_a_prefix() {
    let home = Path::new("/home/u");
    let t = |p: &str| tilde(Path::new(p), Some(home));
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(t("/home/u"), "~");
    assert_eq!(t("/home/u/dev/foo.zip"), format!("~{sep}dev{sep}foo.zip"));
    assert_eq!(t("/home/user/foo.zip"), "/home/user/foo.zip"); // not a path prefix
    assert_eq!(t("/tmp/foo.zip"), "/tmp/foo.zip");
    assert_eq!(tilde(Path::new("/home/u/x"), None), "/home/u/x");
}

#[test]
fn untilde_expands_a_leading_tilde_only() {
    let home = Some(Path::new("/home/u"));
    let u = |s: &str| untilde(s, home);
    assert_eq!(u("~"), PathBuf::from("/home/u"));
    assert_eq!(u("~/x"), Path::new("/home/u").join("x"));
    assert_eq!(u("x"), PathBuf::from("x"));
    assert_eq!(u("/abs"), PathBuf::from("/abs"));
    assert_eq!(u("~foo"), PathBuf::from("~foo"));
    assert_eq!(untilde("~/x", None), PathBuf::from("~/x"));
}

#[test]
fn progress_text() {
    let mb = 1024 * 1024;
    assert_eq!(
        progress("foo.zip", mb * 123 / 10, Some(40 * mb)),
        "downloading foo.zip  12.3 / 40.0 MB  30%  (Esc cancels)"
    );
    assert_eq!(
        progress("foo.zip", mb * 123 / 10, None),
        "downloading foo.zip  12.3 MB  (Esc cancels)"
    );
    assert_eq!(
        progress("a", 0, Some(500)),
        "downloading a  0 / 500 B  0%  (Esc cancels)"
    );
    assert_eq!(
        progress("a", 1536, Some(3 * 1024)),
        "downloading a  1.5 / 3.0 KB  50%  (Esc cancels)"
    );
    assert_eq!(size(0), "0 B");
    assert_eq!(size(1023), "1023 B");
    assert_eq!(size(1024), "1.0 KB");
    assert_eq!(size(5 * 1024 * mb), "5.0 GB");
    assert_eq!(saved("foo.zip", 40 * mb), "saved foo.zip (40.0 MB)");
}
