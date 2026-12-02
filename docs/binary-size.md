# Release binary size

Measured 2026-12-02 on Linux x86_64, stripped release build (`strip`, `lto`,
`codegen-units = 1`), Obscura fork tag `tbrowse-2026-12-02`.

## Where we are

| Step | Stripped size |
|---|---|
| strip + lto | 80,575,184 B (76.8 MiB) |
| + `codegen-units = 1` | 79,235,792 B (75.6 MiB) |
| + Obscura `no-emoji-font` feature | 68,565,712 B (65.4 MiB) |

## What the 65.4 MiB is

| Part | MiB | Notes |
|---|---|---|
| Machine code (`.text`) | 38.3 | see below |
| Read-only data (`.rodata`) | 19.5 | ICU data ≥ 10.3, fonts 3.5, V8 startup snapshot 2.4, large tables 1.5, rest ~1.8 |
| Unwind info (`.eh_frame*`, `.gcc_except_table`) | 4.5 | |
| Relocations, pointer data (`.rela.dyn`, `.data*`) | 2.9 | needed for PIE/ASLR |

Machine code, from `cargo bloat --crates` (approximate):

- V8: 22.7 MiB (59%), prebuilt in `librusty_v8.a`.
- Unknown: 3.7 MiB, code without Rust symbols, probably C/C++ that comes with
  V8 (not verified).
- Rust: ~11.9 MiB over ~180 crates, none over 1.5 MiB. Largest: `std` 1.4,
  `obscura_render` 1.4, `obscura_js` 0.9, `psl` 0.8, `deno_core` 0.8, TLS
  (`rustls`, `ring`, `webpki`, `aes`) ~0.7.

So about 39 MiB comes with V8 (its code, ICU data and snapshot) and can't be cut
without a V8 source build, which this project doesn't do (see "Build" in
`docs/design.md`).

## Options tried or rejected

| Option | Saving | Decision |
|---|---|---|
| `codegen-units = 1` | 1.3 MiB | done |
| Leave the color emoji font out (`no-emoji-font`) | 10.2 MiB | done |
| `opt-level = "s"` | 3.4 MiB | rejected: page loads 9–14% slower (heavy test page: 3889 ms vs 3399–3564 ms at `opt-level = 3`), and in-page JS gets closer to `SETTLE_MS` |
| `panic = "abort"` | unmeasured, only Rust's share of the 4.5 MiB unwind info | on hold: a panic would leave the terminal in raw mode unless a panic hook restores it |
| Drop ICU data | ≥ 10.3 MiB | rejected: baked into the prebuilt V8 |
| Drop Liberation / DejaVu fonts | 3.5 MiB | rejected: layout measures text with them |
| Turn off Obscura paint | | rejected: `accessibility_styles`, `getBoundingClientRect` and IntersectionObserver are built on it |
| Non-PIE build | part of 2.9 MiB | rejected: loses ASLR in a browser running untrusted JS |
| Compression (UPX etc.) | | rejected: the goal is a smaller uncompressed binary |
| Cut Rust features (images, SVG, …) | a few hundred KiB each | not worth it: breaks pages |

## How to measure

- Size: `cargo build --release`, then `stat -c %s target/release/tbrowse`.
- Per crate: `CARGO_PROFILE_RELEASE_STRIP=false cargo bloat --release --crates`
  (leaves an unstripped binary in `target/release`; rebuild afterwards).
- Sections: `readelf -S -W target/release/tbrowse`.
