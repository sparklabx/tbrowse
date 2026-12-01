use tbrowse::layout::Line;
use tbrowse::search::{find, Match};

fn lines(texts: &[&str]) -> Vec<Line> {
    texts
        .iter()
        .map(|t| Line {
            text: t.to_string(),
            ..Default::default()
        })
        .collect()
}

#[test]
fn matches_ignore_case_and_do_not_overlap() {
    let m = find(&lines(&["Foo bar", "", "xFOOfoo"]), "foo");
    assert_eq!(
        m,
        [
            Match {
                line: 0,
                start: 0,
                end: 3
            },
            Match {
                line: 2,
                start: 1,
                end: 4
            },
            Match {
                line: 2,
                start: 4,
                end: 7
            },
        ]
    );
    assert_eq!(find(&lines(&["aaa"]), "aa").len(), 1);
}

#[test]
fn ranges_are_cells_not_chars() {
    // each CJK char takes 2 cells
    let m = find(&lines(&["日本語 本"]), "本");
    assert_eq!(
        m,
        [
            Match {
                line: 0,
                start: 2,
                end: 4
            },
            Match {
                line: 0,
                start: 7,
                end: 9
            }
        ]
    );
}

#[test]
fn empty_query_or_no_match_is_empty() {
    assert!(find(&lines(&["abc"]), "").is_empty());
    assert!(find(&lines(&["abc"]), "z").is_empty());
}
