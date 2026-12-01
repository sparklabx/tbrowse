# Known issues

- **GitHub release "Show all" does nothing:** the click never reaches GitHub's handler (a React
  boundary that never hydrates swallows it).
- **Google search:** Google answers with a reCAPTCHA.
- **DuckDuckGo HTML by GET:** bot check, so the address bar POSTs instead (works).
- **DuckDuckGo JS site:** typing in its search box and pressing Enter does not search; use the
  address bar.

Details for whoever picks one up follow.

## GitHub release "Show all" does nothing

Test: `github_release_show_all_assets` (`tests/real_sites.rs`). It fails: the ripgrep releases page
shows 10 assets before the click on "Show all" and still 10 after. Parked on 2026-11-30.

### Cause, as far as known
- The button (`button.js-release-asset-untruncate-btn`) is plain Rails HTML. It sits inside a
  React Suspense boundary (`<!--$-->` comment before a `SECTION` ancestor) that never hydrates.
  Its fiber is tag 13, `memoizedState.dehydrated` set, `retryLane` `0x20000000` (OffscreenLane).
- React's click dispatcher (`fK` in `react-dom-client-*.js`) sees the target is inside that
  dehydrated boundary. It tries sync hydration, fails, and calls `stopPropagation()` in the
  capture phase on the React root container (the `DIV` under `<react-app>`). So the click
  never reaches `document`, where GitHub's delegated-events handler for the button listens.
- At click time the fiber root has `pendingLanes = 0x20000000`, with suspended/pinged/expired
  lanes all 0, `pingCache` null, and **no `callbackNode`**. The hydration work is pending,
  but nothing is scheduled to run it.

### Ruled out
- tbrowse's `currentTarget` shim (`src/engine.rs`, preload script): it is installed before
  GitHub's delegated-events module reads it, and that module reads our getter. The click hits
  the right element.
- Obscura's event dispatch: capture/target/bubble stop only on `_propagationStopped`, and
  listener errors are caught.
- Hydration error: no window errors, unhandled rejections or `console.error`.
- Waiting on a lazy chunk or fetch: the boundary has no update queue or thenable, and no
  pending dynamic scripts or fetches were seen.
- IntersectionObserver: none observes the boundary.
- Scheduler primitives broadly: `MessageChannel` posts are delivered, timers run,
  `requestIdleCallback` is called.

### Open question
Why does React 19 never put a scheduler callback on the root for the pending OffscreenLane?
Leads: does React's root-schedule microtask (`queueMicrotask`/Promise) run in Obscura? Is the
Scheduler's idle-priority task created and run? Did an idle render pass exit without
rescheduling? The fix probably belongs in Obscura.

Side note: pumping 40 `run_autonomous_event_loop_turn` calls (with sleeps) inside
`Engine::click` before the click made the test hang. Not investigated.

### Reproduce
`cargo nextest run --run-ignored only --no-capture -E 'test(github_release_show_all_assets)'`
(about 100 s). To find the boundary, walk back from the button to the preceding `<!--$-->`
comment and read its `__reactFiber$*` key. The button itself has no fiber.

## Google search: reCAPTCHA

Google answers with a `/sorry/` reCAPTCHA after its JS challenge, even with an upstream full-stealth
Obscura build. Parked on 2026-12-01; its real-site test was removed.

## DuckDuckGo HTML: GET is blocked

`https://html.duckduckgo.com/html/?q=…` and `lite.duckduckgo.com` answer Obscura with a "select all
squares containing a duck" bot check, hence the address bar POSTs `q=…`.

## DuckDuckGo JS site does not submit

Test: `duckduckgo_search` (removed; it opened `https://duckduckgo.com/`, not the HTML site).
It failed. Parked on 2026-12-01. Also, its icon-only submit button renders as nothing.

### What was seen
- The query box is a React-controlled `<textarea name=q>` in `form#searchbox_homepage`; its submit
  button has only an `aria-label` and an icon, so it renders as nothing and has no cell.
- After `Cmd::Fill { submit: true }` on the textarea, the page re-renders with the textarea
  **empty** and the URL unchanged. The same happens with `submit: false`: the value is already
  gone right after our `input` + `change` events, so something resets it (React's controlled-value
  restore, or hydration finishing after the fill).
- On a bare `Page` (no engine) the same native-setter + `input` + `change` keeps the value, and
  `keydown` Enter is `defaultPrevented` by DuckDuckGo's own handler, which fires the form's `submit`
  event. So the events are right; the difference is in the engine's page (timing against
  hydration is the first suspect, the `currentTarget` preload shim was ruled out).
- On two slower runs (loads over 30 s) the same test did navigate to
  `/?ia=web&…&q=rust+programming+language`, probably through DuckDuckGo's pre-hydration Enter
  handler. That page rendered empty after the 2 s settle; with a 15 s settle the results appear.
  Opening a results URL directly gives the same empty first render.
- After the failed submit, `Cmd::Redraw` sometimes got no answer for 60 s (the engine looked busy in
  the page's own event loop).

### Open question
Why does the textarea lose the value after `input`/`change` in the engine but not on a bare page?
Then: does Enter in the textarea reach React's handler, and does the resulting scripted search finish
inside `SETTLE_MS`?

### Reproduce
The test is gone. Open `https://duckduckgo.com/` in the engine, `Cmd::Fill` the query box with submit, and read the page.
