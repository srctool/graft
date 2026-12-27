// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { newIssue } from "./create.ts";
import { IssuesStore } from "./store.ts";
import { mountIssues } from "./view.ts";

/** One project's issues, for this view and for the workbench's page. */
export function issuesPage(host: ViewHost, sidecar: Sidecar, root: string): ListPanel<IssuesStore> {
  const calls = opening(sidecar, root);
  const open = (number: number) => {
    host.request("openers.open", { uri: `${root}?issue=${number}`, preferSprout: "srctool.graft" }).catch(() => {});
  };
  return new ListPanel(host, root, new IssuesStore(calls, root), (at, store) => {
    const dispose = mountIssues(at, store, { open: (issue) => open(issue.number) });
    const create = newIssue(calls, root, (number) => {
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
