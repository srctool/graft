// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { CompareStore } from "./store.ts";
import { mountCompare } from "./view.ts";

export function comparePage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<CompareStore> {
  // A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
  const openExternal = async (url: string) => {
    await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
  };
  return new ListPanel(host, root, new CompareStore(opening(sidecar, root), root), (element, s) =>
    mountCompare(element, s, { openExternal }),
  );
}
