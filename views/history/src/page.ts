// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { HistoryStore } from "./store.ts";
import { mountHistory } from "./view.ts";

export function historyPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<HistoryStore> {
  // A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
  const openExternal = async (url: string) => {
    await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
  };
  return new ListPanel(host, root, new HistoryStore(opening(sidecar, root), root), (element, s) =>
    mountHistory(element, s, { openExternal }),
  );
}
