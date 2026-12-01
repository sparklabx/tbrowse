# tbrowse v2 design: links-style text browser on embedded Obscura

## Why

v1 drove `obscura serve` over CDP and drew PNG screenshots in the terminal. Every
frame was request → paint → encode → decode → draw: too slow. v2 embeds the
engine and renders text straight into terminal cells, like links, with real JS.
Priority: speed over beauty.

## Architecture

```
 UI thread                         engine thread
 ┌─────────────────────────┐ cmds  ┌──────────────────────────────────────┐
 │ crossterm: keys, mouse  │ ────▶ │ obscura-browser Page (DOM, V8, net)  │
 │ draw changed lines only │ ◀──── │ hidden check → cell layout → lines   │
 └─────────────────────────┘ lines └──────────────────────────────────────┘
```

- **Engine:** `obscura-browser` from our fork, pinned to a tag (see "Patched
  Obscura"), with the `render` feature on so we can call
  `page.js.accessibility_styles()`. No CDP, no separate process.
- **V8:** prebuilt static lib pulled by `deno_core` (v8 150.4.0). No source build.
- **Threads:** a `Page` and its V8 isolate must stay on one thread.
  The engine thread owns the `Page` and does JS, the hidden check and layout.
  It sends finished lines over a channel. The UI thread only handles input and
  drawing, so it never freezes during loads (Esc cancels, Ctrl+Q quits).
- **Old v1 code** (CDP, viuer, PNG/block renderer) is deleted. It stays in git
  history.

## Rendering

- **Text only.** links-inspired, not links-strict: links prints everything,
  including menus and popups the real page hides. We don't.
- **Hidden elements:** `page.js.accessibility_styles()` decides `display:none`
  and `visibility:hidden`. It tries Obscura's CSS-only fast path, and when that
  declines (animations, shadow DOM, container queries; GitHub always declines)
  it runs a full style + layout pass and reads from it. That render is cached
  until the DOM changes. It runs once per render (load, click, `r`), never on
  scroll. Cost on GitHub releases: ~620 ms cold, ~19 ms cached. Accepted for
  now; optimize only if clicks or `r` feel slow.
- **Layout** is our own, directly in cells, never pixels:
  - Block elements start a line. Inline text wraps at terminal width.
  - `<pre>` keeps spacing. Lists get `•` or `1.`. Headings are bold.
  - Tables become column grids.
  - Flex, grid, floats and CSS sizes are ignored, so a sidebar stacks
    above or below the content.
- **Repaint:** every change re-lays out the whole page (~1 ms), then sends only
  the changed terminal lines.

## JS and interaction

- **Events:** clicks and form commits become real DOM events on the element
  (`globalThis._wrap(nid)`, see below). Before clicking, `scrollIntoView()`
  moves Obscura's window to the element, so things it opens (GitHub's
  collapsed "Assets" sections) are visible and load. Then
  we take the navigation the click queued, if any, and run it through our own
  load (see "Clicks load like Open"); otherwise `settle` and re-render.
