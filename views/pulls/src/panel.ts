// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One project's pull request list. As in the other views a project switch does not destroy a panel: the view keeps
 * one per project it has shown and draws the active one. While it is drawn and the window is visible it reads the
 * list again every minute (the Provider Model's rate for a list); hidden, it reads nothing.
 */

import type { ChangeRequest } from "@srctool/graft-protocol";
import { onHostEvent, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { PullsStore } from "./store.ts";
import { mountPulls } from "./view.ts";

/** `srctool.graft.hostingChanged`: the account signed in or out. */
export const HOSTING_CHANGED = "srctool.graft.hostingChanged";
export const POLL_MS = 60_000;

export class PullsPanel {
  readonly root: string;
  readonly store: PullsStore;
  readonly #host: ViewHost;
  readonly #open: (pull: ChangeRequest) => void;
  #stop: Array<() => void> = [];
  readonly #poll: number;
  #lastRead = 0;

  constructor(host: ViewHost, sidecar: Sidecar, root: string, open: (pull: ChangeRequest) => void, poll = POLL_MS) {
    this.#host = host;
    this.root = root;
    this.#open = open;
    // The repository is read from the project's folder, so the session is opened first.
    this.store = new PullsStore(opening(sidecar, root), root);
    this.#poll = poll;
  }

  get attached(): boolean {
    return this.#stop.length > 0;
  }

  attach(app: HTMLElement): void {
    this.detach();
    this.#stop.push(mountPulls(app, this.store, { open: this.#open }));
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
