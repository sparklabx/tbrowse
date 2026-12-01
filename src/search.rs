//! In-page search over laid-out lines.
use crate::layout::Line;
use unicode_width::UnicodeWidthChar;

/// A match on one line, as terminal cells `start..end`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// Lowercase one char to one char, so char positions stay aligned with the original.
/// shortcut: chars that lowercase to several (e.g. 'İ') only match their first part.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Case-insensitive matches in reading order, not overlapping. Empty query: none.
pub fn find(lines: &[Line], query: &str) -> Vec<Match> {
    let q: Vec<char> = query.chars().map(fold).collect();
    let mut out = vec![];
    if q.is_empty() {
        return out;
    }
    for (line, l) in lines.iter().enumerate() {
        let chars: Vec<char> = l.text.chars().collect();
        // cell where each char starts, plus the end
        let mut cells = vec![0];
        for c in &chars {
            cells.push(cells.last().unwrap() + c.width().unwrap_or(0))
        }
        let folded: Vec<char> = chars.iter().map(|&c| fold(c)).collect();
        let mut i = 0;
        while i + q.len() <= folded.len() {
            if folded[i..i + q.len()] == q[..] {
                out.push(Match {
                    line,
                    start: cells[i],
                    end: cells[i + q.len()],
                });
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    out
}
