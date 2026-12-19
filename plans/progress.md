# Progress

Ledger for the sprout. The Kotlin ledger lives in `srctool/graft-kotlin`.

- Sprout repository reset onto a fresh root commit (2026-12-19). Kotlin history mirrored to `srctool/graft-kotlin` first.
- S0: planned (`plans/S0.md`), waiting for review. No task started.
- S0-3 (#191, GitRunner): ready for PM (2026-12-19). cargo fmt, clippy -D warnings and 10 tests pass on macOS; Windows and Ubuntu runs come from CI once S0-2 adds the cargo jobs. Rulings: sync API with threads, not async (cost if wrong: a spawn_blocking wrapper); GIT_ASKPASS and GIT_EDITOR helpers not set yet (callers use with_env).
- S0-5 (#193, fixtures): ready for PM (2026-12-19). 36 files copied byte-identical from `git archive 374c842 fixtures` (Kotlin repo); README cites the commit. The Kotlin parser expectations are assertions in the Kotlin tests, not files; S1 writes them from those tests. `git/remote/credentials.bin` holds a fake `ann:s3cret@example.invalid` on purpose (redaction test).
- S0-4 (#192, sandbox and repo builder): ready for PM (2026-12-19). fmt, clippy -D warnings, 10 git_runner and 6 testing_sandbox tests pass on macOS (git 2.54). Rulings: test support is the cargo feature `testing` of graft-core, not a crate (cost if wrong: a crate later); non-UTF-8 paths go straight into the index, unix only (cost if wrong: raw-name status fixtures need another route); staging per path.
- S0-2 (#190, CI): ready for PM (2026-12-19). Local: actionlint, fmt, clippy -D warnings, 16 tests, cargo-deny (licenses, bans, sources) and check.py (3.12) pass on macOS. Not run locally: the Windows and Ubuntu cargo jobs and the git-min Git 2.38.0 source build; CI is the first run. Rulings: the pinned toolchain is 1.99.1 in rust-toolchain.toml; the Git-min job is named `git-min`.
- Git flow (2026-12-19): squash-merge on srctool/graft is on; `develop` created from main 413d5d0 and set as default; task worktrees live under `.worktree/`; AGENTS.md added with the flow (same as Croft and Farmhand, section 3.8 / 8).
