// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, ProjectContext, parseListUri, ViewHost } from "@srctool/graft-shared";
import { WorkPanel } from "./page.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");

const context = new ProjectContext(host);
const panel = new WorkPanel(host, hostSidecar(host), () => context.current?.root ?? null);

host.handle("openers.handle", (params) => ({
  handled: ((params as { uris?: string[] }).uris ?? []).some((uri) => parseListUri(uri) === "work"),
}));
host.handle("lifecycle.shown", () => void panel.store.refresh());

void context.start().then(() => panel.attach(app));
