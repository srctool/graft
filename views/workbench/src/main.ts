// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import {
  commandUri,
  fileCommandUri,
  hostSidecar,
  onFilter,
  onReveal,
  onShow,
  openSetup,
  ProjectContext,
  setupCommand,
  ViewHost,
} from "@srctool/graft-shared";
import { type SavedState, Shell } from "./shell.ts";
import "@srctool/graft-shared/diff.css";
import "@srctool/graft-shared/markdown.css";
import "@srctool/graft-shared/conversation.css";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "@srctool/graft-shared/setup.css";
import "@srctool/graft-agents/styles.css";
import "@srctool/graft-compare/styles.css";
import "@srctool/graft-history/styles.css";
import "@srctool/graft-bisect/styles.css";
import "@srctool/graft-blame/styles.css";
import "@srctool/graft-projects/styles.css";
import "@srctool/graft-pipelines/styles.css";
import "@srctool/graft-pull/styles.css";
import "@srctool/graft-stacks/styles.css";
import "@srctool/graft-reflog/styles.css";
import "@srctool/graft-repos/styles.css";
import "@srctool/graft-work/styles.css";
import "@srctool/graft-changes/styles.css";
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
onFilter(host, (filter) => shell.filter(filter));
onReveal(host, (reveal) => void shell.reveal(reveal.root, reveal.hash));
onShow(host, (show) => {
  if ("pull" in show) shell.summarize(show.root, show.pull);
  else if (show.root === shell.root) void shell.open([show.uri]);
});
// A command from the palette or the menu opens its page on the project on screen.
host.handle("commands.execute", async (params) => {
  await ready;
  const { id } = params as { id: string };
  const setup = setupCommand(id);
  if (setup) openSetup(setup, { host, sidecar: hostSidecar(host) });
  if (setup || !shell.root) return null;
  const file = await fileCommandUri(host, id, shell.root);
  const uri = file === undefined ? commandUri(id, shell.root) : file;
  if (uri) await shell.open([uri]);
  return null;
});
host.handle("lifecycle.saveState", () => ({ state: shell.save() }));
host.handle("lifecycle.restoreState", async (params) => {
  const { state } = params as { state?: SavedState };
  await ready;
  if (state) await shell.restore(state);
  return null;
});
