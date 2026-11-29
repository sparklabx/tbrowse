# Known issues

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
