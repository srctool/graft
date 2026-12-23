// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ListPanel, opening, startListView, ViewHost } from "@srctool/graft-shared";
import { PullsStore } from "./store.ts";
import { mountPulls } from "./view.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

void startListView(host, app, "pull requests", "pulls", (root) => {
  // The repository is read from the project's folder, so the session is opened first. A click opens the pull
  // request's page: the host picks Graft's opener for `?pull=<number>` on the project's root.
  return new ListPanel(host, root, new PullsStore(opening(sidecar, root), root), (at, store) =>
    mountPulls(at, store, {
      open: (pull) => {
        host
          .request("openers.open", { uri: `${root}?pull=${pull.number}`, preferSprout: "srctool.graft" })
          .catch(() => {});
      },
    }),
  );
});
