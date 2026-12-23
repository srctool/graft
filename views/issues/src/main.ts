// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ListPanel, opening, startListView, ViewHost } from "@srctool/graft-shared";
import { IssuesStore } from "./store.ts";
import { mountIssues } from "./view.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

void startListView(host, app, "issues", "issues", (root) => {
  return new ListPanel(host, root, new IssuesStore(opening(sidecar, root), root), (at, store) =>
    mountIssues(at, store, {
      open: (issue) => {
        const uri = `${root}?issue=${issue.number}`;
        host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
      },
    }),
  );
});
