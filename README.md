# tbrowse

A links-style web browser for the terminal that runs real JavaScript. The engine is
[Obscura](https://github.com/sparklabx/obscura) (Rust + V8), embedded in tbrowse: there is no
separate process to install or start. Design: `docs/design.md`.

<!-- screenshot: docs/screenshot.png -->

## Install

Download a build from GitHub Releases (Linux x86_64, macOS Apple Silicon), unpack it and put
`tbrowse` on your `PATH`.

### Build from source

You need Rust (https://rustup.rs) and a C toolchain (`build-essential` on Debian/Ubuntu, Xcode
command line tools on macOS). On a Linux machine without gcc/clang you can use zig as the C
toolchain: from the repo root run `set -a && . ./.env.example && set +a` before `cargo`.

```
cargo build --release     # binary: target/release/tbrowse
```

## Usage

```
tbrowse <url|file>
tbrowse                   # opens an empty go-to line
```

The go-to line (`o` / `O`) works like Chrome's address bar. A URL or an existing path opens.
Text with whitespace, or without a `.` (other than `localhost[:port]`), is a search on
DuckDuckGo; a leading `?` forces a search. Press `?` in the browser for the key help.

## Keys

| Key | Action |
|---|---|
| `q` / Ctrl+Q | Quit |
| `o` | Go to a URL, file or search (empty line) |
| `O` | Same, with the current URL filled in |
| `r` | Redraw from the current DOM (the status bar says `page updated — r` when it changed) |
| `h` / `←` / Backspace | Back |
| `l` / `→` | Forward |
| `j` / `↓`, `k` / `↑` | Scroll 1 line |
| `d` / `u` | Scroll half a screen down / up |
| `g` / `G`, Home / End | Top / bottom |
| `w` / `b`, Tab / Shift+Tab | Select next / previous link or field |
| `<` / `>` | Select the first / last link or field on screen |
| Enter | Open the selected link, edit a text field, open a select list, click a button or checkbox |
| `/` | Find in the page |
| `n` / `N` | Next / previous match |
| `y` | Copy the selected link's URL |
| `Y` | Copy the page URL |
| `?` | Full-screen help; any key closes it |
| Esc | Cancel a load or download, close an edit line, clear search highlights |

In an edit line: `←` / `→` move, Ctrl+`←` / `→` move by word, Home / End, Delete, Backspace,
Ctrl+Backspace deletes a word. In a text field's edit line, Enter submits the form, Tab keeps the
text and selects the next link or field, Esc cancels. In a select list, `j` / `k` or `↓` / `↑`
move, Enter picks, Esc cancels.

Prompts: `Resend form? (y/n)` asks before a POST page is resent. A download asks for a path
first; if the file exists, `Overwrite? y/n` follows (`n` opens an editable "Save as" line).

Mouse: the wheel scrolls, a click opens a link or field. Shift+drag selects text.

## Limits

No side-by-side columns (layout follows the HTML order), no images, no tabs, and some scripted
sites do not work. See `docs/known-issues.md`.

## Testing

```
cargo nextest run                      # unit and local tests
cargo nextest run --run-ignored only   # real-site tests (network, slow)
```

## License

Apache-2.0, see `LICENSE` and `NOTICE`.
