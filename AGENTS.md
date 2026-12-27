# Graft: instructions for coding agents

Graft is a Git client that runs as a sprout inside Croft: a Rust sidecar (`crates/`) and TypeScript views (`views/`), with a plugin protocol in `protocol/`. Its manifest is `sprout.toml`. The Kotlin app is frozen and archived in a private repository; this repository has no Kotlin history.

These instructions apply to every agent working in this repository.

## 1. Design and plans

- The feature notes, the architecture and the ADRs live in the author's Obsidian vault, not in this repository. Don't copy them in. If a note and the code disagree, the note is right unless you find a real problem with it; then write a *Ruling* in the ledger.
- Each milestone has a plan in `plans/<milestone>.md` (numbered tasks, source notes, files, tests, a *Done when*). Work follows the plan; don't build ahead of it.
- `plans/progress.md` is the ledger: one line per state change, plus `Ruling:` lines (what, why, cost if wrong).

## 2. Architecture rules

- **Git is only reached through `GitRunner`** in `graft-core`: the `git` executable, argv only, never a shell. Set `LC_ALL=C` and `GIT_TERMINAL_PROMPT=0`. Read machine-readable output only (`-z`, `--porcelain=v2`, `--format` with `%x00`).
- One mutating git operation at a time per repository; reads may run in parallel with `GIT_OPTIONAL_LOCKS=0`.
- Never `push --force`: always `--force-with-lease --force-if-includes`.
- Tokens and passphrases only in the OS keychain; never in files, logs or test output. Redact `Authorization` headers and credential-helper I/O.
- Tests run real `git` in temporary directories, never against the developer's repositories or config. Use the `testing` feature's sandbox (`HOME`, `XDG_CONFIG_HOME`, `GIT_CONFIG_GLOBAL` in a temp dir, `GIT_CONFIG_NOSYSTEM=1`, no `SSH_AUTH_SOCK`).

## 3. Checks

Before reporting a task done, run in its worktree and paste the real output:

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    python3 scripts/check.py

The pinned toolchain is in `rust-toolchain.toml`. CI runs these on macOS, Windows and Ubuntu, plus Git 2.38.0 (`git-min`), licences, manifest and DCO. A Windows-only or unix-only path must be checked against Windows clippy before it is reported done.

## 4. How work is executed

Graft is built milestone by milestone (S0–S7, `plans/S0.md` and so on), task by task.

- Each task runs in its **own git worktree**, on its own branch, cut from the milestone branch, **inside the repository** under `.worktree/` (git-ignored): `git worktree add -b <type>/<task-id>-<slug> .worktree/<task-id>-<slug> origin/milestone/s<n>`. Never outside the repository. Nothing is committed directly to `milestone/*`, `develop` or `main`.
- Agents edit and test in the worktree and don't commit. The git-management session commits, pushes and opens the PR.
- Commits: Conventional Commits (`feat(core-git): …`), signed off (`git commit -s`), one commit per task.

## 5. Branches

- **`milestone/s<n>`**: where the work happens. Cut from `develop` when the milestone starts. Task branches are cut from it, and their PRs go into it and are **squash-merged**, so it has one commit per task. Don't stack a task branch on another unmerged task branch: wait for the merge.
- **`develop`**: the default branch, where the work is tested, with the full history. When every task of a milestone is done, one PR merges `milestone/s<n>` into `develop` with a **merge commit**; then the milestone branch is deleted.
- **`main`**: changes only when a release is published. One PR merges `develop` into `main` with a **merge commit**, and the release tag (for example `v0.1.0`) goes on that merge commit. Then `develop` is fast-forwarded to `main`.
- Merges into `develop` and `main`, and releases, happen only on the author's go-ahead.
- Clean up after every merge: remove the task's worktree (`git worktree remove <path>`), delete its local and remote branch, and fast-forward the local milestone branch. No merged worktree is left behind.

## 6. Code conventions

- Comments explain *why*, not *what*.
- No secrets in code, fixtures or logs. Fixtures that deliberately contain a fake credential say so in the fixture README.
- Dependencies: keep them minimal and permissively licensed (cargo-deny checks licences, bans and sources in CI).

## 7. Current state

| | |
|---|---|
| Milestone | **S2b Three-panel layout**, plan in `plans/S2b.md`: built |
| Done | S0 to S5 (released as v0.2.0, a pre-release), S2b tasks 1 to 7 |
| Next | S6 (agent workflows) and S7 (power tools), then one release |
| Open | The hand checks in `plans/release-checks.md`; `plans/progress.md` is the record |
