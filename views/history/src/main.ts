// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ListPanel, opening, startListView, ViewHost } from "@srctool/graft-shared";
import { HistoryStore } from "./store.ts";
import { mountHistory } from "./view.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

void startListView(host, app, "local history", "history", (root) => {
  return new ListPanel(host, root, new HistoryStore(opening(sidecar, root), root), mountHistory);
});
