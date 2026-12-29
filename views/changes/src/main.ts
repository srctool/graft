// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import {
  commandUri,
  el,
  fileCommandUri,
  hostSidecar,
  openSetup,
  ProjectContext,
  parseReviewUri,
  setupButtons,
  setupCommand,
  ViewHost,
} from "@srctool/graft-shared";
import { ProjectPanel } from "./panel.ts";
import "@srctool/graft-shared/setup.css";
import "./styles.css";

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("the page has no #app");
/** Croft sends a companion no events (srctool/croft#277), so while it is shown it asks. */
const companion = app.dataset.companion !== undefined;
const COMPANION_POLL_MS = 4000;
const sidecar = hostSidecar(host);
const context = new ProjectContext(host);

/** A panel for every project this view has shown, by root: switching back finds the commit box as it was left. */
const panels = new Map<string, ProjectPanel>();
let shown: ProjectPanel | null = null;
/** The list cursor the host gave back (`lifecycle.restoreState`), for the first panel drawn. */
let restoredCursor: string | null = null;

function show(project: { root: string } | null): void {
  // The same project again (the answer to `start` after the event that already showed it): nothing to redraw.
  if (project && shown?.root === project.root && shown.attached) return;
  shown?.detach();
  shown = null;
  if (!app) return;
  if (!project) {
    app.replaceChildren(
      el("p", { class: "empty", text: "No project is open. Open a folder to see its changes." }),
      setupButtons({ host, sidecar }),
    );
    return;
  }
  // The status item and the dock badge speak for the active project: whichever the user selects. The sidecar can't ask
  // the host which project is active, so the view tells it. A failure leaves the old project's item.
  void sidecar.call("graft.activate", { root: project.root }).catch(() => {});
  let panel = panels.get(project.root);
  if (!panel) {
    panel = new ProjectPanel(host, sidecar, project.root, companion);
    panels.set(project.root, panel);
    if (restoredCursor) {
      panel.store.setCursor(restoredCursor);
      restoredCursor = null;
    }
  }
  panel.attach(app);
  shown = panel;
}

// The workbench answers commands; beside another sprout it may not be open, so the companion answers too.
if (companion) {
  host.handle("commands.execute", async (params) => {
    const { id } = params as { id: string };
    const setup = setupCommand(id);
    if (setup) openSetup(setup, { host, sidecar });
    if (setup || !shown) return null;
    const file = await fileCommandUri(host, id, shown.root);
    const uri = file === undefined ? commandUri(id, shown.root) : file;
    if (uri) void host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    return null;
  });
}

async function start(): Promise<void> {
  context.subscribe((change) => show(change.project));
  show(await context.start());

  // Farmhand's "Review in Graft": the host hands over one URI with the chat's files. The list narrows to them and the
  // first one's diff opens. A URI that is not a review of the project on screen is not ours: the host tries the next
  // opener.
  host.handle("openers.handle", async (params) => {
    const { uris } = params as { uris?: string[] };
    const review = (uris ?? []).map(parseReviewUri).find((r) => r !== null);
    const panel = shown;
    if (!review || !panel || review.root !== panel.root) return { handled: false };
    const first = await panel.store.review(review.paths);
    if (first) panel.openDiff(first);
    return { handled: true };
  });
  let visible = true;
  host.handle("lifecycle.shown", () => {
    visible = true;
    shown?.look();
  });
  host.handle("lifecycle.hidden", () => {
    visible = false;
    return null;
  });
  if (companion) {
    setInterval(() => {
      if (!visible || document.visibilityState === "hidden") return;
      // A switch of project shows through `context.subscribe`; the same project is looked at again.
      void context.refresh().then(() => {
        if (shown && !shown.toolbar.state.popup && !shown.toolbar.state.busy) shown.look();
      });
    }, COMPANION_POLL_MS);
  }
  host.handle("lifecycle.saveState", () => ({ state: { cursor: shown?.store.state.cursor ?? null } }));
  host.handle("lifecycle.restoreState", (params) => {
    const state = (params as { state?: { cursor?: string | null } }).state;
    if (!state?.cursor) return null;
    if (shown) shown.store.setCursor(state.cursor);
    else restoredCursor = state.cursor;
    return null;
  });
}

void start();
