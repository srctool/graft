// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, onHostEvent, opening, rootOf, SNAPSHOT_CHANGED, ViewHost } from "@srctool/graft-shared";
import { GraphStore } from "./store.ts";
import { mountGraph } from "./view.ts";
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
    app.textContent = "No project is open. Open a folder to see its history.";
    return;
  }
  const root = `croft://local/${project.id}/`;
  let pageRows = () => 20;
  const store = new GraphStore(opening(hostSidecar(host), root), root, { detailsDelay: 60, page: () => pageRows() });
  pageRows = mountGraph(app, store).page;
  void store.load();

  // A commit, checkout or fetch moves HEAD or a ref: read the history again. The selection stays on its commit.
  onHostEvent(host, SNAPSHOT_CHANGED, (payload) => {
    if (rootOf(payload) === root) void store.load();
  });
  // A host that doesn't deliver events still gets a fresh history when the view comes back: only when a ref moved,
  // since the view takes focus on every click.
  const look = () => void store.refreshIfStale();
  host.handle("lifecycle.shown", look);
  window.addEventListener("focus", look);

  host.handle("lifecycle.saveState", () => {
    const hash = store.selectedRow()?.hash ?? null;
    return { state: { selected: hash } };
  });
  host.handle("lifecycle.restoreState", async (params) => {
    const selected = (params as { state?: { selected?: string | null } }).state?.selected;
    if (selected) {
      // The first window may not be loaded yet.
      for (let i = 0; i < 50 && store.state.phase === "loading"; i++) await new Promise((r) => setTimeout(r, 20));
      await store.selectHash(selected);
    }
    return null;
  });
}

void start();
