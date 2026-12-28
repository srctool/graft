// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { hostSidecar, startListView, ViewHost } from "@srctool/graft-shared";
import { issuesPage } from "./page.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");
const sidecar = hostSidecar(host);

void startListView(host, app, "issues", "issues", (root) => issuesPage(host, sidecar, root));
