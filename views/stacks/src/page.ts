// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, onHostEvent, opening, type Sidecar, SNAPSHOT_CHANGED, type ViewHost } from "@srctool/graft-shared";
import { StacksStore } from "./store.ts";
import { mountStacks } from "./view.ts";

export function stacksPage(
  host: ViewHost,
  sidecar: Sidecar,
  root: string,
  open: (uri: string) => void,
): ListPanel<StacksStore> {
  const calls = opening(sidecar, root);
  const store = new StacksStore(calls, root);
  const hooks = { openPull: (number: number) => open(`${root}?pull=${number}`) };
  return new ListPanel(host, root, store, (element, s) => {
    const stop = mountStacks(element, s, hooks);
    // A commit, checkout or rebase anywhere moves what is shown.
    const changed = onHostEvent(host, SNAPSHOT_CHANGED, () => void s.load());
    return () => {
      changed();
      stop();
    };
  });
}
