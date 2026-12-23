// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, type IssueTarget, parseIssueUri, ViewHost } from "@srctool/graft-shared";
import { IssuePanel } from "./panel.ts";
import "@srctool/graft-shared/conversation.css";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/markdown.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

let target: IssueTarget | null = null;
let panel: IssuePanel | null = null;

/** The issue on screen: it keeps its own project when another is selected, as a diff tab keeps its file. */
function show(next: IssueTarget): void {
  if (!app) return;
  if (panel && target?.root === next.root && target.number === next.number) return;
  panel?.detach();
  target = next;
  panel = new IssuePanel(host, sidecar, next.root, next.number, {
    openExternal: (url) => {
      host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
    },
  });
  panel.attach(app);
}

host.handle("openers.handle", async (params) => {
  const { uris } = params as { uris?: string[] };
  const found = (uris ?? []).map(parseIssueUri).find((t) => t !== null);
  if (!found) return { handled: false };
  show(found);
  return { handled: true };
});

host.handle("lifecycle.shown", () => panel?.look(500));
host.handle("lifecycle.saveState", () => ({ state: { target } }));
host.handle("lifecycle.restoreState", async (params) => {
  const saved = (params as { state?: { target?: IssueTarget | null } }).state;
  if (saved?.target) show(saved.target);
  return null;
});

app.textContent = "Open an issue from the Issues view.";
