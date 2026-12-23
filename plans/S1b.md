# S1b Project switch, GitHub read, Markdown preview

A milestone between S1 and the Roadmap's S2, asked for by the author on 2026-12-22 after reading what Graft 0.1.0 can do: *"work on it until I could switch project, and view GitHub PR, issue and CI status; I like the current GitHub PR layout, apply our style with that layout; what I don't like is that I couldn't preview the md file on file changes"*, and *"for md I would like to have the switch option to preview it rendered and a diff"*. The Graft 0.1.0 release is on hold until this is done (PR #289 stays open).

Sources: the vault Roadmap (S1, S2 "Markdown preview in diffs", S5 "GitHub", S6 "CI"), the notes "Pull Requests", "Issues", "CI and Actions", "Markdown Preview", "My Work and Notifications", the Provider Model, the Threat Model (T5, T8, T9, T12), Libraries, and Croft's plugin API 0.7 (`http`, `secrets`, `projects`, `openers`, manifest `permissions`). **This pulls three things forward from later milestones** (S2's Markdown preview; S5's PR and issue views; S6's CI status on a PR) and leaves the rest of them where they are. The Roadmap is the author's note; it is not edited here.

## What done looks like

With two projects open in Croft, switching the project in the title bar changes the Changes panel, commit box, toolbar and History to that project's repository. With a GitHub token, Graft lists a repository's pull requests and issues, opens a pull request laid out like GitHub's PR page (Conversation, Commits, Checks, Files changed, with the sidebar) in Graft's style, shows CI status on rows and in a Checks tab, and a Markdown file in Files changed (and in the local diff view) switches between **Diff** and **Preview**. Everything GitHub is read only.

## Not in S1b (stays in its milestone)

- Writing to GitHub: create, comment, review, resolve, merge, edit, close, re-run checks (S5, S6).
- My Work, notifications, PR badges on the graph, checkout of a PR, "Start work" from an issue, check-run logs and the Actions pane, stacked PRs.
- Accounts per profile (S3 brings profiles), GitHub Enterprise hosts, other providers, OAuth device flow (see "Needs the author").
- The `hosting` provider interface for other sprouts (Croft defines it first; see "Croft first").
- Markdown "Changes" mode (rendered block diff) is the last task and can be cut.

## Workflow

Same as S1 (AGENTS.md section 3): task branches `feat/s1b-<n>-<slug>` in worktrees under `.worktree/`, cut from `milestone/s1b`; their PRs are squash-merged into `milestone/s1b` by the PM on green CI (autopilot). `milestone/s1b` was cut from `milestone/s1` (d183f5a), because S1-18 and `api = "^0.7"` are not in `develop` yet; the milestone goes into `develop` only on the author's go-ahead, with merge commits. Real-host checks are listed as "Wiki to check".

## Tasks

Bottom to top inside each part: core, sidecar, view stores, views. Order below is the order of work. Parts A, B and C are independent; the order is A, B, then C.

### A. Project switch

| # | Work | Layer | Notes | Done when |
|---|---|---|---|---|
| S1b-1 | A shared project context: the active project and its roots from `projects.active`, `project.activated` and `projects.roots`; one place that says "this view now shows project P, root R"; answers that arrive after a switch are dropped | views/shared | Croft 0.7 `projects` API; S1-18's rulings | unit tests: switch, quick double switch, no project, project without a Git root |
| S1b-2 | Changes panel, commit box and toolbar follow the active project: open the new root's session, clear lists and selection, keep each project's unsent commit message (in memory), clear the review banner | views | S1-10, S1-12, S1-13 | e2e: two projects, switch, lists and branch differ, the first project's draft comes back |
| S1b-3 | History follows the active project: layout, selection and details reset; diffs opened as tabs keep their own file (a diff tab belongs to its resource, not to the active project) | views | S1-14, S1-11 | e2e: switch changes the History rows; a diff tab stays on its file |

### B. Markdown preview

