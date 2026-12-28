// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { ProjectsStore } from "./store.ts";
import { mountProjects } from "./view.ts";

export function projectsPage(
  host: ViewHost,
  sidecar: Sidecar,
  root: string,
  open: (uri: string) => void,
): ListPanel<ProjectsStore> {
  const store = new ProjectsStore(opening(sidecar, root), root);
  return new ListPanel(host, root, store, (element, s) =>
    mountProjects(element, s, { open: (kind, number) => open(`${root}?${kind}=${number}`) }),
  );
}
