// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One pull request's state: the detail and its checks, and the commits and files of the tab that was looked at.
 * No DOM here. Every answer carries the generation it was asked in, so one that arrives late is dropped.
 */

import type {
  ChangedFile,
  ChecksResult,
  Commit,
  HostedRepo,
  HostingAccount,
  Paged,
  PullDetailResult,
} from "@srctool/graft-protocol";
import { type Problem, problemOf, type Sidecar } from "@srctool/graft-shared";

export type Tab = "conversation" | "commits" | "checks" | "files";

export interface PageState<T> {
  items: T[];
  next: string | null;
  total: number | null;
  /** `idle` until its tab is looked at. */
  phase: "idle" | "loading" | "ready" | "failed";
  loadingMore: boolean;
  problem: Problem | null;
}

const emptyPage = <T>(): PageState<T> => ({
  items: [],
  next: null,
  total: null,
  phase: "idle",
  loadingMore: false,
  problem: null,
});

export interface State {
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  repo: HostedRepo | null;
  number: number;
  tab: Tab;
  detail: PullDetailResult | null;
  /** Null while they are read and when they could not be (`checksProblem` says why). */
  checks: ChecksResult | null;
  checksProblem: Problem | null;
  commits: PageState<Commit>;
  files: PageState<ChangedFile>;
  refreshing: boolean;
  problem: Problem | null;
  ghAvailable: boolean;
  signingIn: boolean;
  signInProblem: Problem | null;
}

type PageMethod = "graft.pulls.commits" | "graft.pulls.files";
type PageKey = "commits" | "files";

