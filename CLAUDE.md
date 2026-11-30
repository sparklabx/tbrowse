# tbrowse

Read `docs/design.md` before changing behavior or calling Obscura APIs. Its
decisions are settled; raise changes with the user.

On machines without gcc/clang, run `set -a && . ./.env.example && set +a` from
the repo root before cargo, so zig is the C toolchain.

Obscura changes are commits on the fork's `tbrowse` branch in `./obscura`; follow
"Patched Obscura" in `docs/design.md` (commit, test, tag, push, bump the tag).

Run tests with `cargo nextest run`. Real-site tests are `#[ignore]`; run them with
`cargo nextest run --run-ignored only`.
