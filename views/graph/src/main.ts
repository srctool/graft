// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import "@srctool/graft-shared/setup.css";
import { hostSidecar, ProjectContext, ViewHost } from "@srctool/graft-shared";
import { columnSizes, GraphPanel, type Sizes } from "./panel.ts";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);
const context = new ProjectContext(host);

/** A panel for every project this view has shown, by root: switching back finds the selection where it was left. */
const panels = new Map<string, GraphPanel>();
let shown: GraphPanel | null = null;
/** The commit the host gave back (`lifecycle.restoreState`), for the first panel drawn. */
let restoredSelection: string | null = null;

function show(project: { root: string } | null): void {
  // The same project again (the answer to `start` after the event that already showed it): nothing to redraw.
  if (project && shown?.root === project.root && shown.attached) return;
  shown?.detach();
  shown = null;
  if (!app) return;
  if (!project) {
    app.textContent = "No project is open. Open a folder to see its history.";
    return;
  }
  let panel = panels.get(project.root);
  if (!panel) {
    panel = new GraphPanel(host, sidecar, project.root);
    panels.set(project.root, panel);
  }
  panel.attach(app);
  shown = panel;
  if (restoredSelection) {
    const hash = restoredSelection;
    restoredSelection = null;
    void select(panel, hash);
  }
}

/** The first window may not be loaded yet, so this waits for it. */
async function select(panel: GraphPanel, hash: string): Promise<void> {
  for (let i = 0; i < 50 && panel.store.state.phase === "loading"; i++) await new Promise((r) => setTimeout(r, 20));
  await panel.store.selectHash(hash);
}

async function start(): Promise<void> {
  context.subscribe((change) => show(change.project));
  show(await context.start());

  host.handle("lifecycle.shown", () => shown?.look());
  host.handle("lifecycle.saveState", () => ({
    state: { selected: shown?.store.selectedRow()?.hash ?? null, columns: { ...columnSizes } },
  }));
  host.handle("lifecycle.restoreState", async (params) => {
    const { state } = params as { state?: { selected?: string | null; columns?: Sizes } };
    Object.assign(columnSizes, state?.columns);
    const selected = state?.selected;
    if (!selected) return null;
    if (shown) await select(shown, selected);
    else restoredSelection = selected;
    return null;
  });
}

void start();
