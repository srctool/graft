// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One project's side panel: the toolbar, the changes list and the commit box, with their stores.
 *
 * A project switch does not destroy a panel. The view keeps one per project it has shown and only draws the active
 * one (`attach`), so what the user was writing in a project's commit box, the cursor in its list and a commit that is
 * still running are there when they switch back. A panel that is not drawn listens to nothing; coming back reloads it.
 */

import {
  blameUri,
  conflictUri,
  diffUri,
  fileHistoryUri,
  folderRoot,
  onHostEvent,
  opening,
  openSetup,
  rootOf,
  type Sidecar,
  SNAPSHOT_CHANGED,
  STATUS_CHANGED,
  shelfUri,
  type ViewHost,
} from "@srctool/graft-shared";
import { BranchPullStore, STANDS_MS } from "./branch-pull.ts";
import { mountBranchPull } from "./branch-pull-view.ts";
import { CommitStore } from "./commit.ts";
import { mountCommitBox } from "./commit-view.ts";
import { configDialog } from "./config.ts";
import { copyCommitDialog } from "./copy-commit.ts";
import { fixupDialog } from "./fixup.ts";
import { ignoreTools, type Tools } from "./ignore.ts";
import type { Row } from "./model.ts";
import { mountOperation } from "./operation.ts";
import { patchesDialog } from "./patches.ts";
import { profileDialog } from "./profile.ts";
import { refsDialog } from "./refs.ts";
import { rewriteDialog } from "./rewrite.ts";
import { mountSaved } from "./saved.ts";
import { shelfDialog } from "./shelf.ts";
import { sshDialog } from "./ssh.ts";
import { stashDialog } from "./stash.ts";
import { ChangesStore } from "./store.ts";
import { submodulesDialog } from "./submodules.ts";
import { ToolbarStore } from "./toolbar.ts";
import { mountToolbar } from "./toolbar-view.ts";
import { mountChanges } from "./view.ts";
import { worktreesDialog } from "./worktrees.ts";

export class ProjectPanel {
  readonly root: string;
  readonly store: ChangesStore;
  readonly commitStore: CommitStore;
  readonly toolbar: ToolbarStore;
  readonly branchPull: BranchPullStore;
  readonly #host: ViewHost;
  readonly #tools: Tools;
  readonly #sidecar: Sidecar;
  /** What the drawn panel must undo when it is put away: listeners, subscriptions, the mounted parts. */
  #stop: Array<() => void> = [];
  /** The staged files as the commit box last heard them: the guards run again only when this changes. */
  #stagedKey = "";

  /** Beside another sprout: the changed files and the commit box, without the sync bar, tools and pull request. */
  readonly #companion: boolean;

