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

- **Engine:** `obscura-browser` as a git dependency pinned to a commit. The
  `paint` feature is on so we can call `accessibility_styles_without_layout`.
  We never call paint, but it's already compiled in if we add images later.
  No CDP, no separate process.
- **V8:** prebuilt static lib pulled by `deno_core` (v8 150.4.0). No source build.
- **Threads:** V8 allows one isolate per process and must stay on one thread.
  The engine thread owns the `Page` and does JS, the hidden check and layout.
  It sends finished lines over a channel. The UI thread only handles input and
  drawing, so it never freezes during loads (Esc cancels, Ctrl+Q quits).
- **Old v1 code** (CDP, viuer, PNG/block renderer) is deleted. It stays in git
  history.

## Rendering

- **Text only.** links-inspired, not links-strict: links prints everything,
  including menus and popups the real page hides. We don't.
- **Hidden elements:** Obscura's CSS cascade decides `display:none` and
  `visibility:hidden` (stylesheets included, rule-indexed matching). It runs
  once per load or settle, never on scroll.
- **Layout** is our own, directly in cells, never pixels:
  - Block elements start a line. Inline text wraps at terminal width.
  - `<pre>` keeps spacing. Lists get `•` or `1.`. Headings are bold.
  - Tables become column grids.
  - Flex, grid, floats and CSS sizes are ignored, so a sidebar stacks
    above or below the content.
- **Repaint:** every change re-lays out the whole page (~1 ms), then sends only
  the changed terminal lines.

## JS and interaction

- **Events:** clicks and form commits become real DOM events. Then
  `Page::settle(max_ms)` waits for pending network up to a cap and we re-render.
  There's no live loop between user actions.
- **Visibility (IntersectionObserver / lazy content):** one round at load, where
  everything observed is reported visible once. Each time the user reaches the
  last screen we grant one more round. That's enough for GitHub's lazy
  `include-fragment` asset lists, and feeds advance as you scroll down.
- **JS toggle:** Ctrl+J toggles JS for the session and reloads the current page.
  Not yet checked: whether Obscura can skip V8 per page.
- **Navigation:** the mouse is always on (Shift+drag to select text), plus
  Tab/Shift+Tab to cycle links and fields, and Enter to activate. Each cell
  records the id of the link or field it belongs to, so a click is a lookup.
- **Forms:** links-style. Enter on a field opens a bottom edit line. Nothing
  runs while you type. On commit we set the value through the native value
  setter (so React-controlled inputs accept it), then fire `input` and
  `change`. One settle, one render.
- **Back:** the laid-out lines of the last 10 pages are cached, so back is
  instant. The engine reloads that page in the background.
- **Downloads:** decided by the response (`Content-Disposition: attachment` or
  non-HTML/text), following redirects. They save to the current directory with
  a progress line. If the file exists, the prompt is "Overwrite? y/n". **n**
  opens an editable "Save as" line prefilled with the path, and **Esc** cancels.

## Testing

| Level | What | Runner |
|---|---|---|
| Layout | HTML snippet → expected lines. Parse with `obscura-dom`, no V8. | `cargo test` |
| Engine | Local HTML in the real engine: click → settle → assert text | `cargo nextest` (one V8 isolate per process) |
| Real sites | `#[ignore]` smoke tests with loose asserts. Covers GitHub releases assets, DuckDuckGo HTML, one docs page, and google.com (bot checks may block it). | `cargo nextest run --run-ignored only` |

## Milestones

1. **Read-only:** load, JS, hidden check, layout, scroll, click links, back,
   Ctrl+J. First real-site check: GitHub release assets appear.
2. **Forms.**
3. **Downloads.**

## Build

Normal setup: a C toolchain (`build-essential` on Debian/Ubuntu, Xcode CLT on
macOS, MSVC on Windows) and plain `cargo build`. Nothing below is needed.

**Optional, only on Linux machines without gcc/clang:** zig works as the C toolchain and linker. Copy
`.env.example` to `.env`, set `ZIG`, then from the repo root run
`set -a; . ./.env; set +a`. The wrappers in `scripts/zig/` drop the
`--target=x86_64-unknown-linux-gnu` flag that zig cannot parse. This is verified
for a debug build of `obscura-cli` (linked with V8). Release/LTO and nextest are
not yet tested.

## Known limits

- The layout doesn't follow the site's visual design: no side-by-side columns,
  and the order is source order.
- Scripts that measure elements (`getBoundingClientRect`) see zeros.
- Infinite scroll only advances when you reach the last screen.
- Pages whose JS breaks in Obscura stay broken.
- No images (yet), no tabs.
