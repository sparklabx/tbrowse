//! Downloads: telling a file from a page, naming it, the progress text, and the `.part` write.
use obscura_net::reqwest::Response;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use url::Url;

/// A response the engine's hook took: the file name to save under and the unread body.
pub struct Taken {
    pub name: String,
    pub resp: Response,
}

/// Decided by the response: `Content-Disposition: attachment`, or a Content-Type that is not
/// html, text, json or xml. No Content-Type means a page. `headers` has lowercase names.
pub fn is_download(headers: &HashMap<String, String>) -> bool {
    if headers.get("content-disposition").is_some_and(|d| {
        d.trim_start()
            .to_ascii_lowercase()
            .starts_with("attachment")
    }) {
        return true;
    }
    let Some(ct) = headers.get("content-type") else {
        return false;
    };
    let ct = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let page = ct.is_empty()
        || ct.starts_with("text/")
        || ct.ends_with("+json")
        || ct.ends_with("+xml")
        || matches!(
            ct.as_str(),
            "application/xhtml+xml" | "application/json" | "application/xml"
        );
    !page
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `name=value` parameters of a header, split on `;` outside quotes. Names are lowercased, quotes removed.
fn params(header: &str) -> Vec<(String, String)> {
    let (mut parts, mut cur, mut quoted) = (vec![], String::new(), false);
    for c in header.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c)
            }
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    parts
        .iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((
                k.trim().to_ascii_lowercase(),
                v.trim().trim_matches('"').to_string(),
            ))
        })
        .collect()
}

/// `filename*=UTF-8''…`, else `filename=`, else the URL's last path segment, else `download`; always a bare name.
/// shortcut: a non-UTF-8 `filename*` is ignored, upgrade if a server sends one.
pub fn file_name(headers: &HashMap<String, String>, url: &Url) -> String {
    let ps = headers
        .get("content-disposition")
        .map(|d| params(d))
        .unwrap_or_default();
    let get = |k: &str| ps.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let extended = get("filename*").and_then(|v| {
        let mut it = v.splitn(3, '\'');
        let (charset, _lang, text) = (it.next()?, it.next()?, it.next()?);
        charset
            .eq_ignore_ascii_case("utf-8")
            .then(|| percent_decode(text))
            .flatten()
    });
    let from_url = || {
        url.path_segments()?
            .rev()
            .find(|s| !s.is_empty())
            .and_then(percent_decode)
    };
    let raw = [extended, get("filename"), from_url()]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    // server-controlled: keep only what follows the last separator
    let mut name = raw.rsplit(['/', '\\']).next().unwrap_or("").to_string();
    name.retain(|c| !c.is_control());
    // no leading dots (like Chrome): a server mustn't plant `.bashrc`; also turns `.`/`..` into ""
    let name = name.trim_start_matches('.');
    if name.is_empty() {
        "download".into()
    } else {
        name.to_string()
    }
}

const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];

/// The unit index (B, KB, MB, GB) that shows `bytes` as a number below 1024.
fn unit(bytes: u64) -> usize {
    (0..3)
        .find(|&i| bytes < 1024u64.pow(i as u32 + 1))
        .unwrap_or(3)
}

/// `bytes` in unit `u`, without the unit name: bytes are whole numbers, the rest have one decimal.
fn num(bytes: u64, u: usize) -> String {
    let n = bytes as f64 / 1024f64.powi(u as i32);
    if u == 0 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    }
}

/// 1536 -> "1.5 KB".
pub fn size(bytes: u64) -> String {
    let u = unit(bytes);
    format!("{} {}", num(bytes, u), UNITS[u])
}

/// `downloading foo.zip  12.3 / 40.0 MB  31%  (Esc cancels)`; without a length, `12.3 MB`.
pub fn progress(name: &str, done: u64, total: Option<u64>) -> String {
    match total.filter(|&t| t > 0) {
        Some(total) => {
            let u = unit(done.max(total));
            format!(
                "downloading {name}  {} / {} {}  {}%  (Esc cancels)",
                num(done, u),
                num(total, u),
                UNITS[u],
                done * 100 / total
            )
        }
        None => format!("downloading {name}  {}  (Esc cancels)", size(done)),
    }
}

pub fn saved(name: &str, bytes: u64) -> String {
    format!("saved {name} ({})", size(bytes))
}

/// `path` for the reader: `home` as a leading path component becomes `~`.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// The reverse of `tilde`: a leading `~` alone or before a separator is `home`.
/// shortcut: a file literally named `~` can't be typed this way, write `./~`.
pub fn untilde(s: &str, home: Option<&Path>) -> PathBuf {
    let rest = s
        .strip_prefix('~')
        .filter(|r| r.is_empty() || r.starts_with('/') || (cfg!(windows) && r.starts_with('\\')));
    match (home, rest) {
        (Some(h), Some(r)) => h.join(r.get(1..).unwrap_or("")),
        _ => s.into(),
    }
}

/// Deletes the `.part` file unless the write finished; so a cancelled (dropped) save leaves nothing.
struct Part(PathBuf, bool);

impl Drop for Part {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Stream `resp` into `<path>.part`, then rename over `path`. `progress(done, total)` runs at the start
/// and at most ten times a second. Returns the bytes written.
/// shortcut: blocking std::fs writes on the engine thread, upgrade if slow disks stall Esc.
pub async fn save(
    mut resp: Response,
    path: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> io::Result<u64> {
    let mut part_name = path.as_os_str().to_owned();
    part_name.push(".part");
    let mut part = Part(part_name.into(), false);
    let mut file = std::fs::File::create(&part.0)?;
    let total = resp.content_length();
    progress(0, total);
    let (mut done, mut last) = (0u64, Instant::now());
    while let Some(chunk) = resp.chunk().await.map_err(io::Error::other)? {
        file.write_all(&chunk)?;
        done += chunk.len() as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            progress(done, total);
            last = Instant::now();
        }
    }
    drop(file);
    std::fs::rename(&part.0, path)?;
    part.1 = true;
    Ok(done)
}
