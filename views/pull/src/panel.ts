// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The pull request on screen. While it is drawn and the window is visible it is read again every 20 seconds (the
 * Provider Model's rate for an open pull request); hidden, it reads nothing.
 */

import { isMarkdownPath, onHostEvent, opening, type Sidecar, type ViewHost } from "@srctool/graft-shared";
import { PullStore } from "./store.ts";
import { mountPull, type PullHooks } from "./view.ts";

export const HOSTING_CHANGED = "srctool.graft.hostingChanged";
export const POLL_MS = 20_000;

export class PullPanel {
  readonly store: PullStore;
  readonly #host: ViewHost;
  readonly #hooks: PullHooks;
  #stop: Array<() => void> = [];
  #lastRead = 0;

  constructor(host: ViewHost, sidecar: Sidecar, root: string, number: number, hooks: PullHooks) {
    this.#host = host;
    this.#hooks = hooks;
    this.store = new PullStore(opening(sidecar, root), root, number);
  }

  attach(app: HTMLElement): void {
    this.detach();
    this.#stop.push(mountPull(app, this.store, this.#hooks));
    this.#stop.push(onHostEvent(this.#host, HOSTING_CHANGED, () => this.store.accountChanged()));
    const timer = setInterval(() => this.look(), POLL_MS);
    this.#stop.push(() => clearInterval(timer));
    const onFocus = () => this.look(500);
    window.addEventListener("focus", onFocus);
    this.#stop.push(() => window.removeEventListener("focus", onFocus));
    const onKey = (event: KeyboardEvent) => this.#markdownKey(event);
    document.addEventListener("keydown", onKey);
    this.#stop.push(() => document.removeEventListener("keydown", onKey));
    if (this.store.state.phase === "loading") {
      this.#lastRead = Date.now();
      void this.store.load();
    } else this.look(5_000);
  }

  /** Mod+Alt+M: the next way to read a Markdown file. */
  #markdownKey(event: KeyboardEvent): void {
    const store = this.store;
    if (!(event.metaKey || event.ctrlKey) || !event.altKey || event.key.toLowerCase() !== "m") return;
    if (store.state.tab !== "files" || !isMarkdownPath(store.selectedFile?.path ?? "")) return;
    event.preventDefault();
    const next = { diff: "preview", preview: "changes", changes: "diff" } as const;
    void store.setFileView(next[store.state.fileView]);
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
