// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The issue on screen. While it is drawn and the window is visible it is read again every minute; hidden, it reads
 * nothing.
 */

import { onHostEvent, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { IssueStore } from "./store.ts";
import { type IssueHooks, mountIssue } from "./view.ts";

export const HOSTING_CHANGED = "srctool.graft.hostingChanged";
export const POLL_MS = 60_000;

export class IssuePanel {
  readonly store: IssueStore;
  readonly #host: ViewHost;
  readonly #hooks: IssueHooks;
  #stop: Array<() => void> = [];
  #lastRead = 0;

  constructor(host: ViewHost, sidecar: Sidecar, root: string, number: number, hooks: IssueHooks) {
    this.#host = host;
    this.#hooks = hooks;
    this.store = new IssueStore(opening(sidecar, root), root, number);
  }

  attach(app: HTMLElement): void {
    this.detach();
    this.#stop.push(mountIssue(app, this.store, this.#hooks));
    this.#stop.push(onHostEvent(this.#host, HOSTING_CHANGED, () => this.store.accountChanged()));
    const timer = setInterval(() => this.look(), POLL_MS);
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

  /** Read again when it is drawn, the window is visible and `minAge` ms have passed since the last read. */
  look(minAge: number = POLL_MS - 1000): void {
    if (this.#stop.length === 0 || document.visibilityState === "hidden") return;
    if (Date.now() - this.#lastRead < minAge) return;
    this.#lastRead = Date.now();
    void this.store.refresh();
  }
}
