# S2b Three-panel layout

> **Approved by the author on 2026-12-25.** No code is written yet. Execution follows AGENTS.md section 4: one task per worktree, tests first, the checks of section 3, one ledger line per task.

**Goal:** Graft in Croft has the original's three panels: refs on the left, the graph in the centre, a right panel that follows the selection; diffs and other pages open in the centre with a breadcrumb back.

**Architecture:** two views instead of a dozen. `refs` (side area) is the left panel. `workbench` (main area) is the centre and the right panel, split inside its own frame, and hosts every page Graft used to open as a separate view. The two talk through `srctool.graft.*` events. No plugin API change and no Croft release.

**Specs** (read-only, in the author's vault): Graft "06 - UI Design" (Main window, Graph style, GitKraken behaviours), "05 - Design/01 - Screen Inventory" (S4, S5, S6, S9, S26, states every view handles), "02 - Features" 01, 02, 04; Croft "02 - Sprouts/01 - Graft" (window mapping). Reference only: Kotlin Graft `MainWindow.kt`, `RepositoryScreen.kt`, `ChangesNavigation.kt`. Kotlin does not switch its right panel to Changes when the WIP row is selected; this plan follows the note instead.

**Base:** `milestone/s2` at 60f6802. `milestone/s2b` is cut from `develop` once S2 is merged there (the author's go-ahead). Task branches `feat/s2b-<n>-<slug>`.

## The layout

```
┌──────────────── Croft title bar: project chips (= Graft's repo tabs) ─────────────────┐
│ dock │ refs (side area)    │ workbench (main area)                                     │
│      │ filter…             │ [main ▾]  ↶ ↷  Pull ▾  Push ▾  Fetch   PR #12 ●          │
│      │ ▾ LOCAL          3  ├─────────────────────────────────────┬─────────────────────┤
│      │   ● main       ↑1   │ ○  // WIP (4 files)                 │ Changes             │
│      │ ▸ REMOTE         2  │ ●  Fix login timeout                │  Staged / Unstaged  │
│      │ ▸ WORKTREES      2  │ ●  Add retry                        │─────────────────────│
│      │ ▸ PULL REQUESTS  4  │ ●─╮ Merge #42                       │ Summary             │
│      │ ▸ ISSUES         7  │                                     │ Description         │
│      │ ▸ TAGS           5  │                                     │ [Commit ▾]          │
│      │ ▸ SUBMODULES     1  │                                     │                     │
└──────┴─────────────────────┴─────────────────────────────────────┴─────────────────────┘
```

| Selection | Centre | Right panel |
|---|---|---|
| nothing, or the WIP row | graph | changes and the commit box |
| a commit | graph | message, author, committer, signature, parents, files |
| a changed or committed file | that diff, breadcrumb "History ›" | unchanged |
| a pull request (one click in the left panel) | unchanged | summary and checks |
| a pull request (Enter, double click) | the pull page, laid out like GitHub's | hidden (the page has its own sidebar) |
| an issue; Local history; Reflog; Compare | that page, with the breadcrumb | hidden |

## Left-panel sections

**Choice: a section exists only when Graft has its data. No greyed or "coming soon" rows.** A row that does nothing teaches the user to ignore the panel. Order follows the UI Design note, so a later section slots in without moving the others.

| Section (note's order) | S2b | Source | Acts on it | Arrives |
|---|---|---|---|---|
| Local | yes | `graft.branches` | reveal, checkout, solo, hide, pin | — |
| Remote | yes | `graft.branches` | reveal, checkout as local, solo, hide, pin | — |
| Worktrees | yes, read only | `graft.worktree.list` | shows path and branch | actions in S4 |
| Shelves | no | — | — | S3 |
| Stashes | no | — | — | S3 |
| Pull Requests | yes, read only | `graft.pulls.list` | summary, open | writes in S5 |
| Issues | yes, read only | `graft.issues.list` | open | writes in S5 |
| Stacks, Agents | no | — | — | S6 |
| Tags | yes | `graft.branches` gains `tags` (task 4) | reveal, solo, hide | actions in S3 |
| Submodules | yes, read only, only when there are any | `graft.status` groups | shows its changes in the right panel | actions in S4 |

Signed out of GitHub, Pull Requests and Issues show one row, "Sign in to GitHub". With no GitHub remote they are absent.

Toolbar, same rule: the branch selector, undo, redo, Pull, Push, Fetch and the branch's pull request exist. Branch, Shelve, Stash, the profile chip and Search Everywhere do not appear until built.

## What the plugin API limits

Read from Croft `develop` at 3e354a9 and its schemas. Not run on a real host.

| Limit | Consequence here |
|---|---|
| A layout knows `side`, `main`, `bottom` only (`manifest.json`, `layout.views`) | the right panel is a split drawn inside the `workbench` frame, with its own divider |
| One frame per view; two views in one area stack vertically | centre and right panel must be one view |
| `openers.handle` goes to the opener's view and **does not show a hidden view** (`croft-stage.ts` `handle` and `arrange`; `openers.rs` `hand_off` sets no `layoutId`) | **likely bug today:** the layout lists `changes` and `graph`, so diffs, pull requests, issues, history, reflog and compare open into hidden frames. The e2e fake host hides this by un-hiding the diff frame itself. Tasks 1–3 fix it by sending every opener to `workbench` |
| Every declared view gets a frame at mount, shown or not | going from 10 frames to 2 should lower memory (budget `views = 40MB`); measured in task 7 |
| Nothing spans the side and main areas | the toolbar is the first row of `workbench`, not of the whole window |
| Views of one sprout talk only through `events.publish`/`subscribe`, topics prefixed `srctool.graft.`; `unsubscribe` is per sprout, not per view | one shared link module; no view ever unsubscribes; every payload carries `root` |
| The side area is 160–640 px (240 to start), dragged by the host | `refs` must work at 160 px; `workbench` collapses its right panel when narrower than 720 px |

## Global constraints

- `api = "^0.7"` stays. No new permission. Dependencies: none new.
- Pull request pages stay laid out like GitHub's (S1b ruling). Everything GitHub stays read only.
- Every view state of the Screen Inventory: loading (no spinner under 300 ms), empty (one sentence and an action), error (message, code, Retry, Show output), signed out, busy.
- Keyboard path for every action; `F6` moves between left panel, centre and right panel (the host does side ↔ main).
- The source control companion (`views/changes/companion.html`) keeps working.
- Rows 24 px, graph rows as today; Croft's tokens only.

## Review focus

1. A file opened from Farmhand or Tend while Graft has never been focused, or while another project is active: the diff shows, and "History ›" returns to the graph of the project on screen (test in task 1).
2. A project switch with a diff open and a commit message half typed: nothing of one project shows under another, and the draft comes back (tasks 1, 3).
3. The working tree becomes clean while the WIP row is selected (commit, or a terminal): the row goes, the panel stays on an empty Changes list, the selection does not jump to another commit (task 3).
4. A repository with thousands of refs: the left panel stays usable at 160 px and scrolls without freezing; long names truncate with a tooltip (task 4).
5. A window too narrow for three panels: the right panel collapses to a button and nothing becomes unreachable (task 3).

## Tasks, in build order

### 1. `workbench` view, and a fake host that behaves like Croft

**Files**
- Create `views/workbench/{package.json,tsconfig.json,vite.config.ts,index.html}`, `views/workbench/src/{main.ts,route.ts,route.test.ts,shell.ts,styles.css}`
- Create `tests/e2e/shell.ts`, `tests/e2e/workbench.spec.ts`
- Modify `sprout.toml`, `views/graph`, `views/diff` (export their mount from the package; keep their code)

**Produces** (`route.ts`)

```ts
export type Page =
  | { kind: "graph" }
  | { kind: "diff"; target: Target }
  | { kind: "pull" | "issue"; number: number }
  | { kind: "pulls" | "issues" | "history" | "reflog" | "compare" };
export function routeOf(uri: string): { root: string; page: Page } | { root: string; review: string[] } | null;
```

`shell.ts` keeps one `Page` per project root; a page other than `graph` shows a "History ›" button, also on `Escape`.

`startShell(page, options)` in `tests/e2e/shell.ts` reads `sprout.toml`, mounts **only** the views of the first layout in their areas, delivers `openers.handle` to the opener's view **without un-hiding anything**, and delivers published events to subscribers.

**Test first:** `FR opening a changed file shows its diff` on `startShell` with today's manifest. It must fail (hidden frame); that failure confirms the limit above.

**Manifest:** `graph` view and view type replaced by `workbench`; the `diff` opener's `view` becomes `workbench`; layout `["side:changes", "main:workbench"]`.

**Done when:** the new test passes; a diff opened from Changes and from `?side=<hash>` shows with the breadcrumb and goes back to the same graph selection and scroll; `routeOf` unit tests cover every URI form in `views/shared/src/target.ts` and reject foreign ones.

**Wiki to check** (before task 2): on a real Croft with today's Graft, does clicking a changed file show a diff? If it does, the reading of the host is wrong: tell the agent before task 2.

### 2. Every other page inside `workbench`

**Files:** modify `views/{pulls,pull,issues,issue,history,reflog,compare}` (export the panel or mount), `views/workbench/src/{route.ts,shell.ts,main.ts}`, `sprout.toml`; move `commands.execute` from `views/changes/src/main.ts` to the workbench; update the e2e specs of those views to `startShell`.

**Consumes:** `Page`, `routeOf`.

**Done when:** every opener (`pull`, `issue`, `pulls`, `issues`, `history`, `reflog`, `compare`) names `workbench`; each page opens from its command, its list and its URI on `startShell`; only `changes` and `workbench` remain under `contributes.views`; the existing page specs pass unchanged in what they assert.

### 3. Right panel and the WIP row

**Files:** create `views/workbench/src/{right.ts,split.ts,selection.ts,selection.test.ts}`; modify `views/graph/src/{store.ts,view.ts,draw.ts,geometry.ts,panel.ts}` (and tests), `views/changes` (export `ProjectPanel` parts: changes list and commit box), `views/changes/src/panel.ts`, `sprout.toml` (layout `["main:workbench"]` until task 4; remove the `changes` view, keep the companion; the `review` opener names `workbench`).

**Produces**

```ts
export type Selection = { kind: "wip" } | { kind: "commit"; hash: string } | { kind: "pull"; number: number };
export function rightPanel(page: Page, selection: Selection): "changes" | "commit" | "pull" | null;
// GraphStore
selectWip(): void;
readonly state.wip: { files: number } | null;   // null when the working tree is clean
```

The WIP row is a row the view adds above index 0 (a hollow ring, "// WIP (n files)"); sidecar rows and their indices are unchanged. A project opens with WIP selected. The divider is keyboard-operable (arrows, 16 px), 280–560 px, 320 to start, kept in saved view state. Below 720 px of main width the panel collapses behind a "Changes" or "Details" button. Files in commit details become buttons that open the diff at that commit.

**Test first:** `selection.test.ts`, one row per line of the selection table above; e2e `wip.spec.ts`: clean tree has no WIP row; dirty tree shows it; select a commit, then WIP, and the right panel shows details, then changes; commit from the panel and the row goes while the panel stays (review focus 3).

**Done when:** those tests and `changes.spec.ts`, `commit.spec.ts`, `changelists.spec.ts`, `companion.spec.ts`, `farmhand.spec.ts`, `toolbar.spec.ts`, `branch-pull.spec.ts` pass with the toolbar and the branch's pull request line at the top of the workbench; 800 px and 1400 px screenshots, light and dark.

### 4. Left panel: Local, Remote, Tags

**Files:** create `views/refs/{package.json,tsconfig.json,vite.config.ts,index.html}`, `views/refs/src/{main.ts,store.ts,store.test.ts,view.ts,styles.css}`, `views/shared/src/{link.ts,link.test.ts}`, `tests/e2e/refs.spec.ts`; modify `crates/graft-core/src/branch.rs`, `crates/graft-sidecar/src/methods.rs`, `protocol/{methods.ts,schema/s1.json}`, `views/workbench/src/main.ts`, `sprout.toml` (`side:refs`).

**Produces**

```rust
// BranchesResult gains
pub struct Tag { pub name: String, pub full_ref: String, pub id: String }  // id: the commit, annotated tags peeled
```

```ts
// link.ts — topics "srctool.graft.reveal" and "srctool.graft.refsState"
export type Reveal = { root: string; ref: string; hash: string };
export type RefsState = { root: string; solo: string[]; hidden: string[]; selected: string | null };
```

A click reveals the ref's commit in the graph (the workbench returns to the graph page). Double click or Enter checks out, with the branch popup's refusals and messages. Typing filters all sections (speed search). Counts on headers; which sections are open is kept in saved state.

**Test first:** core test `tags lists lightweight and annotated tags peeled to their commit`; store tests for filtering, counts, empty repository (no commits) and 5,000 refs; e2e: click a branch, the graph selects its tip; checkout from the panel updates the toolbar.

**Done when:** those pass, `scripts/check.py` passes, and the panel is keyboard-only usable at 160 px.

### 5. Left panel: Worktrees, Pull Requests, Issues, Submodules

**Files:** modify `views/refs/src/{store.ts,view.ts}` and tests, `views/shared/src/link.ts`, `views/workbench/src/right.ts`; create `views/workbench/src/pull-summary.ts`.

**Consumes:** `graft.worktree.list`, `graft.pulls.list`, `graft.pulls.checks`, `graft.issues.list`, `graft.status`, `rightPanel`.

**Produces:** topic `srctool.graft.show`: `{ root: string; uri: string } | { root: string; pull: number }` (open a page, or show a summary).

Pull requests and issues load when their section is opened, the first page only, then every 60 s while the panel is visible (the S1b rate); "Show all" opens the list page. The summary shows title, state, head → base, review state, the checks with their states, and "Open".

**Done when:** e2e on recorded GitHub data: one click shows the summary and leaves the centre; Enter opens the pull page; signed out shows the sign-in row; no GitHub remote shows neither section; a repository without submodules shows no Submodules header.

### 6. Solo, hide and pin from the left panel

**Files:** modify `views/refs/src/{store.ts,view.ts}`, `views/shared/src/link.ts` (topic `srctool.graft.filter`: `{ root; solo: string[]; hidden: string[] }`), `views/graph/src/{store.ts,toolbar.ts}`.

The graph store stays the owner of the filters (S2 task 6); the panel asks, the workbench answers with `RefsState`. Pinned refs sort first in their section and are kept in the panel's saved state.

**Done when:** e2e: solo and hide from the panel change the rows and the graph's filter list says the same; clearing in either place clears both; a pinned branch stays first after reload.

### 7. Clean up and hand over

**Files:** delete the now unused `index.html` and `main.ts` of `views/{changes,diff,graph,history,issue,issues,pull,pulls,reflog,compare}` (their code stays as libraries); modify `scripts/pack-sprout.py` if it assumes one folder per view, `README.md`, `AGENTS.md` section 7, `plans/progress.md`.

**Done when:** `pnpm check`, `pnpm e2e`, the Rust checks, `sprout validate .` and a packed dry run pass; view memory before and after is written in the ledger; F6 order and the states table are checked once by hand.

**Wiki to check:** focus Graft in Croft; three panels; WIP ↔ commit; open a diff, a PR and an issue; open a file from Farmhand; switch projects.

## Not in S2b

The bottom tool window (Git log, Operations, CI: the operation log has no screen yet); graph columns, avatars, drag and drop, ref chips' PR badges; the toolbar's Branch, Shelve, Stash and profile; a compact (phone) layout; Home. Each keeps its milestone.

## Croft's note: reconciling and proposed wording

The window mapping in Croft's "02 - Sprouts/01 - Graft" already describes this layout. Its **first-slice** section still says Changes is in the side area: true of 0.1.0, not of S2b. Proposed edits, for the author to make in the vault (not applied; `docs/design/` is generated):

1. Window mapping, row "right panel": *"a right panel inside Graft's main view (Croft has side, main and bottom areas only, so Graft splits its main view itself). It shows the WIP changes and commit box, a commit's details, or a pull request's summary and checks."*
2. Window mapping, row "title bar with toolbar": replace "the first row of its workbench" with *"the first row of Graft's main view"*.
3. First slice, item 1: *"See what changed: the Changes list, in the right panel when the WIP row or nothing is selected (in 0.1.0 it was in the side area), files grouped by root…; the diff in the centre with a breadcrumb back."*
4. Contributions, row "Workbench": *"focusing Graft in the dock shows Graft's own layout: its left panel (refs) replaces the file tree on the side; the graph, the right panel, diffs and pages are in the main view."*
5. Contributions, row "Views": *"`refs` (side), `workbench` (main). The `diff` opener stays, so Tend and Farmhand open diffs as before."*

Graft's "Screen Inventory › In the sprout" table needs the same change in three rows: Left panel → `refs`; Graph and "Commit details, WIP and commit box" → `workbench`; "Diff viewer, compare, PR" → pages of `workbench`, not tabs.

## Rulings (small, so the author sees them)

1. **One `workbench` view, not a view per page.** Why: the host has no right area and does not show a hidden view. Cost if wrong: the pages are still separate packages and can be declared as views again.
2. **Pull and issue pages hide the right panel.** Why: GitHub's layout has its own sidebar. Cost if wrong: keep the panel and narrow the page.
3. **One click on a pull request shows its summary; Enter opens it.** Cost if wrong: swap the two.
4. **Reflog stays a centre page**, though the Screen Inventory puts its timeline in the bottom window. Why: the bottom window is not in this milestone. Cost if wrong: move it when Operations is built.

## Needs the author

Approved on 2026-12-25: milestone **S2b** after S2, starting after S2 is in `develop`, and the built-only section choice. S2b runs **alongside S3**, not before it (the author, 2026-12-26; the Roadmap note is not edited here). Still open:

1. Run the check under task 1 on a real Croft.
