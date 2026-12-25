// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ListPanel, opening, startListView, ViewHost } from "@srctool/graft-shared";
import { HistoryStore } from "./store.ts";
import { mountHistory } from "./view.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "@srctool/graft-shared/markdown.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);
// A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
const openExternal = async (url: string) => {
  await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
};

void startListView(host, app, "local history", "history", (root) => {
  const store = new HistoryStore(opening(sidecar, root), root);
  return new ListPanel(host, root, store, (element, s) => mountHistory(element, s, { openExternal }));
});
