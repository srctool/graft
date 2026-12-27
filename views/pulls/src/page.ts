// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { newPull } from "./create.ts";
import { PullsStore } from "./store.ts";
import { mountPulls } from "./view.ts";

/** One project's pull requests, for this view and for the workbench's page. */
export function pullsPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<PullsStore> {
  // The repository is read from the project's folder, so the session is opened first. A click opens the pull
  // request's page: the host picks Graft's opener for `?pull=<number>` on the project's root.
  const calls = opening(sidecar, root);
  const open = (number: number) => {
    host.request("openers.open", { uri: `${root}?pull=${number}`, preferSprout: "srctool.graft" }).catch(() => {});
  };
  return new ListPanel(host, root, new PullsStore(calls, root), (at, store) => {
    const dispose = mountPulls(at, store, { open: (pull) => open(pull.number) });
    const create = newPull(calls, root, (number) => {
      void store.refresh();
      open(number);
    });
    const show = () => {
      create.hidden = store.state.phase !== "ready";
    };
    show();
    const stop = store.subscribe(show);
    at.append(create);
    return () => {
      stop();
      create.remove();
      dispose();
    };
  });
}
