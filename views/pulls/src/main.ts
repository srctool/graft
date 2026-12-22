// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { ChangeRequest } from "@srctool/graft-protocol";
import { hostSidecar, ProjectContext, ViewHost } from "@srctool/graft-shared";
import { PullsPanel } from "./panel.ts";
import "@srctool/graft-shared/hosting.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);
const context = new ProjectContext(host);

const panels = new Map<string, PullsPanel>();
let shown: PullsPanel | null = null;

/**
 * Opens a pull request: the host picks Graft's opener for `?pull=<number>` on the project's root, which shows the
 * pull request's page (S1b-12). Until that view exists the host finds no opener and nothing opens.
 */
function open(root: string, pull: ChangeRequest): void {
  host.request("openers.open", { uri: `${root}?pull=${pull.number}`, preferSprout: "srctool.graft" }).catch(() => {});
}

function show(project: { root: string } | null): void {
  if (project && shown?.root === project.root && shown.attached) return;
  shown?.detach();
  shown = null;
  if (!app) return;
  if (!project) {
    app.textContent = "No project is open. Open a folder to see its pull requests.";
    return;
  }
  let panel = panels.get(project.root);
  if (!panel) {
    const root = project.root;
    panel = new PullsPanel(host, sidecar, root, (pull) => open(root, pull));
    panels.set(root, panel);
  }
  panel.attach(app);
  shown = panel;
}

async function start(): Promise<void> {
  context.subscribe((change) => show(change.project));
  show(await context.start());
  host.handle("lifecycle.shown", () => shown?.look(500));
}

void start();
