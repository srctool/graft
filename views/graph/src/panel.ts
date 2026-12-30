// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One project's history: the graph store and the drawing of it.
 *
 * As in the changes view, a project switch does not destroy a panel: the view keeps one per project it has shown and
 * draws the active one, so the selection and the windows already read are there when the user switches back. A panel
 * that is not drawn listens to nothing; coming back looks again.
 */

import { onHostEvent, opening, rootOf, type Sidecar, SNAPSHOT_CHANGED, type ViewHost } from "@srctool/graft-shared";
import { commitActions } from "./actions.ts";
import { GraphStore } from "./store.ts";
import { branchesOf } from "./toolbar.ts";
import { type GraphHooks, mountGraph } from "./view.ts";

export { columnSizes, type Sizes } from "./geometry.ts";

export class GraphPanel {
  readonly root: string;
  readonly store: GraphStore;
  readonly #host: ViewHost;
  readonly #branches: ReturnType<typeof branchesOf>;
  readonly #actions: ReturnType<typeof commitActions>;
  #stop: Array<() => void> = [];
  #pageRows = 20;

  constructor(host: ViewHost, sidecar: Sidecar, root: string) {
    this.#host = host;
    this.root = root;
    const open = opening(sidecar, root);
    this.#actions = commitActions(open, root, () => {
      const uri = `${root}?bisect=open`;
      void host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    });
    this.#branches = branchesOf(open, root);
    this.store = new GraphStore(open, root, { detailsDelay: 60, page: () => this.#pageRows });
  }

  get attached(): boolean {
    return this.#stop.length > 0;
  }

  /** Draws the panel into `app` and starts listening. Drawing it again first puts it away. */
  attach(app: HTMLElement, hooks?: GraphHooks): void {
    this.detach();
    const openList = (list: "reflog" | "compare") => () => {
      const uri = `${this.root}?${list}=open`;
      void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
    };
    const mounted = mountGraph(
      app,
      this.store,
      this.#branches,
      openList("reflog"),
      openList("compare"),
      this.#actions,
      hooks,
    );
    this.#pageRows = mounted.page();
    this.#stop.push(mounted.dispose);
    // A commit, checkout or fetch moves HEAD or a ref: read the history again. The selection stays on its commit.
    // Events of another project's root are not ours.
    this.#stop.push(
      onHostEvent(this.#host, SNAPSHOT_CHANGED, (payload) => {
        if (rootOf(payload) !== this.root) return;
        void this.store.load();
        void this.store.readRewrites();
      }),
    );
    // A host that doesn't deliver events still gets a fresh history when the window gets focus: only when a ref moved,
    // since the view takes focus on every click.
    const onFocus = () => this.look();
    window.addEventListener("focus", onFocus);
    this.#stop.push(() => window.removeEventListener("focus", onFocus));
    // First time: reads the history. Coming back: it heard nothing while it was away, so it looks again.
    if (this.store.state.phase === "loading") void this.store.load();
    else void this.store.refreshIfStale();
    void this.store.readRewrites();
    void this.store.readPulls();
    this.#stop.push(onHostEvent(this.#host, "srctool.graft.hostingChanged", () => void this.store.readPulls()));
  }

  detach(): void {
    for (const stop of this.#stop.splice(0).reverse()) stop();
  }

  /** The history looked at again, only when a ref moved. */
  look(): void {
    if (this.attached) void this.store.refreshIfStale();
  }
}
