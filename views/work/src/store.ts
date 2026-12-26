// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * My Work's state: the four sections and the unread notifications. A notification that turns up after the first
 * read is announced once; what was already there when the view opened is not.
 */

import type { WorkListResult, WorkNotification } from "@srctool/graft-protocol";
import { type Problem, problemOf, type Sidecar } from "@srctool/graft-shared";

/** The reasons worth a desktop notification (My Work and Notifications). */
const ANNOUNCED = new Set(["review_requested", "mention", "team_mention", "ci_activity", "author", "state_change"]);

export interface State {
  phase: "loading" | "ready" | "failed";
  work: WorkListResult | null;
  notifications: WorkNotification[];
  /** Why the inbox could not be read, when the rest could: a fine-grained token may not read it. */
  inboxProblem: Problem | null;
  problem: Problem | null;
}

export class WorkStore {
  readonly #sidecar: Sidecar;
  readonly #root: () => string | null;
  readonly #announce: (notification: WorkNotification) => void;
  readonly #listeners = new Set<(state: State) => void>();
  #seen: Set<string> | null = null;
  #reading = false;
  state: State = { phase: "loading", work: null, notifications: [], inboxProblem: null, problem: null };

  constructor(sidecar: Sidecar, root: () => string | null, announce: (notification: WorkNotification) => void) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#announce = announce;
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.state = { ...this.state, ...patch };
    for (const listener of this.#listeners) listener(this.state);
  }

  #params(): { root?: string } {
    const root = this.#root();
    return root ? { root } : {};
  }

  async refresh(): Promise<void> {
    if (this.#reading) return;
    this.#reading = true;
    try {
      const work = await this.#sidecar.call("graft.work.list", this.#params());
      this.#set({ phase: "ready", work, problem: null });
      await this.#readInbox();
    } catch (error) {
      this.#set({ phase: this.state.work ? "ready" : "failed", problem: problemOf(error) });
    } finally {
      this.#reading = false;
    }
  }

  async #readInbox(): Promise<void> {
    try {
      const { items } = await this.#sidecar.call("graft.work.notifications", this.#params());
      const seen = this.#seen;
      const key = (n: WorkNotification) => `${n.id} ${n.updatedAt}`;
      if (seen) {
        for (const n of items) if (ANNOUNCED.has(n.reason) && !seen.has(key(n))) this.#announce(n);
      }
      this.#seen = new Set(items.map(key));
      this.#set({ notifications: items, inboxProblem: null });
    } catch (error) {
      this.#set({ notifications: [], inboxProblem: problemOf(error) });
    }
  }

  async markRead(id: string): Promise<void> {
    await this.#sidecar.call("graft.work.markRead", { ...this.#params(), id });
    this.#set({ notifications: this.state.notifications.filter((n) => n.id !== id) });
  }
}
