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

- **Engine:** official `obscura-browser` as a git dependency pinned to a commit,
  with the `render` feature on so we can call `page.js.accessibility_styles()`.
  No fork, no patches, no CDP, no separate process.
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
  `process_pending_navigation()` follows a link if the click queued one
  (`settle` does not), then `settle` and re-render.
- **Late content:** `settle` only treats pending network as activity for ~1 s,
  so slow fetches land after we've rendered. The page's JS keeps running on the
  engine thread between user actions. When the DOM changes, the status line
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
  Tab/Shift+Tab or a mouse click to select links and fields, and Enter to
  activate. Each cell records the id of the link or field it belongs to, so a
  click is a lookup.
- **Forms:** links-style. Enter on a field opens a bottom edit line. Nothing
  runs while you type. On commit we set the value through the native value
  setter (so React-controlled inputs accept it), then fire `input` and
  `change`. One settle, one render.
- **Back:** the laid-out lines of the last 10 pages are cached, so back is
  instant. The engine reloads that page in the background, then shows the
  fresh page (the cached links point into the old DOM).
  Not done: keeping previous pages alive (one `Page` + V8 each, like Chrome's
  back/forward cache). It would make Back exact, but tbrowse stays light on
  memory.
- **Downloads:** decided by the response (`Content-Disposition: attachment` or
  non-HTML/text), following redirects. They save to the current directory with
  a progress line. If the file exists, the prompt is "Overwrite? y/n". **n**
  opens an editable "Save as" line prefilled with the path, and **Esc** cancels.

## Testing

| Level | What | Runner |
|---|---|---|
| Layout | HTML snippet → expected lines. Parse with `obscura-dom`, no V8. | `cargo test` |
| Engine | Local HTML in the real engine: click → settle → assert text | `cargo nextest run` (preferred: a process per test isolates crashes and global state) |
| Real sites | `#[ignore]` smoke tests with loose asserts. Covers GitHub releases assets (open an "Assets" section), DuckDuckGo HTML, one docs page, and google.com (bot checks may block it). | `cargo nextest run --run-ignored only` |

## Milestones

1. **Read-only:** load, JS, hidden check, layout, scroll, click links, back,
   `r` redraw, lazy batches. First real-site check: opening a GitHub
   release's "Assets" section shows its download links.
2. **Forms.**
3. **Downloads.**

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

tbrowse builds against the local `./obscura` checkout (Obscura `main`, past the
pinned `0ecc417`) via `[patch."https://github.com/h4ckf0r0day/obscura"]` in
`Cargo.toml`. The patch adds `inline` (inline-level box) and `flex_row` (flex
container with a horizontal main axis) to `AccessibilityStyle`, filled on both
the layout and the cascade-only paths. Line breaks follow computed `display`
(the BLOCK tag list is only the fallback when a node has no style). Upstream PR
pending. Obscura main also needs V8 on a big thread stack and
`--stack-size` (see `big_stack_thread` in `src/engine.rs`).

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
- No images (yet), no tabs.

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
