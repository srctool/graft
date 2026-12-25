// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ListPanel, opening, startListView, ViewHost } from "@srctool/graft-shared";
import { CompareStore } from "./store.ts";
import { mountCompare } from "./view.ts";
import "@srctool/graft-shared/diff.css";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

void startListView(host, app, "branches compared", "compare", (root) => {
  return new ListPanel(host, root, new CompareStore(opening(sidecar, root), root), mountCompare);
});
