# Changelog

## Unreleased

## 0.6.0 (2026-12-30)

- The left panel's headings stay in view: each open section scrolls on its own. Agents, Stacks and Bisect show only when they hold something; the changes panel's **⋯** menu starts them.
- The history columns can be resized: drag a border in the header, or focus it and use the arrow keys; double-click gives the width back. The widths are saved with the view.
- Pointing at a row's **Branch / tag** cell lists all of its names, so the ones behind `+2` are read without selecting the commit.
- A commit's actions (cherry-pick, revert, save patch, reset, rebase, bisect) are in an **Actions ⋯** menu above its details.
- Fixed: selecting text on the history list no longer paints parts of a row a second time over its branch names.

**Not yet tried in a real Croft**: all of the above was tested against a stand-in for Croft. To check by hand:

- Actions menu: select a commit and open **Actions ⋯**; close it with **Escape** and by clicking outside; revert and reset from it.
- Ref list: point at a **Branch / tag** cell with `+2`; scroll while it is open; click it and see the row selected.
- Columns: drag each border in the header, use the arrow keys on a focused border, double-click to reset; close and reopen Graft and see the widths kept.
- Left panel: with many branches and tags, check every heading stays in view and each section scrolls; in a repository with no linked working tree, stack or bisect, start each from the right panel's **⋯** menu.
- The checks listed under 0.5.0 and 0.4.0 are also still open.

## 0.5.0 (2026-12-30)

- A quieter main view: only **Commit** is filled, Pull, Push and Fetch have icons, the search and filters are one row with a **Filter** button, the working tree row reads **Uncommitted changes**, tags have a mark instead of a dashed outline, and the commit buttons share one row with the hint under them.
- The commit panel is calmer: **Stash…** and a **⋯** menu above the changes, grouped as Changes, History and Repository. **Stage all** and **Unstage all** are on the file group headings, and Undo, Redo and Refresh are beside Pull and Fetch.
- The history list has columns: branch and tag names, graph, commit message, author, date and SHA, with a header. A wide graph no longer pushes the messages away, and a row shows its names and message in full on hover.

**Not yet tried in a real Croft**: all of the above was tested against a stand-in for Croft. To check by hand:

- Columns: in a repository with several branches, tags and merges, check the columns line up with their headings, at a wide and a narrow window; hover a long branch name.
- Commit panel: open every entry of the **⋯** menu once; press **Escape** and click outside to close it; **Stage all** and **Unstage all** with a submodule changed.
- Top bar: Undo, Redo and Refresh beside Fetch, in light and dark.
- Filter: turn on **Hide remotes**, close the row, and see **Filter (1)**.
- Commit box: **Commit** and **Commit and Push** share a row, with the hint under them.
- The blame, clone and Repositories checks listed under 0.4.0 are also still open.

## 0.4.0 (2026-12-29)

- **Blame and file history**: who last changed each line and every commit of a file, following renames, from a diff, a commit's files, the changed files or **Graft: Blame file** and **Graft: File history**.
- **Graft: Clone…** and **Graft: New repository…**, also offered with no project open and in a folder that is not a repository. A clone runs as a job in Croft and can be cancelled. Signed in to GitHub, pick one of your repositories.
- A folder owned by another user now says so and shows the command that trusts it. Graft never runs that command.
- **Graft: Repositories**: every open project's repository, with **Fetch all** and **Pull all** (fast-forward only, and only where no tracked file is changed).

**Not yet tried in a real Croft**: all of the above was tested against a stand-in for Croft. To check by hand:

- Blame (S9): open a file of 10,000 lines or more and scroll it; click a commit and see it selected in the history; **↶** goes to the version before that commit.
- File history (S9): select a file in Croft's tree and run **Graft: File history** and **Graft: Blame file**; with nothing selected a message says to select one. On a renamed file the list goes back past the rename.
- Clone (S9): clone a private repository over https and over ssh with a profile; watch it in Croft's job list, switch project meanwhile, and cancel one there; check no folder is left and that Croft asks before opening the new one.
- Clone from GitHub (S9): pick a private repository with your own account, search for one by name, and check the wording when signed out.
- A folder owned by another user (S9): open one on a shared drive, on each system you have; the dialog shows a command, and after running it the history loads.
- Repositories (S9): with several projects open, including a private one and one that needs a password, fetch all and pull all; switch project meanwhile and come back; stop one run from Croft's job list.
- New repository (S9): with no project open, and in a folder that is not a repository.

