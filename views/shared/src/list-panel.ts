// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One project's hosted list on screen. As in the other views a project switch does not destroy a panel: the view
 * keeps one per project it has shown and draws the active one. While it is drawn and the window is visible it reads
 * the list again every minute (the Provider Model's rate for a list); hidden, it reads nothing.
 */

import { onHostEvent } from "./events.ts";
import type { ViewHost } from "./host.ts";
import { ProjectContext } from "./project.ts";
import { type ListName, parseListUri } from "./target.ts";

/** `srctool.graft.hostingChanged`: the account signed in or out. */
export const HOSTING_CHANGED = "srctool.graft.hostingChanged";
export const POLL_MS = 60_000;

export interface ListPanelStore {
  readonly state: { phase: string };
  load(): Promise<void>;
  refresh(): Promise<void>;
  accountChanged(): void;
}

export class ListPanel<S extends ListPanelStore> {
  readonly root: string;
  readonly store: S;
  readonly #host: ViewHost;
  readonly #mount: (app: HTMLElement, store: S) => () => void;
  #stop: Array<() => void> = [];
  readonly #poll: number;
  #lastRead = 0;

  constructor(
    host: ViewHost,
    root: string,
    store: S,
    mount: (app: HTMLElement, store: S) => () => void,
    poll = POLL_MS,
  ) {
    this.#host = host;
    this.root = root;
    this.store = store;
    this.#mount = mount;
    this.#poll = poll;
  }

  get attached(): boolean {
    return this.#stop.length > 0;
  }

  attach(app: HTMLElement): void {
    this.detach();
    this.#stop.push(this.#mount(app, this.store));
    this.#stop.push(onHostEvent(this.#host, HOSTING_CHANGED, () => this.store.accountChanged()));
    const timer = setInterval(() => this.look(), this.#poll);
    this.#stop.push(() => clearInterval(timer));
    const onFocus = () => this.look(500);
    window.addEventListener("focus", onFocus);
    this.#stop.push(() => window.removeEventListener("focus", onFocus));
    if (this.store.state.phase === "loading") {
      this.#lastRead = Date.now();
      void this.store.load();
    } else this.look(5_000);
  }

  detach(): void {
    for (const stop of this.#stop.splice(0).reverse()) stop();
  }

  /** The list read again when it is drawn, the window is visible and `minAge` ms have passed since the last read. */
  look(minAge: number = this.#poll - 1000): void {
    if (!this.attached || document.visibilityState === "hidden") return;
    if (Date.now() - this.#lastRead < minAge) return;
    this.#lastRead = Date.now();
    void this.store.refresh();
  }
}

/**
 * Runs a list view: one panel per project, the active one drawn. `what` finishes "Open a folder to see its …";
 * `list` is what the view's opener is asked for.
 */
export async function startListView<S extends ListPanelStore>(
  host: ViewHost,
  app: HTMLElement,
  what: string,
  list: ListName,
  make: (root: string) => ListPanel<S>,
): Promise<void> {
  // The view shows the active project whatever the URI's root, so there is only the list to check.
  host.handle("openers.handle", (params) => ({
    handled: ((params as { uris?: string[] }).uris ?? []).some((uri) => parseListUri(uri) === list),
  }));
  const context = new ProjectContext(host);
  const panels = new Map<string, ListPanel<S>>();
  let shown: ListPanel<S> | null = null;
  const show = (project: { root: string } | null) => {
    if (project && shown?.root === project.root && shown.attached) return;
    shown?.detach();
    shown = null;
    if (!project) {
      app.textContent = `No project is open. Open a folder to see its ${what}.`;
      return;
    }
    let panel = panels.get(project.root);
    if (!panel) {
      panel = make(project.root);
      panels.set(project.root, panel);
    }
    panel.attach(app);
    shown = panel;
  };
  context.subscribe((change) => show(change.project));
  show(await context.start());
  host.handle("lifecycle.shown", () => shown?.look(500));
}
