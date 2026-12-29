// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { blameUri, type FileTarget, ListPanel, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { BlameStore } from "./store.ts";
import { mountBlame } from "./view.ts";

export interface Opens {
  open(uri: string): void;
  reveal(hash: string): void;
}

export function blamePage(host: ViewHost, sidecar: Sidecar, target: FileTarget, opens: Opens): ListPanel<BlameStore> {
  const store = new BlameStore(opening(sidecar, target.root), target);
  const mount = (element: HTMLElement, s: BlameStore) =>
    mountBlame(element, s, {
      reveal: opens.reveal,
      before: (rev, path, pathB64) => opens.open(blameUri(target.root, { path, pathB64 }, rev)),
    });
  return new ListPanel(host, target.root, store, mount);
}