export class PullStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #generation = 0;
  #state: State;

  constructor(sidecar: Sidecar, root: string, number: number) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#state = {
      phase: "loading",
      repo: null,
      number,
      tab: "conversation",
      detail: null,
      checks: null,
      checksProblem: null,
      commits: emptyPage(),
      files: emptyPage(),
      refreshing: false,
      problem: null,
      ghAvailable: false,
      signingIn: false,
      signInProblem: null,
    };
  }

  get state(): State {
    return this.#state;
  }

  get root(): string {
    return this.#root;
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** Account, repository, then the pull request and its checks. */
  async load(): Promise<void> {
    const generation = ++this.#generation;
    this.#set({
      phase: "loading",
      problem: null,
      detail: null,
      checks: null,
      checksProblem: null,
      commits: emptyPage(),
      files: emptyPage(),
      refreshing: false,
    });
    try {
      const account: HostingAccount = await this.#sidecar.call("graft.hosting.account", {});
      if (generation !== this.#generation) return;
      if (!account.signedIn) {
        this.#set({ phase: "signedOut", ghAvailable: account.ghAvailable });
        return;
      }
      const where = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!where.target) {
        this.#set({ phase: "noRemote", repo: null });
        return;
      }
      this.#set({ repo: where.target });
    } catch (error) {
      if (generation === this.#generation) this.#fail(error);
      return;
    }
    await this.#readDetail(generation, false);
  }

  /** The pull request and the open tab again, keeping what is on screen until the new answer is there. */
  async refresh(): Promise<void> {
    const { phase, refreshing } = this.#state;
    if (phase === "loading" || refreshing) return;
    if (phase !== "ready") return void (await this.load());
    const generation = ++this.#generation;
    this.#set({ refreshing: true });
    // The other tabs' lists are read again when they are next looked at.
    const tab = this.#state.tab;
    if (tab !== "commits") this.#set({ commits: emptyPage() });
    if (tab !== "files") this.#set({ files: emptyPage() });
    const read = await this.#readDetail(generation, true);
    if (generation !== this.#generation || !read) return;
    if (tab === "commits") await this.#readPage(generation, "commits", "graft.pulls.commits", true);
    if (tab === "files") await this.#readPage(generation, "files", "graft.pulls.files", true);
    if (generation === this.#generation) this.#set({ refreshing: false });
  }

  /** False when the pull request itself could not be read. */
  async #readDetail(generation: number, keep: boolean): Promise<boolean> {
    const { repo, number } = this.#state;
    if (!repo) return false;
    const params = { repo, number };
    const checks = this.#sidecar.call("graft.pulls.checks", params).then(
      (result) => ({ result, problem: null }),
      (error) => ({ result: null, problem: problemOf(error) }),
    );
    try {
      const detail = await this.#sidecar.call("graft.pulls.get", params);
      if (generation !== this.#generation) return false;
      this.#set({ phase: "ready", detail, problem: null });
    } catch (error) {
      if (generation !== this.#generation) return false;
      if (keep) this.#set({ problem: problemOf(error), refreshing: false });
      else this.#fail(error);
      return false;
    }
    const answer = await checks;
    if (generation !== this.#generation) return false;
    this.#set({ checks: answer.result ?? (keep ? this.#state.checks : null), checksProblem: answer.problem });
    return true;
  }

  async setTab(tab: Tab): Promise<void> {
    this.#set({ tab });
    if (this.#state.phase !== "ready") return;
    const generation = this.#generation;
    if (tab === "commits" && this.#state.commits.phase === "idle") {
      await this.#readPage(generation, "commits", "graft.pulls.commits", false);
    }
    if (tab === "files" && this.#state.files.phase === "idle") {
      await this.#readPage(generation, "files", "graft.pulls.files", false);
    }
  }

  #patchPage(key: PageKey, patch: Partial<PageState<unknown>>): void {
    this.#set({ [key]: { ...this.#state[key], ...patch } } as Partial<State>);
  }

  async #readPage(generation: number, key: PageKey, method: PageMethod, keep: boolean): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    if (!keep) this.#patchPage(key, { phase: "loading", problem: null });
    try {
      const page = (await this.#sidecar.call(method, { repo, number })) as Paged<unknown>;
      if (generation !== this.#generation) return;
      this.#patchPage(key, {
        items: page.items,
        next: page.next,
        total: page.total,
        phase: "ready",
        loadingMore: false,
        problem: null,
      });
    } catch (error) {
      if (generation !== this.#generation) return;
      this.#patchPage(key, { phase: keep ? "ready" : "failed", problem: problemOf(error) });
    }
  }

  /** The next page of the commits or the files, appended. */
  async more(key: PageKey): Promise<void> {
    const { repo, number, phase } = this.#state;
    const page = this.#state[key];
    if (phase !== "ready" || !repo || !page.next || page.loadingMore) return;
    const generation = this.#generation;
    this.#patchPage(key, { loadingMore: true });
    try {
      const method: PageMethod = key === "commits" ? "graft.pulls.commits" : "graft.pulls.files";
      const next = (await this.#sidecar.call(method, { repo, number, after: page.next })) as Paged<unknown>;
      if (generation !== this.#generation) return;
      this.#patchPage(key, {
        items: [...this.#state[key].items, ...next.items],
        next: next.next,
        total: next.total,
        loadingMore: false,
        problem: null,
      });
    } catch (error) {
      if (generation === this.#generation) this.#patchPage(key, { loadingMore: false, problem: problemOf(error) });
    }
  }

  /** Reads a tab's list again after it failed. */
  async retryTab(): Promise<void> {
    const { tab } = this.#state;
    if (tab === "commits") await this.#readPage(this.#generation, "commits", "graft.pulls.commits", false);
    if (tab === "files") await this.#readPage(this.#generation, "files", "graft.pulls.files", false);
  }

  async signIn(token: string): Promise<void> {
    await this.#signingIn({ token });
  }

  async signInWithGh(): Promise<void> {
    await this.#signingIn({ source: "gh" });
  }

  async #signingIn(params: { token: string } | { source: "gh" }): Promise<void> {
    if (this.#state.signingIn) return;
    this.#set({ signingIn: true, signInProblem: null });
    try {
      await this.#sidecar.call("graft.hosting.signIn", params);
    } catch (error) {
      this.#set({ signingIn: false, signInProblem: problemOf(error) });
      return;
    }
    this.#set({ signingIn: false });
    await this.load();
  }

  #fail(error: unknown): void {
    const problem = problemOf(error);
    // A token GitHub refused ends the sign-in: back to the form.
    if (problem.code === "GRAFT-S-HOSTING-SIGNEDOUT") void this.load();
    else this.#set({ phase: "failed", problem, refreshing: false });
  }

  accountChanged(): void {
    void this.load();
  }
}
