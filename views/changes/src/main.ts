// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { diffUri, hostSidecar, onHostEvent, rootOf, STATUS_CHANGED, ViewHost } from "@srctool/graft-shared";
import { CommitStore } from "./commit.ts";
import { mountCommitBox } from "./commit-view.ts";
import { ChangesStore } from "./store.ts";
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
  const store = new ChangesStore(sidecar, root);
  const pane = document.createElement("section");
  pane.className = "pane";
  const box = document.createElement("section");
  box.className = "commit-box";
  box.setAttribute("aria-label", "Commit");
  app.replaceChildren(pane, box);
  const commitStore = new CommitStore(sidecar, root, () => store.load());
  mountCommitBox(box, commitStore);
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
  mountChanges(pane, store, (row) => {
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
  });
  void store.load();

  // Look again when the sidecar says the list moved, and as a fallback when the view comes back or the window gets
  // focus (a host that doesn't deliver events).
  // A failure on screen stays until Retry: looking again behind the user's back would wipe it while they read it.
  const look = () => {
    if (store.state.phase === "ready") void store.load();
  };
  // The sidecar says when the list of changed files moved: no need to wait for the view to come back.
  onHostEvent(host, STATUS_CHANGED, (payload) => {
    if (rootOf(payload) === root) look();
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
