# Progress

Ledger for the sprout. The Kotlin ledger lives in `srctool/graft-kotlin`.

- Sprout repository reset onto a fresh root commit (2026-12-19). Kotlin history mirrored to `srctool/graft-kotlin` first.
- S0: planned (`plans/S0.md`), waiting for review. No task started.
- S0-3 (#191, GitRunner): ready for PM (2026-12-19). cargo fmt, clippy -D warnings and 10 tests pass on macOS; Windows and Ubuntu runs come from CI once S0-2 adds the cargo jobs. Rulings: sync API with threads, not async (cost if wrong: a spawn_blocking wrapper); GIT_ASKPASS and GIT_EDITOR helpers not set yet (callers use with_env).
