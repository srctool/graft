// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { Mode } from "@srctool/graft-shared";
import { hostSidecar, onHostEvent, parseDiffUri, rootOf, STATUS_CHANGED, ViewHost } from "@srctool/graft-shared";
import { mountMerge } from "./merge.ts";
import { DiffStore, type FileView } from "./store.ts";

import { mountDiff } from "./view.ts";
import "@srctool/graft-shared/diff.css";
import "@srctool/graft-shared/markdown.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");

const sidecar = hostSidecar(host);
const store = new DiffStore(sidecar);
// One view, two screens: the diff, and the merge editor for a file in conflict.
const diffHost = document.createElement("div");
const mergeHost = document.createElement("div");
diffHost.className = "screen";
mergeHost.className = "merge";
mergeHost.hidden = true;
app.append(diffHost, mergeHost);
const merge = mountMerge(mergeHost, sidecar);
mountDiff(diffHost, store, {
  // A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
  openExternal: async (url) => {
    await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
  },
});

// The host hands the view the file to show (`openers.handle`), again whenever another file is opened in it.
host.handle("openers.handle", async (params) => {
  const { uris } = params as { uris?: string[] };
  const target = (uris ?? []).map(parseDiffUri).find((t) => t !== null);
  if (!target) return { handled: false };
  mergeHost.hidden = !target.conflict;
  diffHost.hidden = !!target.conflict;
  if (target.conflict) void merge(target);
  else await store.show(target);
  return { handled: true };
});

// The same file looked at again when the view comes back: it may have changed meanwhile.
const look = () => {
  if (store.state.phase === "ready") void store.reload();
};
// The file may have changed under the open diff. The sidecar's `graft.statusChanged` only says the *list* of changed
// files moved, which an edit inside an already changed file doesn't do, so the view also listens to the host's own
// `fs.changed` for its root.
for (const topic of [STATUS_CHANGED, "fs.changed"]) {
  onHostEvent(host, topic, (payload) => {
    if (rootOf(payload) === store.state.target?.root) look();
  });
}
host.handle("lifecycle.shown", look);
window.addEventListener("focus", look);

host.handle("lifecycle.saveState", () => {
  const { target, mode, cursor } = store.state;
  return { state: { target, mode, cursor, views: store.views } };
});
host.handle("lifecycle.restoreState", async (params) => {
  const saved = (
    params as { state?: { target?: unknown; mode?: Mode; cursor?: number; views?: Record<string, FileView> } }
  ).state;
  if (saved?.mode) store.setMode(saved.mode);
  store.restoreViews(saved?.views);
  if (saved?.target) await store.show(saved.target as NonNullable<typeof store.state.target>, saved.cursor ?? 0);
  return null;
});
