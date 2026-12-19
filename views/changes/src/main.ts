// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { diffUri, hostSidecar, ViewHost } from "@srctool/graft-shared";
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
  const store = new ChangesStore(hostSidecar(host), root);
  // Enter or a double click opens the file's diff in the host's diff view: the staged side for a staged row.
  mountChanges(app, store, (row) => {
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

  // The sidecar tells the host when files change (S1-15 wires that to this view); until then, look again when the
  // view comes back or the window gets focus.
  // A failure on screen stays until Retry: looking again behind the user's back would wipe it while they read it.
  const look = () => {
    if (store.state.phase === "ready") void store.load();
  };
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