  constructor(host: ViewHost, sidecar: Sidecar, root: string, companion = false) {
    this.#companion = companion;
    this.#host = host;
    this.#sidecar = sidecar;
    this.root = root;
    const stash = stashDialog(sidecar, root, (file) => {
      const uri = diffUri(root, file, { commit: file.commit });
      void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    });
    const shelf = shelfDialog(sidecar, root, (saved, file) => {
      const uri = shelfUri(root, file, saved.commit, saved.id);
      void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    });
    this.#tools = {
      ...ignoreTools(sidecar, root),
      refs: refsDialog(sidecar, root),
      stash,
      shelf,
      fixup: fixupDialog(sidecar, root, () => void this.store.load()),
      config: configDialog(sidecar, root),
      rewrite: rewriteDialog(sidecar, root, () => void this.store.load()),
      patches: patchesDialog(
        sidecar,
        root,
        () => void this.store.load(),
        async (text) => {
          await host.request("clipboard.write", { text });
        },
      ),
      profile: profileDialog(sidecar, root),
      ssh: sshDialog(sidecar),
      commitCopy: copyCommitDialog((key, message, stage) => this.store.commitCopy(key, message, stage)),
      submodules: submodulesDialog(sidecar, root, () => void this.store.load()),
      worktrees: worktreesDialog(sidecar, root, () => void this.store.load()),
    };
    this.store = new ChangesStore(sidecar, root);
    this.commitStore = new CommitStore(sidecar, root, () => this.store.load());
    this.toolbar = new ToolbarStore(opening(sidecar, root), root, () => this.store.load());
    this.branchPull = new BranchPullStore(opening(sidecar, root), root);
  }

  get attached(): boolean {
    return this.#stop.length > 0;
  }

  /**
   * Draws the panel into `app` and starts listening. Drawing it again first puts it away. With `top`, the sync bar,
   * the stopped operation and the pull request line go there instead (the workbench's first row).
   */
  attach(app: HTMLElement, top?: HTMLElement): void {
    this.detach();
    const bar = document.createElement("section");
    bar.className = "syncbar";
    bar.setAttribute("aria-label", "Branch and sync");
    const pull = document.createElement("section");
    pull.setAttribute("aria-label", "Pull request of this branch");
    const pane = document.createElement("section");
    pane.className = "pane";
    const box = document.createElement("section");
    box.className = "commit-box";
    box.setAttribute("aria-label", "Commit");
    const operation = document.createElement("section");
    if (top) {
      top.replaceChildren(bar, operation, pull);
      app.replaceChildren(pane, box);
    } else app.replaceChildren(bar, operation, pull, pane, box);
    if (this.#companion) this.#mountSaved(pane);
    this.#stop.push(
      mountCommitBox(box, this.commitStore, async () => {
        await this.toolbar.refresh();
        await this.toolbar.push();
      }),
    );
    this.#stop.push(mountToolbar(bar, this.toolbar));
    // Undo, Redo and Refresh sit with Pull and Fetch; the changes list fills them.
    const quick = document.createElement("span");
    quick.className = "quick";
    if (!this.#companion) bar.querySelector(".toolbar-row")?.append(quick);
    this.#stop.push(mountOperation(operation, this.#sidecar, this.root, this.toolbar, () => void this.store.load()));
    this.#stop.push(
      mountBranchPull(pull, this.branchPull, ({ number }) => {
        const uri = `${this.root}?pull=${number}`;
        void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
      }),
    );
    // The toolbar knows the branch and HEAD; the minute timer brings the checks up to date while the window is seen.
    const lookForPull = () => void this.branchPull.update(this.toolbar.state.snapshot);
    if (!this.#companion) {
      const timer = setInterval(() => {
        if (document.visibilityState !== "hidden") lookForPull();
      }, STANDS_MS);
      this.#stop.push(
        this.toolbar.subscribe(lookForPull),
        () => clearInterval(timer),
        onHostEvent(this.#host, "srctool.graft.hostingChanged", () => {
          this.branchPull.forget();
          lookForPull();
        }),
      );
      lookForPull();
    }
    const openList = (list: "history" | "reflog") => {
      const uri = `${this.root}?${list}=open`;
      void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    };
    this.#stop.push(
      mountChanges(
        pane,
        this.store,
        (row) => this.openDiff(row),
        () => openList("history"),
        () => openList("reflog"),
        this.#tools,
        this.#companion,
        (row, what) => this.openPast(row, what),
        () => this.create(),
        this.#companion ? undefined : quick,
        (query) => {
          const uri = `${this.root}?${query}`;
          void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
        },
      ),
    );
    // What was typed for a list is kept when the panel is put away.
    this.#stop.push(() => void this.commitStore.saveDraft());
    // The guards look at what is staged: check again whenever the list of staged files changes.
    this.#stop.push(
      this.store.subscribe((state) => {
        if (state.phase !== "ready") return;
        this.commitStore.lists(state.lists, (id) => this.store.included(id));
        const key = JSON.stringify(state.groups.map((g) => g.staged.map((r) => r.key)));
        if (key === this.#stagedKey) return;
        this.#stagedKey = key;
        void this.commitStore.staged(state.rows.filter((r) => r.section === "staged").length);
      }),
    );
    // The sidecar says when the list of changed files moved, and when HEAD, a ref or the counts did (a commit or fetch
    // in a terminal). Events of another project's root are not ours.
    this.#stop.push(
      onHostEvent(this.#host, STATUS_CHANGED, (payload) => {
        if (rootOf(payload) === this.root) this.look();
      }),
      onHostEvent(this.#host, SNAPSHOT_CHANGED, (payload) => {
        if (rootOf(payload) === this.root) void this.toolbar.refresh();
      }),
    );
    // A host that doesn't deliver events still gets a reload when the window gets focus.
    const onFocus = () => this.look();
    window.addEventListener("focus", onFocus);
    this.#stop.push(() => window.removeEventListener("focus", onFocus));
    void this.toolbar.refresh();
    // A panel that comes back reloads at once: it heard nothing while it was put away.
    void this.store.load();
  }

  /** The companion's stashes and shelves, between the changed files and the commit box. */
  #mountSaved(after: HTMLElement): void {
    const target = document.createElement("section");
    target.className = "saved";
    target.setAttribute("aria-label", "Stashes and shelves");
    after.after(target);
    const open = (uri: string) =>
      void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    const saved = mountSaved(target, this.#sidecar, this.root, {
      stash: (entry, file) => open(diffUri(this.root, file, { commit: entry.id })),
      shelf: (shelf, file) => open(shelfUri(this.root, file, shelf.commit, shelf.id)),
    });
    let rows: unknown;
    this.#stop.push(
      this.store.subscribe((state) => {
        if (state.phase !== "ready" || state.rows === rows) return;
        rows = state.rows;
        void saved.refresh();
      }),
    );
  }

  /** Stops drawing and listening. The stores, and what they hold, stay. */
  detach(): void {
    for (const stop of this.#stop.splice(0).reverse()) stop();
  }

  /**
   * Looks again: the list when it is on screen, and the toolbar. A failure on screen stays until Retry, because looking
   * again behind the user's back would wipe it while they read it.
   */
  look(): void {
    if (!this.attached) return;
    if (this.store.state.phase === "ready") void this.store.load();
    void this.toolbar.refresh();
  }

  /** **New repository** in the project's folder. */
  create(done?: () => void): void {
    openSetup("init", {
      host: this.#host,
      sidecar: this.#sidecar,
      folder: this.root,
      done: () => {
        void this.store.load();
        void this.toolbar.refresh();
        done?.();
      },
    });
  }

  /** The file's blame as it is on disk, or the commits that changed it. */
  openPast(row: Row, what: "blame" | "history"): void {
    const group = this.store.state.groups.find((g) => g.key === row.groupKey);
    if (!group || group.rootIsBytes) return;
    const root = folderRoot(this.root, group.root);
    const uri = what === "blame" ? blameUri(root, row.file, "worktree") : fileHistoryUri(root, row.file);
    void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
  }

  /** Enter or a double click opens the file's diff in the host's diff view: the staged side for a staged row. */
  openDiff(row: Row): void {
    const group = this.store.state.groups.find((g) => g.key === row.groupKey);
    if (!group || group.rootIsBytes) return;
    const inIndex = row.section === "list" ? !row.file.worktree && !row.file.untracked : row.section === "staged";
    const uri =
      row.letter === "U"
        ? conflictUri(this.root, row.file, group.root)
        : diffUri(this.root, row.file, inIndex ? "index" : "worktree", group.root, row.letter === "?");
    // Named, so a file opens as a diff in Graft and not in the editor the panel sits beside.
    void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
  }
}
