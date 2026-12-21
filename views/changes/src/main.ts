// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import {
  activatedRoot,
  diffUri,
  hostSidecar,
  onHostEvent,
  opening,
  PROJECT_ACTIVATED,
  parseReviewUri,
  rootOf,
  SNAPSHOT_CHANGED,
  STATUS_CHANGED,
  ViewHost,
} from "@srctool/graft-shared";
import { CommitStore } from "./commit.ts";
import { mountCommitBox } from "./commit-view.ts";
import type { Row } from "./model.ts";
import { ChangesStore } from "./store.ts";
import { ToolbarStore } from "./toolbar.ts";
import { mountToolbar } from "./toolbar-view.ts";
import { mountChanges } from "./view.ts";
import "./styles.css";

interface Project {
  id: string;
}

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");

async function start(): Promise<void> {
  const { project } = await host.request<{ project: Project | null }>("projects.active");
  if (!app) return;
  if (!project) {
    app.textContent = "No project is open. Open a folder to see its changes.";
    return;
  }
  const root = `croft://local/${project.id}/`;
  const sidecar = hostSidecar(host);
  // The status item and the dock badge speak for the active project: this one now, and whichever the user selects next.
  // The sidecar can't ask the host which project is active, so the view tells it. A failure leaves the old project's item.
  const activate = (target: string) => void sidecar.call("graft.activate", { root: target }).catch(() => {});
  activate(root);
  onHostEvent(host, PROJECT_ACTIVATED, (payload) => {
    const target = activatedRoot(payload);
    if (target) activate(target);
  });
  const store = new ChangesStore(sidecar, root);
  const bar = document.createElement("section");
  bar.className = "syncbar";
  bar.setAttribute("aria-label", "Branch and sync");
  const pane = document.createElement("section");
  pane.className = "pane";
  const box = document.createElement("section");
  box.className = "commit-box";
  box.setAttribute("aria-label", "Commit");
  app.replaceChildren(bar, pane, box);
  const commitStore = new CommitStore(sidecar, root, () => store.load());
  mountCommitBox(box, commitStore);
  const toolbar = new ToolbarStore(opening(sidecar, root), root, () => store.load());
  mountToolbar(bar, toolbar);
  void toolbar.refresh();
  // The guards look at what is staged: check again whenever the list of staged files changes.
  let stagedKey = "";
  store.subscribe((state) => {
    if (state.phase !== "ready") return;
    const staged = state.rows.filter((r) => r.section === "staged");
    const key = JSON.stringify(state.groups.map((g) => g.staged.map((r) => r.key)));
    if (key === stagedKey) return;
    stagedKey = key;
    void commitStore.staged(staged.length);
  });
  // Enter or a double click opens the file's diff in the host's diff view: the staged side for a staged row.
  const openDiff = (row: Row): void => {
    const group = store.state.groups.find((g) => g.key === row.groupKey);
    if (!group || group.rootIsBytes) return;
    const uri = diffUri(
      root,
      row.file,
      row.section === "staged" ? "index" : "worktree",
      group.root,
      row.letter === "?",
    );
    void host.request("openers.open", { uri }).catch(() => {});
  };
  mountChanges(pane, store, openDiff);
  void store.load();

  // Farmhand's "Review in Graft": the host hands over one URI with the chat's files. The list narrows to them and the
  // first one's diff opens. A URI that is not a review of this project is not ours: the host tries the next opener.
  host.handle("openers.handle", async (params) => {
    const { uris } = params as { uris?: string[] };
    const review = (uris ?? []).map(parseReviewUri).find((r) => r !== null);
    if (!review || review.root !== root) return { handled: false };
    const first = await store.review(review.paths);
    if (first) openDiff(first);
    return { handled: true };
  });

  // Look again when the sidecar says the list moved, and as a fallback when the view comes back or the window gets
  // focus (a host that doesn't deliver events).
  // A failure on screen stays until Retry: looking again behind the user's back would wipe it while they read it.
  const look = () => {
    if (store.state.phase === "ready") void store.load();
    void toolbar.refresh();
  };
  // The sidecar says when the list of changed files moved: no need to wait for the view to come back.
  onHostEvent(host, STATUS_CHANGED, (payload) => {
    if (rootOf(payload) === root) look();
  });
  // HEAD, a ref or the ahead/behind counts moved (a commit or fetch in a terminal): the toolbar looks again.
  onHostEvent(host, SNAPSHOT_CHANGED, (payload) => {
    if (rootOf(payload) === root) void toolbar.refresh();
  });
  host.handle("lifecycle.shown", look);
  window.addEventListener("focus", look);
  host.handle("lifecycle.saveState", () => ({ state: { cursor: store.state.cursor } }));
  host.handle("lifecycle.restoreState", (params) => {
    const state = (params as { state?: { cursor?: string | null } }).state;
    if (state?.cursor) store.setCursor(state.cursor);
    return null;
  });
}

void start();