- **Early render:** on Open, a page that isn't done after 500 ms
  (like Chrome's paint holding) first shows its HTML + stylesheets laid out,
  before its scripts finish; the real page replaces it when they do. The HTML
  comes from a second GET on the same client (so a one-time link gets used up);
  each stylesheet gets 1 s or is skipped. Clicking a link in it cancels the
  load and opens the link; other clicks are ignored (their ids aren't in the
  real DOM). Back shows cached lines instead.
- **Clicks load like Open:** after the JS click, we take the queued
  navigation and run it through tbrowse's own load, so a link click gets the
  loading line and early render like Open. All links are treated alike.
  Obscura's safety stays: page-initiated `file://` navigations are rejected and
  the referrer is sent. POST navigations (submit buttons such as Star, Sign
  out, cookie Accept) get the loading line but no early render, because the
  early render's extra request is a GET and would show the wrong page.
  `target=_blank` opens in the same tab (no tabs yet).
- **Clicking during a load:** each render keeps a link → absolute URL map,
  sent to the UI with the lines. A link click during any load cancels
  it and opens that link, like Chrome. A non-link click during a load is
  ignored with `still loading — Esc first`, because the page behind the screen
  is being replaced (the engine drops a Click that still arrives, since it would
  run against the new page's DOM and hit the wrong element). Open, Back and
  Forward during a load cancel it and run. `y` reads the same map.
- **`#section` jumps:** the layout records the line where each element
  with an `id` (or `<a name>`) starts. A same-page `#x` link scrolls so that
  line is at the top of the screen, with no reload. Loading a URL with `#x`
  scrolls there once shown, early render included. If the id isn't found, the
  page stays at the top.
- **Late content:** the load event isn't the end: many sites fetch and insert
  content after it. `settle` waits for the page to go quiet, capped at 2 s
  because some never do (animations, polling). JS still running at the cap is
  force-stopped, so one long script can't block tbrowse. The page's JS keeps
  running on the engine thread between user actions. When the DOM changes, the
  status line
  shows `page updated — r`, and `r` re-renders from the current DOM (no refetch).
  No automatic redraw, so text never moves under the reader.
- **Lazy content, in batches:** Obscura's window (viewport) is
  `TBROWSE_BATCH_PX` tall (default 4000 ≈ 5 browser screens), so lazy loaders
  (IntersectionObserver) inside it fire as on a real browser. When the user's
  screen leaves that window, it jumps one batch to where they are
  (`scrollTo`). Positions for this check come from one `evaluate` per render,
  never one per scroll.
- **JS toggle:** dropped. Obscura (`0ecc417`) has no way to load a page without
  running its scripts: every navigation starts the JS runtime.
- **Navigation:** the mouse is always on (Shift+drag to select text), plus
  Tab/Shift+Tab to select links and fields, and Enter to activate. Mouse
  clicks are covered under "UX". Each cell records the id of the link or field
  it belongs to, so a click is a lookup.
- **Forms:** links-style. Fields render in the page, each a clickable cell run:
  text-like inputs `[value____]` (width `size`, else 20, capped to the line;
  password shows `*`), checkbox `[x]`/`[ ]`, radio `(*)`/`( )`, buttons
  `[ label ]` (label: `value`, then `title`, then `alt`, then Submit/Reset),
  select `[selected text ▾]`. A `<textarea>` is not a field. Hidden inputs show
  nothing. Live form state (what scripts or the reader set) is shown, not the
  attribute. Enter or a click: checkboxes, radios and buttons get a real
  `.click()`; text fields open the bottom edit line with the
  current value; a select opens a full-screen option list (j/k/↑/↓, Enter
  picks, Esc cancels). Nothing runs while you type. In a field Enter
  commits and submits, Tab commits and selects the next link or field (like
  Chrome, the text stays), Esc cancels.
  `Cmd::Fill { nid, value, submit }` commits: we set the value through the
  native value setter (so React-controlled inputs accept it), then fire
  `input` and `change`. With `submit` we fire `keydown`, `keypress`, `keyup`
  for Enter; if keydown or keypress was `defaultPrevented` we stop. Otherwise
  implicit submission as in the HTML spec: click the form's first submit button
  unless disabled; with no submit button, `form.requestSubmit()` if the form has
  exactly one text-like field; else nothing. Then the same tail as a click
  (take the queued navigation, or settle and render), once. During a load a
  Fill is dropped like a non-link click. `Event::Page` carries a `fields` map
  (kind, value, select options) for the UI. Not built: placeholders, disabled
  fields, multi-select, file inputs, contenteditable, a multi-line editor,
  autocomplete.
- **Back / Forward:** the laid-out lines of the last 10 pages are cached, so
  Back is instant. The engine reloads that page in the background, then shows
  the fresh page (the cached links point into the old DOM). Each history entry
  stores its scroll line, and Back/Forward restore it. If the reloaded layout
  shifted, it lands on the same line number. A POST page's entry also keeps the
  method and body, and Back/Forward onto it never resends silently: it moves in
  history at once, shows the cached lines with links and fields off (their ids
  point into the DOM of the page we left), and asks `Resend form? (y/n)`. `y`
  re-POSTs; `n` or Esc stays on the cached copy (`cached copy — r to resend`).
  While a cached copy shows, `r` asks again, and clicks, scroll batches and
  resizes leave the loaded DOM alone. Chrome would re-render from its cache;
  Obscura can't load HTML, so that needs a fork patch (deferred). A cold
  `Cmd::Search` first loads the form page without a history entry (a cold POST
  gets DuckDuckGo's bot check).
  A `#section` jump adds an entry with the same URL and a different line; Back
  from it only scrolls, with no reload. Forward mirrors Back: entries are
  pushed on Back and cleared on any new navigation. The blank start page is not
  history; at either end Back/Forward stays put and says `no earlier page` /
  `no later page`.
  Not done: keeping previous pages alive (one `Page` + V8 each, like Chrome's
  back/forward cache). It would make Back exact, but tbrowse stays light on
  memory.
- **Downloads (built):** decided by the response (`Content-Disposition:
  attachment`, or a Content-Type that is not html/xhtml, `text/*`, json or xml;
  no Content-Type is a page), following redirects. Obscura's HTTP client has a
  `document_hook` (our patch) that sees each Document response before its body
  is read; tbrowse's hook (`src/download.rs`, installed in `run`) takes files
  and hands the stream to the engine, so cookies, redirects, referrer and POST
  keep working with one request. The early render's own GET reaches the hook
  too: the first stream wins and the load is cancelled. A download runs inside
  `cancellable` like a load (Esc, Open, Back, Forward, link clicks cancel it).
  Every download first asks (`Event::SaveAs`): the edit line shows
  `Save as: ~/dev/foo.zip`, prefilled with the current directory joined with the
  name (absolute; the home dir, `std::env::home_dir()`, shows as `~`), **Enter**
  saves, **Esc** cancels with nothing written. A leading `~` (alone or before a
  separator) is expanded to home on Enter; a relative path stays relative to the
  current directory. Status lines use the `~` form too. It saves as
  `<path>.part`, renamed on success and
  deleted on cancel or error, so a cancelled overwrite keeps the old file. The
  name is `filename*=UTF-8''…`, else `filename=`, else the URL's last path
  segment, else `download`, cut to what follows the last `/` or `\`. The status
  line shows `downloading foo.zip  12.3 / 40.0 MB  31%  (Esc cancels)` (no
  length: `12.3 MB`; at most ~10 updates a second, no speed), then
  `saved foo.zip (40.0 MB)`; a failure is an error line. The old page stays on
  screen with no history entry. If the chosen file exists the engine asks (`Event::Exists`)
  and the prompt is "Overwrite? y/n": **y** replaces it, **n** opens an editable
  "Save as" line prefilled with the path (asked again if that exists too),
  **Esc** cancels. Not built: a save-link key, `file://` downloads, several
  downloads at once, background downloads.

## UX

| Key | Action |
|---|---|
| `q` / Ctrl+Q | Quit |
| `o` / `O` | Go-to line: `o` empty, `O` prefilled with the current URL. Like Chrome's address bar: a URL or existing path opens; text with whitespace, or without a `.` (other than `localhost[:port]`), is a search; a leading `?` forces a search (`?` alone does nothing). A search is a POST of `q=…` to `https://html.duckduckgo.com/html/` (its GET results are a bot check). No other engine. |
| `r` | Redraw from the current DOM |
| `h` / `←` / Backspace | Back |
| `l` / `→` | Forward |
| `j` / `↓`, `k` / `↑` | Scroll 1 line |
| `d` / `u` | Scroll half a screen down / up |
| `g` / `G`, Home / End | Top / bottom |
| `w` / `b`, Tab / Shift+Tab | Cycle links and fields; a selection scrolled off screen restarts from the first (`w`) or last (`b`) visible one |
| `<` / `>` | Select the first / last link or field on screen, without scrolling |
| Enter | Activate: open a link, click a button/checkbox/radio, edit a text field, open a select's list |
| In a field's edit line | Enter submits, Tab keeps the text and selects the next link or field, Esc cancels |
| In a select list | `j`/`↓`, `k`/`↑` move, Enter picks, Esc cancels |
| At `Resend form? (y/n)` | `y` resends, `n` / Esc keeps the cached copy; other keys, Enter included, are ignored |
| Esc | Cancel a load, a download or an edit line; clear search highlights |
| `/`, `n` / `N` | In-page search, next / previous match |
| `?` | Full-screen help, any key closes it. The one-line help in the status bar stays |
| `y` | Copy the selected link's URL. With no link selected: `no link selected — Y copies the page URL` |
| `Y` | Copy the page URL |

`y` and `Y` with no page loaded show `no page`.

- **Mouse:** the wheel scrolls 3 lines. One click opens a link. On mouse-down the link turns reversed right away and
  the status shows loading, so the click visibly registered. No spinner.
- **Go-to prompt:** `o` is empty, `O` is prefilled with the current URL. Input containing `://` or
  starting with `about:` is used as typed. An existing path on disk becomes
  `file://<absolute>`. Anything else gets `https://`. `tbrowse` with no
  argument opens an empty go-to line.
- **Edit line:** shared by `o`/`O`, `/`, and form fields. `←`/`→` move
  the cursor, Ctrl+`←`/`→` move a word, Ctrl+Backspace deletes the word before
  the cursor. A word stops at URL punctuation `/ . ? & = - _ :` and space, so
  on `https://github.com/foo/bar` it removes `bar`, then `/`, then `foo`.
  Ctrl+Backspace is accepted in both forms terminals send (Backspace+Ctrl, or
  Ctrl+H/0x08). No Ctrl+W, no other readline keys. Written by hand, no crate.
- **Edit line colors:** only basic ANSI colors, never the page's default fg/bg. The edit line is not reversed: bold
  label, text on the normal background, a reversed block cursor. The status bar stays reversed.
- **Status line:** `title — url  [line/total]`, `loading <url> … (Esc cancels)`,
  `page updated — r`, error text, plus `copied <url>` and
  `still loading — Esc first`. Loading and errors stay in the status line
  and the old page stays on screen. Resize re-lays out to the new width.
- **In-page search:** runs on the UI thread over the laid-out lines,
  case-insensitive, with matches in yellow (the current one in reverse video). `/` opens the edit line;
  Enter jumps to the first match at or below the top line (wrapping to the
  start); `n` / `N` step through matches; no match shows `not found: <q>`; Esc
  closes the edit line. Highlights clear when the next page arrives or on Esc
  (the query stays, so `n` shows them again, like less).
- **Clipboard:** OSC 52 via crossterm's `osc52` feature (no new crate), and it works over SSH.
  Works in kitty, WezTerm, iTerm2, Alacritty, foot, Windows Terminal, and tmux
  with `set-clipboard on`. Not in GNOME Terminal or other VTE-based terminals
  (the copy does nothing there).

## Testing

| Level | What | Runner |
|---|---|---|
| Layout | HTML snippet → expected lines. Parse with `obscura-dom`, no V8. | `cargo test` |
| Engine | Local HTML in the real engine: click → settle → assert text | `cargo nextest run` (preferred: a process per test isolates crashes and global state) |
| Real sites | `#[ignore]` smoke tests with loose asserts. Covers GitHub releases assets (open an "Assets" section) and the GitHub org repo link. DuckDuckGo HTML search (`duckduckgo_html_search`: type a query in the page's box; `duckduckgo_address_bar_search_next_and_back`: `Cmd::Search`, Next, Back). | `cargo nextest run --run-ignored only` |

## Milestones

1. **Read-only (done):** load, JS, hidden check, layout, scroll, click links, back,
   `r` redraw, lazy batches. First real-site check: opening a GitHub
   release's "Assets" section shows its download links.
2. **Navigation and UX (done):** clicks through the same load as Open, clicking
   during a load, one-click open, Forward, scroll restore, `#section` jumps,
   edit line, in-page search, `y`/`Y`, `?` help. Clicks get early render too.
3. **Downloads (done):** see the Downloads paragraph under JS and interaction.
4. **DuckDuckGo search (address bar + the form parts DuckDuckGo HTML uses):**
   see the Forms paragraph under JS and interaction and the address-bar rule
   under "UX". Google and DuckDuckGo's JS site are parked, see
   `docs/known-issues.md`.

## Build

Normal setup: a C toolchain (`build-essential` on Debian/Ubuntu, Xcode CLT on
macOS, MSVC on Windows) and plain `cargo build`. Nothing below is needed.

**Optional, only on Linux machines without gcc/clang:** zig works as the C toolchain and linker. Copy
`.env.example` to `.env`, set `ZIG`, then from the repo root run
`set -a; . ./.env; set +a`. The wrappers in `scripts/zig/` drop the
`--target=x86_64-unknown-linux-gnu` flag that zig cannot parse. Verified for a
debug build of `obscura-cli`, release/LTO builds (~4 min cold, ~45 s
incremental), and `cargo install cargo-nextest` + `cargo nextest run`.

## Patched Obscura

tbrowse depends on our fork `sparklabx/obscura` (public), pinned by tag in
`Cargo.toml`. The fork's `tbrowse` branch is upstream `h4ckf0r0day/obscura`
`main` plus our patches, one commit each. We patch without waiting for
upstream; a generic patch may also go upstream as a PR, and once merged the
next sync drops our copy.

Patches (upstream status):
- `inline` (inline-level box) and `flex_row` (flex container with a horizontal
  main axis) on `AccessibilityStyle`, filled on both the layout and the
  cascade-only paths. Line breaks follow computed `display` (the BLOCK tag list
  is only the fallback when a node has no style). Not sent upstream yet.
- `document_hook` on `ObscuraHttpClient` (called for Document requests with the
  final URL, response headers and the unread `reqwest::Response`; it takes the
  response or gives it back) and `pub use reqwest` in obscura-net, for
  downloads. tbrowse-specific, not for upstream.
- obscura-net's HTTP client uses connect and read timeouts instead of a 30 s
  total deadline, which cut off long downloads. Generic; could go upstream.

Obscura main also needs V8 on a big thread stack and `--stack-size` (see
`big_stack_thread` in `src/engine.rs`).

**Local setup:** plain builds use the fork's tag. Only Obscura work needs a
checkout: clone the fork into `./obscura` (gitignored) with remotes `origin` =
upstream and `fork` = ours, on branch `tbrowse`, and build with
`--config .cargo/obscura-local.toml` (e.g. `cargo nextest run --config
.cargo/obscura-local.toml`), which points every `obscura-*` crate at the
checkout. It is opt-in, not `.cargo/config.toml`, because while it is on,
`Cargo.lock` records the crates as paths without the commit hash; any plain
cargo command restores the git entries. `cargo --config … nextest` does not
pass it through; put `--config` after `nextest run`.

**Tags:** `tbrowse-YYYY-MM-DD` (add `-2` for a second one that day), annotated
with the upstream base and the patches, e.g. `-m "upstream efe1c95 + flex-row
layout"`. A tag is never moved or reused: it keeps the pinned commit alive after
a rebase, and `Cargo.lock` records its hash.

**Adding a patch:** commit on `tbrowse` in `./obscura` → run tbrowse's tests
with the opt-in config → push `fork tbrowse`, tag, push the tag → bump `tag =`
in `Cargo.toml`, run a plain cargo build so `Cargo.lock` pins the new hash, and
commit both with the tbrowse change that uses it → add a line above.

**Syncing with upstream** (when tbrowse needs an upstream fix, or about monthly):

```
upstream main:  A──B──C──D──E              fork tbrowse:  C──P1──P2  ← Cargo.toml tag

git fetch origin; git rebase origin/main   (on tbrowse)

upstream main:  A──B──C──D──E
fork tbrowse:                E──P1'──P2'   same patches, replayed on E
```

Then run `cargo nextest run` and the real-site tests (`-j1`), both with the
opt-in config. If they fail,
fix the patch commit or abort and stay on the old tag. If they pass, push
`fork tbrowse --force-with-lease`, tag the new head, push the tag, and bump
`tag =`. A patch upstream has merged drops out during the rebase (git skips it
or it conflicts trivially; drop it) and its line above goes.

## Known limits

- The layout doesn't follow the site's visual design. Short flex rows (nav
  bars, asset rows: every item one line) join onto one line, two spaces apart,
  and wrap at the terminal edge. Big areas (sidebar + main) stay stacked in
  source order, because their items are multi-line. Grid, `flex-wrap`,
  `justify-content` and `row-reverse` order aren't handled.
- Reading positions from JS (`getBoundingClientRect`, `scrollIntoView`) costs a
  full layout per `evaluate` call (~650 ms on GitHub), even when nothing changed.
- Infinite scroll advances one batch at a time.
- Pages whose JS breaks in Obscura stay broken.
- No images (yet). Tabs may come later; until then `target=_blank` opens in
  the same tab.
- No loading spinner (nice to have).
- Table `colspan`/`rowspan` are ignored.

## Spike findings (Nov 2026, Obscura `0ecc417`)

Throwaway spike embedding `obscura-browser`. Numbers are from GitHub releases
(`h4ckf0r0day/obscura/releases`) on a slow network unless noted.

- **Embedding:** `BrowserContext::new` → `Page::new` → `navigate_with_wait` →
  `settle` → `with_dom` works. Text walk of the GitHub DOM: 2–3 ms. Load
  7–14 s, settle 2–3 s. example.com loads in ~0.3–0.7 s.
- **`page.evaluate` takes one expression.** `a; b` is a syntax error and returns
  `null`. Wrap statements in an IIFE: `(()=>{ …; return x })()`.
- **Hidden check:** the fast path `accessibility_styles_without_layout` returns
  `None` on purpose when it can't be sure, and Obscura's own test asserts it. An
  earlier idea to patch it to skip instead was wrong (skipped elements would
  show as visible) and was dropped. `accessibility_styles()` on GitHub: 5 130
  elements, 558 hidden. The render cache is shared: whatever computes layout
  first (JS position reads, `scrollIntoView`), the hidden check after it costs
  ~19 ms. Any DOM change drops it.
- **Rust node → JS element:** `globalThis._wrap(nid)` with `nid = NodeId::index()`
  returns the live element (Obscura's CDP `resolveNode` uses the same).
  JS nodes carry the reverse as `_nid`. Several position reads inside one
  `evaluate` share one layout (7 elements in 24 ms on example.com).
- **GitHub "loading forever" (assets lists):** not an Obscura bug. The 9 asset
  lists sit inside collapsed `<details>` (zero-size, so never visible), and a
  real browser also loads them only when opened. Clicking the summary while it
  is inside Obscura's window loaded the list in ~4 s. Lazy `include-fragment`s
  outside the window never start; inside, they load and get inserted, but
  after `settle` has already returned.
- **IntersectionObserver honors the window:** with a 4000 px viewport, targets at
  100 and 3000 px fire, 6000 doesn't. After `scrollTo(0, 4000)`, 6000 fires.
- **V8 isolates:** two `Page`s in parallel test threads of one process passed
  20/20 runs with plain `cargo test`. So nextest is preferred, not required.
