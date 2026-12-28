// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, onHostEvent, opening, type Sidecar, SNAPSHOT_CHANGED, type ViewHost } from "@srctool/graft-shared";
import { BisectStore } from "./store.ts";
import { mountBisect } from "./view.ts";

export function bisectPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<BisectStore> {
  const store = new BisectStore(opening(sidecar, root), root);
  const hooks = {
    copy: (text: string) => {
      host.request("clipboard.write", { text }).catch(() => {});
    },
  };
  return new ListPanel(host, root, store, (element, s) => {
    const stop = mountBisect(element, s, hooks);
    // `git bisect run` in a terminal moves on by itself: look again when the page comes back into view.
    const changed = onHostEvent(host, SNAPSHOT_CHANGED, () => void s.load());
    const onFocus = () => void s.load();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      changed();
      stop();
    };
  });
}