## 0.3.0 (2026-12-28)

- One window with three panels: branches and more on the left, the history in the middle, the selected commit's details on the right. Diffs and every other page open in the middle.
- Stacked branches: make a stack, restack it, submit its pull requests and delete what was merged.
- **Graft: CI runs**: a repository's runs and jobs, re-run or cancel them, run a workflow, approve a deployment.
- Agent worktrees: give an agent a task in a worktree of its own, review its changes and merge them.
- **Fixup and absorb**: put staged changes into the commits they belong to, amend into or reword an earlier commit, squash fixups.
- **Bisect**: find the commit that broke something, in a working tree of its own.
- **Patches**: make one from changes or commits, and apply one that was pasted, read from a file or fetched from GitHub.
- **Config**: the git configuration with the file each value comes from, edited per scope.
- **Rewrite history**: change an author, remove a path or a secret, drop large files or extract a folder, with every ref backed up first. Needs `git filter-repo`, and has not yet been run against it.
- **Graft: Project boards** (read only): needs the `read:project` permission, and has not yet been tried against GitHub.
- More tools for AI agents over MCP: status, diff, history, commit, stash, shelve, local history, worktrees and pull requests.
- Fixed: a click on a Graft panel that did not have the focus could be lost, because the panel redrew itself while reading again.
- A left panel with local branches, remote branches and tags: filter by typing, click to find a branch's commit in the history, double-click or `Enter` to check it out.
- The left panel also lists worktrees, submodules, and, for a GitHub repository, pull requests and issues. A click on a pull request shows its state and checks in the right panel.
- From the left panel a branch or tag can be shown alone in the history (Solo), left out (Hide) or kept at the top of its list (Pin): right click, `Shift+F10` or `⋯`.
- Fixed: Graft shows in Croft's floating menu as a sprout again, not only as a companion.
- The source control companion keeps to the changed files: **Stash…**, **Shelve…**, **Changelists**, the commit box and the saved stashes and shelves. The sync bar and the other tools stay in Graft's own window.

## 0.2.0 (2026-12-26)

- An editor for `.gitignore`, `.git/info/exclude` and the global ignore file: it shows what the line under the cursor matches and warns about a negation that cannot work.
- Markdown preview in Compare and Local History; in previews, links to other Markdown files open with a way back and the repository's images are shown.
- Fixed: after a few idle minutes, commit details and other panels failed with "That folder is not open in
  Graft".

- Local history: Graft snapshots the working tree on a timer and before checkout, pull and discard. See what
  differs since a snapshot and restore one file or all of them.
- Discard a file's unstaged changes, after a question; a copy stays in local history.
- Changelists: a repository can group its changes into named lists in place of staged and unstaged, each with
  its own commit message. Commit or discard one list at a time.
- Source control companion: the changes panel beside another sprout, such as Tend. Files open as diffs in Graft.
- A tick on each file says what the commit takes, and **Commit and Push** does both.
- Graph: search by message, author, hash, file path, changed text or author type; show all branches or the
  current one, hide remotes, follow first parents only, and solo or hide any branch.
- Reflog: where `HEAD` and each branch have been, and the commits nothing points to any more. Check a commit
  out, start a branch on it, or put a branch back where it was.
- Graph: a notice when a branch is rewritten or deleted from outside Graft, with Restore.
- Compare two branches, tags or commits: what each has that the other doesn't, the files that differ, and
  whether a merge would conflict.
