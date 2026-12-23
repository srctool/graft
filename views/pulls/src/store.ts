// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The pull request list's state: the shared hosted list, read with `graft.pulls.list`. */

import type { ChangeRequest } from "@srctool/graft-protocol";
import { type ListState, ListStore, type Sidecar } from "@srctool/graft-shared";

export type State = ListState<ChangeRequest>;

export class PullsStore extends ListStore<ChangeRequest> {
  constructor(sidecar: Sidecar, root: string) {
    super(sidecar, root, "graft.pulls.list");
  }
}
