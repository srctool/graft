# UI polish: main view

Asked on 2026-12-30: hide the companion strip on Graft's main view unless a companion connects to it, make the commit panel less confusing, show the history in columns, and unslop the design. The columns are built (`feat/history-columns`). The rest is picks only, with no code yet.

## 1. Companion strip

The strip with one "G" is Croft's companion rail, not Graft's (`packages/shell/src/companion/croft-companion.ts`, `croft-companion-rail`; checked at Croft v0.10.1). It shows whenever any sprout in the field declares a companion. Graft declares one, "Source control", for use beside Tend. `companions::beside` also opens a sprout's own companion beside that sprout, so Graft's source control can open next to Graft itself.

**What Croft needs** (`crates/croft-core/src/companions.rs` and the rail):

- A way for a companion to say it does not belong beside its own sprout, such as `besideSelf = false` on `contributes.companions`. Then `beside` skips it for its own sprout.
- The rail lists, for the focused sprout, only the companions that may show beside it: those of another sprout with an integration with it, and its own unless it opted out. With none, the rail is hidden.

Graft can't do this itself. `companions.hide` closes the area but leaves the rail, and it marks the companion dismissed, so it would stop opening beside Tend. Dropping the companion would lose source control beside Tend.

Not filed on srctool/croft yet.

## 2. Commit panel

Today: 21 buttons with the same look in seven rows above the changes.

| Action | Where it goes |
|---|---|
| Stage all, Unstage all | On the "Unstaged" and "Staged" group headings |
| Stash… | Stays, one button above the changes |
| Undo, Redo, Refresh | Icons in the top toolbar, beside Pull and Fetch |
| Branches and tags…, Worktrees…, Submodules… | Their headings in the left panel, which already lists them |
| Shelve…, Changelists, Local history, Patches…, Ignore files…, Clean… | A `⋯` menu, group "Changes" |
| Fixup…, Rewrite history…, Reflog | The same menu, group "History" |
| Config…, Profiles…, SSH keys… | The same menu, group "Repository" |

The panel then starts with one row (Stash…, `⋯`) and the changed files. No action is removed.

## 3. Design

What reads as generic or unclear, and the change:

1. Every control has the same outline, so nothing leads. Make secondary actions borderless and keep one filled button, **Commit**.
2. Three toolbars are stacked above the history. Merge them into one row: branch, Pull, Push, Fetch, then search. Put "All branches", "Hide remotes" and "First parent" behind a **Filter** button.
3. Pull, Push and Fetch are text only. Give each an icon and keep the word.
4. `// WIP (1 file)` uses a code comment as a label. Say "Uncommitted changes (1 file)".
5. The left panel always lists Agents, Stacks and Bisect, even when empty. Show them only when they hold something, and reach them from the `⋯` menu.
6. Tags have a dashed outline, which looks like a drop target. Use a solid outline and a tag mark.
7. "Commit and Push" wraps to two lines and squeezes the hint beside it. Give the two buttons one row and put the hint under them.

Keep: the graph and its colours, the dense 24 px rows, and the three-panel layout.

## Order

2, then 3, each as its own pull request. 1 waits for Croft.
