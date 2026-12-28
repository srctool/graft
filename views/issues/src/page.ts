// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { button, ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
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
    const boards = button("Project boards", "Open the project boards", () => {
      host.request("openers.open", { uri: `${root}?projects=open`, preferSprout: "srctool.graft" }).catch(() => {});
    });
    const show = () => {
      boards.hidden = store.state.phase !== "ready";
      create.hidden = store.state.phase !== "ready";
    };
    show();
    const stop = store.subscribe(show);
    at.append(create, boards);
    return () => {
      stop();
      create.remove();
      boards.remove();
      dispose();
    };
  });
}