- Shelves: put files, hunks or lines aside under a name; apply or unshelve all or part, to a new branch too; rename, merge, export and import patches, and 30 days to restore a deleted shelf.
- Profiles: a name, email, signing and SSH key per profile, chosen by folder or remote rules or pinned to a repository, written into git's own configuration so every tool commits as the same person. Graft now asks for access to `~/.gitconfig` and `~/.config/graft`.
- SSH setup: see your keys, make one with a passphrase, add it to the agent, show its public half, test a host and trust its key, checked against GitHub's published fingerprint. Graft now asks for access to `~/.ssh` and to run OpenSSH.
- A `graft` command line, downloaded beside the sprout: `whoami` and `doctor` say who commits and pushes in a folder, `guard --staged` checks a commit for secrets and large files, and `snapshot` keeps the working tree in local history.
- The source control companion lists stashes and shelves: bring one back, or open its files as diffs in Graft.
- Worktrees: every working tree with its branch, changes and upstream counts; make one for a new or existing branch or a commit, lock, rename, prune and repair, and remove one with its changes kept in a stash.
- Submodules: each one with its state, nested ones too; initialize, update to the recorded commit or the remote's tip, stage a moved pointer, sync URLs, add, change and remove.
- A changed submodule's section says its branch, and you can commit in it and then stage the parent's pointer.
- GitHub accounts per profile: a repository uses the account of its profile, so work and personal tokens don't mix.
- The graph marks a branch that has an open pull request with its number.
- Pull requests: open one for the checked-out branch, check one out, approve, ask for changes or comment, and merge.
- Issues: open one, comment, edit, close and reopen, and start work on one (a `<number>-<title>` branch, with you assigned).
- **Graft: My Work**: review requests, your pull requests, assigned issues, mentions and unread notifications across repositories.
- Stash: everything, chosen files or picked lines; apply, pop, branch, rename, drop and clear, with 30 days to restore a dropped stash. Stashes show on the graph.
- Conflicts: take ours or theirs from the file list, resolve in a three-pane merge editor, or use your configured merge tool.
- Interactive rebase from a commit in the graph: reorder, reword, edit, squash, fixup and drop in a list.
- Merge, rebase, cherry-pick, revert and reset: from **Branches and tags…** and from a commit in the graph (Ctrl
  or Cmd marks several). A banner in Changes continues, skips or aborts one that stopped on conflicts.
- **Branches and tags…** in Changes: create, rename, delete and set the upstream of branches, locally and on a
  remote; create lightweight, annotated or signed tags, check them out, push and delete them.
- **Add a template…** in the ignore file editor adds one of GitHub's `.gitignore` templates, bundled with
  Graft, without repeating lines the file already has.
- Ignore an untracked file, its folder or its extension in `.gitignore`, `.git/info/exclude` or the global
  ignore file, and **Clean…** to delete the untracked or ignored files you tick.
- **Undo** and **Redo** (`Mod+Z`, `Mod+Shift+Z`) for commits, branch switches, pulls and restores made in
  Graft, from a log in the repository (`.git/graft/oplog.jsonl`).

## 0.1.0 (2026-12-23)

The first release of Graft as a Croft sprout. Needs Croft 0.7 and Git 2.38 or newer.

### Working copy

- Changed files by group, including submodules, following the active project.
- Unified and side-by-side diffs; stage and unstage files, hunks and lines.
- Commit, amend and sign off, with checks before the commit.
- Fetch, pull and push; switch and create branches. A forced push always uses a lease.
- A status bar item and a dock badge for the active project.

### History

- A commit graph with a details pane.

### GitHub (read only, github.com)

- Sign in with a token or your `gh` sign-in; the token is kept in the system keychain.
- Pull requests and issues: lists and pages, with a pull request's commits, checks and changed files.
- CI status on lists and pull requests, and the current branch's pull request in the Changes view.
- Commands: "Graft: Pull requests", "Graft: Issues" and "Graft: Sign in to GitHub".

### Markdown

- A changed Markdown file as a diff, as a rendered preview, or rendered with its changes marked.

### For other tools

- MCP tools `graft_status`, `graft_diff`, `graft_stage` and `graft_commit`.
- "Review in Graft" from Farmhand, and the `scm` interface for other sprouts.

### Known limits

- The packages are unsigned: Croft warns before installing.
- A command chosen while no Graft view is open may do nothing.
- No file tree decorations yet (#330).
