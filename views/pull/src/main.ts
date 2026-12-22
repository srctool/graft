// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, type PullTarget, parsePullUri, ViewHost } from "@srctool/graft-shared";
import { PullPanel } from "./panel.ts";
import type { Tab } from "./store.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/markdown.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

let target: PullTarget | null = null;
let panel: PullPanel | null = null;

const openExternal = (url: string) => {
  host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
};

/** The pull request on screen: it keeps its own project when another is selected, as a diff tab keeps its file. */
function show(next: PullTarget, tab: Tab = "conversation"): void {
  if (!app) return;
  if (panel && target?.root === next.root && target.number === next.number) return;
  panel?.detach();
  target = next;
  panel = new PullPanel(host, sidecar, next.root, next.number, openExternal);
  panel.attach(app);
  if (tab !== "conversation") void panel.store.setTab(tab);
}

host.handle("openers.handle", async (params) => {
  const { uris } = params as { uris?: string[] };
  const found = (uris ?? []).map(parsePullUri).find((t) => t !== null);
  if (!found) return { handled: false };
  show(found);
  return { handled: true };
});

host.handle("lifecycle.shown", () => panel?.look(500));
host.handle("lifecycle.saveState", () => ({ state: { target, tab: panel?.store.state.tab } }));
host.handle("lifecycle.restoreState", async (params) => {
  const saved = (params as { state?: { target?: PullTarget | null; tab?: Tab } }).state;
  if (saved?.target) show(saved.target, saved.tab);
  return null;
});

app.textContent = "Open a pull request from the Pull requests view.";
