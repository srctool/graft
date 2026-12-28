// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { PipelinesStore } from "./store.ts";
import { mountPipelines } from "./view.ts";

/** While a run on screen is going; otherwise the minute of a hosted list (CI and Actions, Polling). */
const LIVE_MS = 10_000;

export function pipelinesPage(
  host: ViewHost,
  sidecar: Sidecar,
  root: string,
  open: (uri: string) => void,
): ListPanel<PipelinesStore> {
  const store = new PipelinesStore(opening(sidecar, root), root);
  const hooks = {
    openExternal: (url: string) => {
      host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
    },
    signIn: () => open(`${root}?pulls=open`),
  };
  return new ListPanel(host, root, store, (element, s) => {
    const stop = mountPipelines(element, s, hooks);
    const timer = setInterval(() => {
      if (s.live && document.visibilityState !== "hidden") void s.refresh();
    }, LIVE_MS);
    return () => {
      clearInterval(timer);
      stop();
    };
  });
}
