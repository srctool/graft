# Release checks

What Wiki checks by hand on the release build. Each release's notes repeat its list.

## v0.6.0 (main view)

The list is in the 0.6.0 section of `CHANGELOG.md`.

## v0.5.0 (main view)

The list is in the 0.5.0 section of `CHANGELOG.md`.

## v0.4.0 (S9)

- Blame (S9): open a file of 10,000 lines or more and scroll it; click a commit and see it selected in the history; **↶** goes to the version before that commit.
- File history (S9): select a file in Croft's tree and run **Graft: File history** and **Graft: Blame file**; with nothing selected a message says to select one. On a renamed file the list goes back past the rename.
- Clone (S9): clone a private repository over https and over ssh with a profile; watch it in Croft's job list, switch project meanwhile, and cancel one there; check no folder is left and that Croft asks before opening the new one.
- Clone from GitHub (S9): pick a private repository with your own account, search for one by name, and check the wording when signed out.
- A folder owned by another user (S9): open one on a shared drive, on each system you have; the dialog shows a command, and after running it the history loads.
- Repositories (S9): with several projects open, including a private one and one that needs a password, fetch all and pull all; switch project meanwhile and come back; stop one run from Croft's job list.
- New repository (S9): with no project open, and in a folder that is not a repository.

## v0.3.0 (S2b and S6 to S8)

- Left panel: it sits beside the history, stays usable at the side area's narrowest width, and clicking a branch selects its commit (the two views talk through `events.publish`, tried only in the fake shell).
- Left panel: with your own GitHub account, Pull Requests and Issues fill in, a pull request's summary shows its checks, and submodules and worktrees of a real repository are listed (tried only on recorded data).
- Left panel: Solo, Hide and Pin from a branch's menu (right click) work inside Croft, the history's own Branches list shows the same, and pins are still there after a restart.
- Three panels in Croft: `F6` moves between them in order; each view has its empty, loading and error states; note the memory the two views use against the 40 MB the manifest asks for.
- Croft with Tend, Farmhand and Graft on: Graft is in the floating menu as a sprout; focusing it shows Graft's own layout.
- The companion beside Tend shows the changed files with three buttons (Stash, Shelve, Changelists) and the commit box; **Commit and Push** still pushes, and a failed push says why.
- Changes: click a changed file. Its diff shows in the History panel under "History ›". 0.1.0 is expected to show nothing here; this was found only in the fake shell.
- From that diff, use "History ›" or `Escape`: the graph comes back with the same commit selected and the same scroll position.
- Update from 0.1.0 with Graft already open in a project: the History panel appears where the graph was (the view was renamed from `graph` to `workbench`, so a saved layout may still name the old one).
- With two projects: each keeps its own page when you switch between them.
- Agents (S6): in a real Croft, **New agent task**, copy the launch command and run it in a terminal; **Open as project** (Croft asks first); paste **Copy feedback** to the agent; review, commit and **Merge into base**, then **Discard**.
- CI (S6): on a real repository, open **Graft: CI runs**; **Re-run failed jobs**, **Cancel** a run, **Run workflow** on one with inputs, approve a fork run or a deployment if you have one (the token needs write access to Actions), and open **Full log**.
- Stacks (S6): on a real repository, make a stack of two or three branches, **Submit**, squash-merge the bottom pull request on GitHub, then **Delete merged branch**, **Sync** and **Submit** again.
- Fixup (S6): on a branch with a few commits, stage edits and **Absorb**, check the preview, then **Undo**; try **Amend into** and **Reword** on a commit that is already pushed.
- Agent tools (S6): from an agent connected to Croft, ask it to shelve, list shelves and unshelve, then to restore a file from Local History; check Croft asks before the first write.
- Bisect (S7): on a real repository, find a commit with **Bisect**; open the temporary folder it names and try `git bisect run` there, then **Finish**.
- Patches (S7): save a range as a patch, apply it in another clone as commits; fetch a pull request’s patch by its address.
- Config (S7): open **Config…** on your own machine: check the scopes and includes read right, change a global value, and confirm the Graft block in `~/.gitconfig` is unchanged.
- **History rewriting (S7), not run against the real tool:** install `git filter-repo`, and on a throwaway clone remove a path, replace a text, change an author and extract a folder; check `origin` is still there, the files match the new commits, and **Restore** brings everything back.
- **Project boards (S8), not run against GitHub:** open **Graft: Project boards** with a token without `read:project` (the page should say what to run), then run `gh auth refresh -s read:project`, sign in again and compare a board with the one on github.com.

## v0.2.0 (S1c to S5)

- Croft shows the new permissions on update: `~/.gitconfig`, `~/.config/graft`, `~/.ssh`, and running `ssh`, `ssh-keygen`, `ssh-add`, `ssh-keyscan`.
- Profiles: make one with a folder rule, write the change to `~/.gitconfig`, commit in that folder from a terminal and check the author.
- SSH keys: make a key with a passphrase, add it to the agent (macOS keychain), test `github.com`. This also checks that Croft hands the sidecar `SSH_AUTH_SOCK`.
- SSH keys on Windows: the same, with the Windows OpenSSH agent running.
- The `graft` download: put it on `PATH` (macOS: it is unsigned, so allow it in Privacy & Security), run `graft whoami` and `graft doctor` in a repository.
- The companion beside Tend: open Stashes and Shelves, open a file (it shows in Graft's diff) and bring one back.
- Worktrees: make one for a new branch, see its changes in Changes, then remove it with a change in it and find the change in Stash.
- Submodules in a real repository that has them: open the panel, init and update one, and stage a moved pointer.
- Commit inside a submodule from Changes with "stage the pointer" ticked; the parent is staged, not committed.
- GitHub per profile: sign in on a Default repository, then on one pinned to another profile, and switch between the two; each keeps its own account. An older token stays signed in after the update.
- Signed in, on a repository with an open pull request: the graph shows its number on the branch.
- On a real test repository, with a token that can write: open a pull request from Graft, check it out, approve someone else's, and merge one with **Delete the branch after**.
- Issues on a test repository: open one, comment, close and reopen it, then **Start work** and check the branch and assignee.
- **Graft: My Work** with your real account: the four lists, **Mark read** (the inbox needs a classic token with `notifications`), and a desktop notification arriving while the view is open.
