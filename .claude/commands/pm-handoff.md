---
description: Hand a finished worktree to the project manager (commit, push, PR, CI)
argument-hint: "#issue path"
---

Usage: `/pm-handoff #207 .worktree/s1-12-commit-box`

Ship `$ARGUMENTS`. The arguments are an issue and a worktree path, for example `#207 .worktree/s1-12-commit-box`.

1. Split the arguments into the issue (`#<number>`) and the path. If either is missing, or the path is not a git worktree, say so and stop.
2. In that worktree, `git status --short` must show changes (or the branch must be ahead of its base). If there is nothing to ship, say so and stop.
3. Run the checks there and show their real output: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (and again with Git 2.38.0 first on `PATH`), `python3 scripts/check.py`, `cargo deny --all-features check licenses bans sources`; when the change touches `views/`, `protocol/` or `tests/e2e/`, also `pnpm check` and `pnpm e2e`. If any fails, stop and show the output; do not call the project manager.
4. Run the `project-manager` subagent with the prompt `Ready for PM: $ARGUMENTS`, as the issue and the path, for example `Ready for PM: #207, .worktree/s1-12-commit-box`.
5. Give the user its report unchanged: the PR, the commit, what is left. If it ends with a Question / Options / Pick / Why block, pass that block through unchanged as the last thing you say, and do nothing else until Wiki answers.
