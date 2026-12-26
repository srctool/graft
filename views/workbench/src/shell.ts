// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The main view's pages (S2b). Croft doesn't show a view the layout leaves out, so what Graft opens is a page of this
 * one view. There is one page per project: the graph, or what was opened over it, with "History ›" and `Escape` back.
 *
 * The graph stays laid out behind a page (`visibility`, not `display`), so going back finds its scroll position. A
 * resource of a project that is not on screen is shown over the current one until the user goes back or switches.
 */

import { DiffStore, type FileView } from "@srctool/graft-diff/store";
import { mountDiff } from "@srctool/graft-diff/view";
import { GraphPanel } from "@srctool/graft-graph/panel";
import {
  button,
  el,
  type Mode,
  onHostEvent,
  rootOf,
  type Sidecar,
  STATUS_CHANGED,
  type Target,
  type ViewHost,
} from "@srctool/graft-shared";
import { routeOf } from "./route.ts";

/** A diff that is open over the graph, and where its cursor was when it was last on screen. */
interface Open {
  target: Target;
  cursor: number;
}

export interface SavedState {
  selected?: string | null;
  mode?: Mode;
  views?: Record<string, FileView>;
  /** The projects with a diff open, by root. */
  pages?: Array<[string, Open]>;
}

export class Shell {
  readonly #host: ViewHost;
  readonly #sidecar: Sidecar;
  readonly #diff: DiffStore;
  /** The page over the graph: its breadcrumb and its content. */
  readonly #over: HTMLElement;
  readonly #graphPage = el("div", { class: "graph" });
  readonly #diffPage = el("div", { class: "diff" });
  readonly #empty = el("p", { class: "no-project", text: "No project is open. Open a folder to see its history." });
  /** A panel for every project shown, by root: switching back finds the selection where it was left. */
  readonly #panels = new Map<string, GraphPanel>();
  /** A project with no entry shows its graph. */
  readonly #pages = new Map<string, Open>();
  #root: string | null = null;
  /** The root whose diff is shown over another project's screen. */
  #peek: string | null = null;
  #shown: GraphPanel | null = null;
  #drawn: Open | null = null;
  #restoredSelection: string | null = null;

  constructor(app: HTMLElement, host: ViewHost, sidecar: Sidecar) {
    this.#host = host;
    this.#sidecar = sidecar;
    this.#diff = new DiffStore(sidecar);
    const crumbs = el("nav", { class: "crumbs", attrs: { "aria-label": "Breadcrumb" } }, [
      button("History ›", "History ›", () => this.back()),
    ]);
    this.#over = el("div", { class: "over", attrs: { hidden: "" } }, [crumbs, this.#diffPage]);
    app.replaceChildren(this.#graphPage, this.#over, this.#empty);
    mountDiff(this.#diffPage, this.#diff, {
      // A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
      openExternal: async (url) => {
        await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
      },
    });
    // The file may have changed under the open diff. `graft.statusChanged` only says the *list* of changed files
    // moved, which an edit inside an already changed file doesn't do, so this also listens to the host's `fs.changed`.
    for (const topic of [STATUS_CHANGED, "fs.changed"]) {
      onHostEvent(host, topic, (payload) => {
        if (rootOf(payload) === this.#drawn?.target.root) this.#reloadDiff();
      });
    }
    window.addEventListener("focus", () => this.#reloadDiff());
    // Before the diff's own handler, which takes `Escape` to clear a selection of lines: only then is it not "back".
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Escape" || !this.#drawn || this.#diff.state.selected.size > 0) return;
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        event.preventDefault();
        event.stopPropagation();
        this.back();
      },
      { capture: true },
    );
  }

  /** The active project changed, or was found. */
  show(root: string | null): void {
    if (root === this.#root && (root === null || this.#shown?.attached)) return;
    this.#keepCursor();
    this.#root = root;
    this.#peek = null;
    this.#shown?.detach();
    this.#shown = null;
    if (root) {
      let panel = this.#panels.get(root);
      if (!panel) {
        panel = new GraphPanel(this.#host, this.#sidecar, root);
        this.#panels.set(root, panel);
      }
      panel.attach(this.#graphPage);
      this.#shown = panel;
      if (this.#restoredSelection) {
        const hash = this.#restoredSelection;
        this.#restoredSelection = null;
        void this.#select(panel, hash);
      }
    }
    void this.#render();
  }

  /** Shows the first of `uris` that is a page of this view; false when none is, so the next opener gets it. */
  async open(uris: string[]): Promise<boolean> {
    for (const uri of uris) {
      const route = routeOf(uri);
      if (!route || !("page" in route) || route.page.kind !== "diff") continue;
      this.#keepCursor();
      this.#pages.set(route.root, { target: route.page.target, cursor: 0 });
      this.#peek = route.root === this.#root ? null : route.root;
      await this.#render();
      return true;
    }
    return false;
  }

  /** Back to the graph of the project on screen. */
  back(): void {
    const focused = document.hasFocus();
    if (this.#peek) this.#pages.delete(this.#peek);
    if (this.#root) this.#pages.delete(this.#root);
    this.#peek = null;
    void this.#render();
    if (focused) this.#graphPage.querySelector<HTMLElement>("[role=listbox]")?.focus();
  }

  look(): void {
    this.#shown?.look();
    this.#reloadDiff();
  }

  save(): SavedState {
    this.#keepCursor();
    return {
      selected: this.#shown?.store.selectedRow()?.hash ?? null,
      mode: this.#diff.state.mode,
      views: this.#diff.views,
      pages: [...this.#pages],
    };
  }

  async restore(state: SavedState): Promise<void> {
    if (state.mode) this.#diff.setMode(state.mode);
    this.#diff.restoreViews(state.views);
    // What was opened since the frame loaded is newer than what was saved.
    for (const [root, open] of state.pages ?? []) if (!this.#pages.has(root)) this.#pages.set(root, open);
    if (state.selected) {
      if (this.#shown) await this.#select(this.#shown, state.selected);
      else this.#restoredSelection = state.selected;
    }
    await this.#render();
  }

  /** The first window may not be loaded yet, so this waits for it. */
  async #select(panel: GraphPanel, hash: string): Promise<void> {
    for (let i = 0; i < 50 && panel.store.state.phase === "loading"; i++) await new Promise((r) => setTimeout(r, 20));
    await panel.store.selectHash(hash);
  }

  #keepCursor(): void {
    if (this.#drawn) this.#drawn.cursor = this.#diff.state.cursor;
  }

  #reloadDiff(): void {
    if (this.#drawn && this.#diff.state.phase === "ready") void this.#diff.reload();
  }

  async #render(): Promise<void> {
    const root = this.#peek ?? this.#root;
    const open = (root && this.#pages.get(root)) || null;
    this.#over.hidden = !open;
    this.#graphPage.classList.toggle("behind", open !== null || this.#root === null);
    this.#empty.hidden = open !== null || this.#root !== null;
    if (open === this.#drawn) return;
    this.#drawn = open;
    if (open) await this.#diff.show(open.target, open.cursor);
  }
}
