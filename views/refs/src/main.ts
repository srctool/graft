// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import {
  hostSidecar,
  onHostEvent,
  ProjectContext,
  publishReveal,
  rootOf,
  SNAPSHOT_CHANGED,
  ViewHost,
} from "@srctool/graft-shared";
import { type Open, RefsStore } from "./store.ts";
import { mountRefs } from "./view.ts";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);
const context = new ProjectContext(host);

/** A store for every project shown, by root: switching back finds the filter and the cursor where they were. */
const stores = new Map<string, RefsStore>();
/** The open sections the host gave back, for stores made later. */
let restored: Record<string, Open> = {};
let shown: { root: string; store: RefsStore; dispose: () => void } | null = null;

function show(root: string | null): void {
  if (!app || (root !== null && shown?.root === root)) return;
  shown?.dispose();
  shown = null;
  if (root === null) {
    app.textContent = "No project is open.";
    return;
  }
  let store = stores.get(root);
  if (!store) {
    store = new RefsStore(sidecar, root);
    store.restoreOpen(restored[root]);
    stores.set(root, store);
  }
  const dispose = mountRefs(app, store, (ref) => publishReveal(host, { root, ref: ref.fullRef, hash: ref.hash }));
  shown = { root, store, dispose };
  void store.load();
}

const look = () => void shown?.store.load();

onHostEvent(host, SNAPSHOT_CHANGED, (payload) => {
  if (rootOf(payload) === shown?.root) look();
});
window.addEventListener("focus", look);
host.handle("lifecycle.shown", look);
host.handle("lifecycle.saveState", () => ({
  state: { open: { ...restored, ...Object.fromEntries([...stores].map(([root, s]) => [root, s.state.open])) } },
}));
host.handle("lifecycle.restoreState", (params) => {
  restored = (params as { state?: { open?: Record<string, Open> } }).state?.open ?? {};
  for (const [root, store] of stores) store.restoreOpen(restored[root]);
  return null;
});

context.subscribe((change) => show(change.project?.root ?? null));
void context.start().then((project) => show(project?.root ?? null));
