// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { folderUri } from "./launch.ts";
import { ReviewStore } from "./review.ts";
import { AgentsStore } from "./store.ts";
import { mountAgents } from "./view.ts";

/** An agent writes files while its page is open, so it is read more often than a hosted list. */
const POLL_MS = 10_000;

export function agentsPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<AgentsStore> {
  const hooks = {
    open: async (path: string) => {
      await host.request("projects.open", { uri: folderUri(path) });
    },
    copy: async (text: string) => {
      await host.request("clipboard.write", { text });
    },
    shell: navigator.userAgent.includes("Windows") ? ("powershell" as const) : ("posix" as const),
  };
  const store = new AgentsStore(opening(sidecar, root), root);
  const review = new ReviewStore(opening(sidecar, root), root, (path) => opening(sidecar, path));
  // What was done in the review moves the list's counts.
  let busy = false;
  review.subscribe((state) => {
    if (busy && !state.busy) void store.load();
    busy = state.busy;
  });
  return new ListPanel(host, root, store, (element, s) => mountAgents(element, s, review, hooks), POLL_MS);
}
