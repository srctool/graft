// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ProjectContext, ViewHost } from "@srctool/graft-shared";
import { type SavedState, Shell } from "./shell.ts";
import "@srctool/graft-shared/diff.css";
import "@srctool/graft-shared/markdown.css";
import "@srctool/graft-graph/styles.css";
import "@srctool/graft-diff/styles.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const context = new ProjectContext(host);
const shell = new Shell(app, host, hostSidecar(host));

context.subscribe((change) => shell.show(change.project?.root ?? null));
const ready = context.start().then((project) => shell.show(project?.root ?? null));

// Registered at once: a file opened from another sprout may arrive while the active project is still being asked for.
host.handle("openers.handle", async (params) => {
  const { uris } = params as { uris?: string[] };
  await ready;
  return { handled: await shell.open(uris ?? []) };
});
host.handle("lifecycle.shown", () => shell.look());
host.handle("lifecycle.saveState", () => ({ state: shell.save() }));
host.handle("lifecycle.restoreState", async (params) => {
  const { state } = params as { state?: SavedState };
  await ready;
  if (state) await shell.restore(state);
  return null;
});
