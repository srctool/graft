// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Every project's repository. One store for the whole view, whichever project it was opened from, so a fetch or a
 * pull of all of them is still shown after a project switch.
 */

import type { ReposRow } from "@srctool/graft-protocol";
import { type Problem, problemOf, projectOf, type Sidecar, type ViewHost } from "@srctool/graft-shared";

export interface Repo {
  root: string;
  name: string;
  /** `null` until the first answer about it. */
  row: ReposRow | null;
}

export interface ReposViewState {
  phase: "loading" | "ready" | "failed";
  repos: Repo[];
  /** A fetch or pull of all is running. */
  busy: "fetch" | "pull" | null;
  problem: Problem | null;
}

export class ReposStore {
  readonly #host: ViewHost;
  readonly #sidecar: Sidecar;
  readonly #listeners = new Set<(state: ReposViewState) => void>();
  #state: ReposViewState = { phase: "loading", repos: [], busy: null, problem: null };

  constructor(host: ViewHost, sidecar: Sidecar) {
    this.#host = host;
    this.#sidecar = sidecar;
  }

  get state(): ReposViewState {
    return this.#state;
  }

  subscribe(listener: (state: ReposViewState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<ReposViewState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** Croft's open projects, one repository each. */
  async #projects(): Promise<{ root: string; name: string }[]> {
    const { projects } = await this.#host.request<{ projects: unknown[] }>("projects.list");
    const found = await Promise.all(
      projects.map(async (item) => {
        const project = projectOf(item);
        if (!project) return null;
        const answer = await this.#host
          .request<{ roots: string[] }>("projects.roots", { projectId: project.id })
          .catch(() => null);
        const root = answer?.roots[0];
        return root ? { root, name: project.name ?? project.id } : null;
      }),
    );
    return found.filter((repo) => repo !== null);
  }

  load(): Promise<void> {
    return this.refresh();
  }

  /** What each repository looks like now. What the last fetch or pull did stays on its row. */
  async refresh(): Promise<void> {
    if (this.#state.busy) return;
    try {
      const projects = await this.#projects();
      const { repos } = await this.#sidecar.call("graft.repos.overview", { roots: projects.map((p) => p.root) });
      if (this.#state.busy) return;
      const before = new Map(this.#state.repos.map((repo) => [repo.root, repo.row]));
      this.#set({
        phase: "ready",
        problem: null,
        repos: projects.map((project, i) => {
          const now = repos[i] ?? null;
          const last = before.get(project.root);
          const kept = last?.outcome ? { outcome: last.outcome, ...(last.reason ? { reason: last.reason } : {}) } : {};
          const row = now && !now.outcome ? { ...now, ...kept } : now;
          return { ...project, row };
        }),
      });
    } catch (error) {
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: problemOf(error) });
    }
  }

  async all(action: "fetch" | "pull"): Promise<void> {
    if (this.#state.busy || this.#state.phase !== "ready") return;
    const roots = this.#state.repos.map((repo) => repo.root);
    this.#set({ busy: action, problem: null });
    try {
      const { repos } = await this.#sidecar.call(`graft.repos.${action}`, { roots });
      const rows = new Map(repos.map((row) => [row.root, row]));
      this.#set({
        busy: null,
        repos: this.#state.repos.map((repo) => ({ ...repo, row: rows.get(repo.root) ?? repo.row })),
      });
    } catch (error) {
      this.#set({ busy: null, problem: problemOf(error) });
    }
  }

  accountChanged(): void {}
}
