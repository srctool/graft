// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, isMarkdownPath, type PullTarget, parsePullUri, ViewHost } from "@srctool/graft-shared";
import { PullPanel } from "./panel.ts";
import type { FileView, Tab } from "./store.ts";
import "@srctool/graft-shared/diff.css";
import "@srctool/graft-shared/conversation.css";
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
function show(next: PullTarget, tab: Tab = "conversation", fileView: FileView = "diff"): void {
  if (!app) return;
  if (panel && target?.root === next.root && target.number === next.number) return;
  panel?.detach();
  target = next;
  panel = new PullPanel(host, sidecar, next.root, next.number, {
    openExternal,
    openIssue: (number) => {
      host
        .request("openers.open", { uri: `${next.root}?issue=${number}`, preferSprout: "srctool.graft" })
        .catch(() => {});
    },
  });
  panel.attach(app);
  if (fileView !== "diff") void panel.store.setFileView(fileView);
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
host.handle("lifecycle.saveState", () => ({
  state: { target, tab: panel?.store.state.tab, fileView: panel?.store.state.fileView },
}));
host.handle("lifecycle.restoreState", async (params) => {
  const saved = (
    params as {
      state?: { target?: PullTarget | null; tab?: Tab; fileView?: FileView };
    }
  ).state;
  if (saved?.target) show(saved.target, saved.tab, saved.fileView);
  return null;
});

document.addEventListener("keydown", (event) => {
  const store = panel?.store;
  if (!store || !(event.metaKey || event.ctrlKey) || !event.altKey || event.key.toLowerCase() !== "m") return;
  if (store.state.tab !== "files" || !isMarkdownPath(store.selectedFile?.path ?? "")) return;
  event.preventDefault();
  const next = { diff: "preview", preview: "changes", changes: "diff" } as const;
  void store.setFileView(next[store.state.fileView]);
});

app.textContent = "Open a pull request from the Pull requests view.";
