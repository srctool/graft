// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The issue list's state: the shared hosted list, read with `graft.issues.list`. */

import type { Issue } from "@srctool/graft-protocol";
import { type ListState, ListStore, type Sidecar } from "@srctool/graft-shared";

export type State = ListState<Issue>;

export class IssuesStore extends ListStore<Issue> {
  constructor(sidecar: Sidecar, root: string) {
    super(sidecar, root, "graft.issues.list");
  }
}
