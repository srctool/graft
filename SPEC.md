<!-- Template for a task spec. Copy it, fill every section, delete these comments. One spec per issue. -->

# <Title>

| | |
|---|---|
| Issue | srctool/graft#<number> |
| Milestone | <milestone/s<n>> |
| Plugin API | <none, or 0.x.0 → 0.y.0> |

## Goal
<What is true afterwards that is not true now, in one or two sentences. Name the plan task (`plans/S<n>.md`, S<n>-<k>) it serves.>

## Scope
**In:**
- <…>

**Out:**
- <What this task does not do, and where it goes instead.>

## Contract impact
<Does the plugin API (`api` in `sprout.toml`), the sidecar protocol (`protocol/schema/s1.json`, `protocol/methods.ts`), an ADR or the manifest change? Croft bumps first: the plugin API change lands in Croft (`croft-protocol`: schemas, changelog, version) before Graft uses it, and Graft follows in this repository. If nothing changes, write "none".>

## Acceptance
- [ ] <A checkable statement, in the user's terms>
- [ ] <Tests named after the plan task's Done when>

## Checks
- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`, on the system Git and with Git 2.38.0 first on `PATH`
- [ ] `python3 scripts/check.py` and `cargo deny --all-features check licenses bans sources`
- [ ] If `views/`, `protocol/` or `tests/e2e/` change: `pnpm check` and `pnpm e2e`
- [ ] Not runnable here, left to CI or to Wiki: <Windows or macOS by hand, a real Croft host, a browser look>

## Hand-back
`Ready for PM: #<number>, .worktree/<task-id>-<slug>`
