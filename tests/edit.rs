use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tbrowse::edit::Edit;

fn press(e: &mut Edit, code: KeyCode, mods: KeyModifiers) -> bool {
    e.key(KeyEvent::new(code, mods))
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

#[test]
fn ctrl_backspace_removes_one_url_part_at_a_time() {
    for (code, name) in [
        (KeyCode::Backspace, "ctrl+backspace"),
        (KeyCode::Char('h'), "ctrl+h (0x08)"),
    ] {
        let mut e = Edit::new("https://github.com/foo/bar".into());
        let mut seen = vec![];
        for _ in 0..3 {
            press(&mut e, code, CTRL);
            seen.push(e.text.clone());
        }
        assert_eq!(
            seen,
            [
                "https://github.com/foo/",
                "https://github.com/foo",
                "https://github.com/"
            ],
            "{name}"
        );
    }
}

#[test]
fn typing_and_arrows_edit_at_the_cursor() {
    let mut e = Edit::new("ac".into());
    press(&mut e, KeyCode::Left, NONE);
    press(&mut e, KeyCode::Char('b'), NONE);
    assert_eq!((e.text.as_str(), e.cursor), ("abc", 2));
    press(&mut e, KeyCode::Backspace, NONE);
    assert_eq!((e.text.as_str(), e.cursor), ("ac", 1));
    press(&mut e, KeyCode::Home, NONE);
    assert_eq!(e.cursor, 0);
    press(&mut e, KeyCode::Backspace, NONE); // nothing before the cursor
    press(&mut e, KeyCode::End, NONE);
    press(&mut e, KeyCode::Right, NONE); // already at the end
    assert_eq!((e.text.as_str(), e.cursor), ("ac", 2));
}

#[test]
fn ctrl_arrows_move_by_word_and_cursor_counts_chars() {
    let mut e = Edit::new("日本/語 x".into());
    press(&mut e, KeyCode::Left, CTRL); // x
    assert_eq!(e.cursor, 5);
    press(&mut e, KeyCode::Left, CTRL); // the space
    press(&mut e, KeyCode::Left, CTRL); // 語
    assert_eq!(e.cursor, 3);
    press(&mut e, KeyCode::Right, CTRL);
    assert_eq!(e.cursor, 4);
    press(&mut e, KeyCode::Char('!'), NONE);
    assert_eq!(e.text, "日本/語! x");
}

#[test]
fn other_keys_are_not_handled() {
    let mut e = Edit::new("x".into());
    assert!(!press(&mut e, KeyCode::Enter, NONE));
    assert!(!press(&mut e, KeyCode::Esc, NONE));
    assert!(!press(&mut e, KeyCode::Char('w'), CTRL)); // no readline keys
    assert_eq!(e.text, "x");
}
