// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { ReposStore } from "./store.ts";
import { mountRepos } from "./view.ts";

const stores = new WeakMap<ViewHost, ReposStore>();

export function reposPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<ReposStore> {
  let store = stores.get(host);
  if (!store) {
    store = new ReposStore(host, sidecar);
    stores.set(host, store);
  }
  return new ListPanel(host, root, store, mountRepos);
}
