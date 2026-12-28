// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The state of a hosted list (pull requests, issues): which repository, which page of which list, and why there is
 * nothing to show when there is not. No DOM here. Every answer carries the generation it was asked in, so one that
 * arrives after the user changed the list (or the project) is dropped.
 */

import type { HostedRepo, HostingAccount, ListParams, Paged, RateLimit } from "@srctool/graft-protocol";
import { type Problem, problemOf } from "./hosting.ts";
import type { Sidecar } from "./sidecar.ts";

export type Listing = "open" | "closed";
export type Scope = "all" | "author" | "reviewRequested" | "assigned";

type ListMethod = "graft.pulls.list" | "graft.issues.list";

export interface ListState<T> {
  /** `loading` first; `signedOut` and `noRemote` say why there is no list; `failed` has a `problem`. */
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  /** The repository whose list this is (a fork's parent). */
  repo: HostedRepo | null;
  listing: Listing;
  scope: Scope;
  items: T[];
  next: string | null;
  total: number | null;
  /** A page after the first is being read. */
  loadingMore: boolean;
  /** The list is being read again; the old one stays until the new one comes. */
  refreshing: boolean;
  /** Why the last read failed: with `phase: "failed"` it is all there is; with `ready` the list is out of date. */
  problem: Problem | null;
  ghAvailable: boolean;
  signingIn: boolean;
  /** Why a sign-in did not work. */
  signInProblem: Problem | null;
  rateLimit: RateLimit;
  /** Bumps on every change, so a view knows to draw again. */
  version: number;
}

export class ListStore<T> {
  readonly #method: ListMethod;
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: ListState<T>) => void>();
  #generation = 0;
  /** The refresh under way, or the last one. */
  #reading: Promise<void> = Promise.resolve();
  #state: ListState<T> = {
    phase: "loading",
    repo: null,
    listing: "open",
    scope: "all",
    items: [],
    next: null,
    total: null,
    loadingMore: false,
    refreshing: false,
    problem: null,
    ghAvailable: false,
    signingIn: false,
    signInProblem: null,
    rateLimit: null,
    version: 0,
  };

  constructor(sidecar: Sidecar, root: string, method: ListMethod) {
    this.#method = method;
    this.#sidecar = sidecar;
    this.#root = root;
  }

  get state(): ListState<T> {
    return this.#state;
  }

  subscribe(listener: (state: ListState<T>) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<ListState<T>>): void {
    this.#state = { ...this.#state, ...patch, version: this.#state.version + 1 };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** Account, repository, then the first page. The whole way again after a sign-in or a project change. */
  async load(): Promise<void> {
    const generation = ++this.#generation;
    this.#set({ phase: "loading", problem: null, items: [], next: null, total: null, loadingMore: false });
    let account: HostingAccount;
    try {
      account = await this.#sidecar.call("graft.hosting.account", { root: this.#root });
    } catch (error) {
      if (generation === this.#generation) this.#set({ phase: "failed", problem: problemOf(error) });
      return;
    }
    if (generation !== this.#generation) return;
    if (!account.signedIn) {
      this.#set({ phase: "signedOut", ghAvailable: account.ghAvailable });
      return;
    }
    try {
      const where = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!where.target) {
        this.#set({ phase: "noRemote", repo: null, rateLimit: where.rateLimit });
        return;
      }
      this.#set({ repo: where.target, rateLimit: where.rateLimit });
    } catch (error) {
      if (generation === this.#generation) this.#fail(error);
      return;
    }
    await this.#readFirst(generation, false);
  }

  /** The first page again, without blanking the list: the one on screen stays until the new one is there. */
  async refresh(): Promise<void> {
    const { phase, repo } = this.#state;
    // Not over a page being added: the first page read again would throw the added one away.
    if (phase === "loading" || this.#state.refreshing || this.#state.loadingMore) return;
    if (phase === "signedOut") {
      // A look that finds the user still signed out leaves the form, and what is typed in it, alone.
      const account = await this.#sidecar.call("graft.hosting.account", { root: this.#root }).catch(() => null);
      if (account?.signedIn && this.#state.phase === "signedOut") await this.load();
      return;
    }
    if (phase !== "ready" || !repo) return void (await this.load());
    const generation = ++this.#generation;
    this.#set({ refreshing: true });
    this.#reading = this.#readFirst(generation, true);
    await this.#reading;
  }

  async #readFirst(generation: number, keep: boolean): Promise<void> {
    const { repo, listing, scope } = this.#state;
    if (!repo) return;
    try {
      const page = await this.#list({
        repo,
        listing,
        ...(scope === "all" ? {} : { filter: scope }),
      });
      if (generation !== this.#generation) return;
      this.#set({
        phase: "ready",
        items: page.items,
        next: page.next,
        total: page.total,
        problem: null,
        refreshing: false,
        loadingMore: false,
        rateLimit: page.rateLimit,
      });
    } catch (error) {
      if (generation !== this.#generation) return;
      if (keep) this.#set({ refreshing: false, problem: problemOf(error) });
      else this.#fail(error);
    }
  }

  #list(params: ListParams): Promise<Paged<T>> {
    return this.#sidecar.call(this.#method, params) as Promise<Paged<unknown>> as Promise<Paged<T>>;
  }

  /** The next page, appended. */
  async more(): Promise<void> {
    const { repo, listing, scope, loadingMore, phase } = this.#state;
    if (phase !== "ready" || !repo || !this.#state.next || loadingMore) return;
    this.#set({ loadingMore: true });
    // A refresh already under way ends first, and the next page follows what it read.
    await this.#reading;
    const next = this.#state.next;
    if (!next || this.#state.listing !== listing || this.#state.scope !== scope) {
      this.#set({ loadingMore: false });
      return;
    }
    const generation = this.#generation;
    this.#set({ loadingMore: true });
    try {
      const page = await this.#list({
        repo,
        listing,
        after: next,
        ...(scope === "all" ? {} : { filter: scope }),
      });
      if (generation !== this.#generation) return;
      this.#set({
        items: [...this.#state.items, ...page.items],
        next: page.next,
        total: page.total,
        loadingMore: false,
        problem: null,
        rateLimit: page.rateLimit,
      });
    } catch (error) {
      if (generation === this.#generation) this.#set({ loadingMore: false, problem: problemOf(error) });
    }
  }

  async setListing(listing: Listing): Promise<void> {
    if (listing === this.#state.listing && this.#state.phase !== "failed") return;
    this.#state = { ...this.#state, listing };
    await this.#again();
  }

  async setScope(scope: Scope): Promise<void> {
    if (scope === this.#state.scope && this.#state.phase !== "failed") return;
    this.#state = { ...this.#state, scope };
    await this.#again();
  }

  async #again(): Promise<void> {
    if (!this.#state.repo) return void (await this.load());
    const generation = ++this.#generation;
    this.#set({ phase: "loading", items: [], next: null, total: null, problem: null, loadingMore: false });
    await this.#readFirst(generation, false);
  }

  /** A personal access token, typed once. The token lives in this call and nowhere in the state. */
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
      await this.#sidecar.call("graft.hosting.signIn", { ...params, root: this.#root });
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

  /** The account changed elsewhere (the `hostingChanged` event): read everything again. */
  accountChanged(): void {
    void this.load();
  }
}