| # | Work | Layer | Notes | Done when |
|---|---|---|---|---|
| S1b-4 | `MarkdownView` in `views/shared`: CommonMark and GitHub-flavored Markdown (tables, task lists as read-only checkboxes, footnotes, fenced code with the diff's highlighter, front matter as a collapsed block); **no raw HTML**; real link target on hover and an ask before an external link opens (`openers.open`, `system.open`); relative links go to a callback; remote images off; over 1 MB it asks first; `markdown-it`, as Libraries lists | views/shared | Markdown Preview, Threat Model T5, Libraries | unit tests on a corpus (raw HTML, `javascript:` links, big file, nested lists, tables), a script-injection corpus renders as text |
| S1b-5 | `graft.file { root, side, path }` reads a file's text at the working tree, the index or a commit (UTF-8 only, capped) | sidecar | Markdown Preview ("same repository calls as the diff") | protocol test: text at each side, refuses non-UTF-8 and over the cap |
| S1b-6 | In the diff view, a `.md`, `.markdown` or `.mdx` file gets a **Diff / Preview** switch (a labelled segmented control; `Mod+Alt+M` cycles); Diff stays the default; the choice is remembered per repository; new or deleted files offer only their one version | views | Markdown Preview | e2e on a working-tree, a staged and a commit change |

### C. GitHub, read only

| # | Work | Layer | Notes | Done when |
|---|---|---|---|---|
| S1b-7 | New crate `graft-hosting`: the neutral types (`ChangeRequest`, `Review`, `Check`, `Issue`, `HostedRepo`), remote URL → hosted repo (SSH, HTTPS, `origin` and `upstream` forks; the fork's parent wins), a GitHub module that maps GitHub JSON to them; an `HttpClient` trait so tests need no network | core | Provider Model, ADR-4; see Ruling 1 | tests on URL forms; mapping tests on recorded responses |
| S1b-8 | Account: `graft.hosting.account`, `signIn { token }`, `signOut`; the token goes to Croft's `secrets` and nowhere else; sign-in checks it with `GET /user`; no method, event, log line or error returns it; the manifest gains `network = ["api.github.com"]` and `secrets = ["github-token"]` | sidecar | Provider Model, Threat Model T8 T9 T12; needs the author (auth) | a test scans every response, event and log of a sign-in for the token |
| S1b-9 | GitHub client over the host's `http.request`: GraphQL for the lists and details, REST for patches and file contents; ETag cache in memory, pagination, the rate limit read from headers, errors (401 signed out, 403 rate limit or SSO, 404, network) mapped to Graft's codes | sidecar | Provider Model ("Data and rate limits"); see Ruling 2 | recorded-response tests (hand-built from GitHub's documented shapes, no tokens) |
| S1b-10 | Protocol: `graft.hosting.repo`, `graft.pulls.list`, `get`, `commits`, `files`, `checks`, `graft.issues.list`, `get`, `graft.hosting.file` (a file at a PR's head), in `protocol/schema` and `methods.ts`, with the check that keeps them equal | sidecar | Sidecar Protocol | `scripts/check.py` and the protocol test pass |
| S1b-11 | `pulls` view (main area): list with open, closed and merged; mine, review requested; rows with number, title, author, branch → base, checks dot, review state, comments, updated; the signed-out, no-remote, rate-limited and empty states; opens a PR | views | Pull Requests "List" | e2e on the fake host with recorded data |
| S1b-12 | `pull` view (main area), laid out like GitHub's PR page in Graft's style: header (title, number, state, "author wants to merge N commits from head into base"), tabs **Conversation, Commits, Checks, Files changed**, the right sidebar (reviewers, assignees, labels, milestone, linked issues), the description as Markdown, the timeline (comments, reviews, events), a status box (mergeability and checks summary, no buttons) | views | Pull Requests "Detail"; the layout reference is github.com's PR page (see "Needs the author") | e2e: every tab renders from recorded data; no control that writes |
| S1b-13 | **Files changed**: file list with status and counts, one file's diff from GitHub's patch through the existing diff renderer, a "too large, open on GitHub" notice when GitHub truncates a patch; `.md` files get the **Diff / Preview** switch from S1b-6, previewing the file at the PR's head | views | Markdown Preview ("Pull Requests (G6)"), Pull Requests "Files" | e2e: a PR with a changed README switches between diff and rendered |
| S1b-14 | `issues` list and `issue` detail (main area), sharing the timeline and sidebar parts with the PR view | views | Issues | e2e: list, filters, detail |
| S1b-15 | CI status: the checks dot on PR rows, the status box, the Checks tab (check runs and statuses with state, duration, required or not, link out); the Changes toolbar shows the current branch's PR and its checks | views | CI and Actions "Where CI shows", Provider Model `Check` | e2e: failing, passing, pending, no checks |
| S1b-16 | Commands and layout: "Graft: Pull requests", "Graft: Issues", "Graft: Sign in to GitHub"; the Graft layout can reach them | contributions | S1-15 | opens from the command palette on the fake host |
| S1b-17 | *(optional, can be cut)* Markdown **Changes** mode: the rendered file with changes marked in place, by block, words inside a changed block | views | Markdown Preview "The toggle" | block-diff unit tests (a reflowed paragraph shows unchanged) |

## Croft first (a Croft change before Graft depends on it)

Nothing in this list blocks S1b, because Croft 0.7's API already has `http.request`, `secrets.*`, `projects.*`, `openers.open` and the manifest's `network`, `secrets` and `system.open` permissions (the host has `api/http.rs`, `api/secrets.rs` and `api/projects.rs` at v0.7.0). They are to confirm on the real host (Wiki to check):

- `http.request` really reaches `api.github.com` after the per-host approval, with headers and a body of the size a GraphQL answer has.
- `secrets.set/get` keep a token per sprout across a restart.
- `openers.open` with `target: system` asks before opening an external link.
- Whether a view of a project that is not active keeps running (S1b-1 assumes the host tells the view with `project.activated`, as S1-18 does).

For later, and not needed now: Croft defines the core `hosting` interface (as it does `scm`, whose shape is still open); Graft will implement it once its shape exists, so other sprouts can ask for PRs. An issue on srctool/croft is the next step if the author agrees.

## Needs the author (decision block of the report)

1. **Auth for the first slice.** Recommended: a personal access token typed once in Graft (kept in Croft's `secrets`) plus reuse of `gh auth token` when GitHub's CLI is installed. Reusing `gh` widens the manifest's `process` from `["git"]` to `["git", "gh"]`, which the install prompt shows. OAuth device flow needs a registered GitHub OAuth app (a client id under srctool) and `system.open`; it can follow.
2. **GitHub.com only** in S1b (`api.github.com`); GitHub Enterprise hosts later (per-host approval exists in Croft).
3. **The PR page reference** is taken to be github.com's PR page (header, four tabs, right sidebar, timeline). If the author meant another layout, a screenshot settles it before S1b-12.
4. **Read only** first, as asked; merging, commenting and reviewing are S5.
5. **Release.** v0.1.0 stays on hold. Should it ship after S1b (then 0.1.0 holds S1 and S1b), or should S1b be 0.2.0?

## Rulings (small, in the plan so the author sees them)

1. **A new crate `graft-hosting`**, depended on by `graft-sidecar` only; `graft-core` stays Git-only. Only the GitHub module of that crate says "GitHub" (Provider Model). Cost if wrong: move the modules into `graft-core`; no behavior changes.
2. **Hand-written GraphQL queries and serde types**, not `graphql_client`'s code generation: its input is GitHub's schema (over a megabyte) and the sprout's conventions avoid generated code. Cost if wrong: swap the client's query layer; the neutral types and mapping stay.
3. **No SQLite cache in S1b**: ETags and answers are kept in memory per sidecar run; `rusqlite` comes with My Work and notifications. Cost if wrong: a cache layer behind the same client.
4. **Views drive refresh while visible** (list every 60 s, an open PR every 20 s, none when hidden), as the Provider Model says; the sidecar has no background poller. Cost if wrong: a poller later.
5. **A PR's diffs come from GitHub's patches**, not from a local fetch of `pull/<n>/head`; checkout and local review are later. Relative images in a PR's Markdown show their alt text and path in S1b. Cost if wrong: the contents API for images, size capped.
6. **Diff tabs belong to their resource, not to the active project** (S1b-3): the History and Changes panels follow the project; a diff opened for a file keeps showing that file.

## Rules for every task

As S1: tests first where it makes sense, the checks of AGENTS.md section 5 (fmt, clippy, tests on Git 2.54 and 2.38, `scripts/check.py`, `cargo deny`, `sprout validate .`, Biome, `pnpm check`, `pnpm e2e` when views, protocol or e2e change), the ledger line and rulings in `plans/progress.md`, real-host checks listed as "Wiki to check". No token, header or credential appears in a log, fixture, error or test output (ADR-7, Threat Model T8).
