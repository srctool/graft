// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { ReflogStore } from "./store.ts";
import { mountReflog } from "./view.ts";

export function reflogPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<ReflogStore> {
  return new ListPanel(host, root, new ReflogStore(opening(sidecar, root), root), mountReflog);
}
