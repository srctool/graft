# S1c What other sprouts need

A short milestone between S1b and S2, asked for on 2026-12-24 after the 0.1.0 hand check passed: Tend's request first (sprout needs come first), then the file tree item.

## Tasks

| # | Issue | Work | Layer | Done when |
|---|---|---|---|---|
| S1c-1 | #333 | `graft.worktree.list` and `scm` `worktrees { root }`: each working tree's path, branch or detached commit, main, current, locked, prunable. A provider call opens its `croft://` root itself | core, sidecar, protocol | core parser tests; protocol test with a linked worktree inside the main one and a detached one, called with no `graft.open` |
| S1c-2 | #330 | File tree decorations. **Needs the author:** the ledger (2026-12-21) says the tree belongs to another sprout, fed by `scm` `status`; the issue says Graft's own tree, which Graft doesn't have | — | the answer is in the ledger |

## Not here

- Switching the project to another worktree: Croft (0.8.1) has no call that opens or switches a project, and `switchers.*` only lists a sprout's own items. It needs a Croft change first.
- The rest of the worktrees feature (status per tree, create, remove, prune, the panel): S4.

## Workflow

Task branches `feat/s1c-<n>-<slug>` in worktrees under `.worktree/`, cut from `milestone/s1c`, squash-merged into it on green CI. `develop` and `main` only on the author's go-ahead.
