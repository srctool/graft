// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The stacks page's state: the stacks git config holds, and each branch's pull request and checks. No DOM here. */

import type { BranchPull, HostedRepo, PipelineState, StackList } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "ready";
  list: StackList | null;
  /** Null without a GitHub remote or a sign-in: the stacks still work, without pull requests. */
  repo: HostedRepo | null;
  pulls: Record<string, BranchPull>;
  /** The check rollup of branch tips, by commit. */
  checks: Record<string, PipelineState>;
  busy: boolean;
  notice: string | null;
  problem: string | null;
}

type Method = "restack" | "sync" | "push" | "remove";

const message = (error: unknown) =>
  error instanceof RpcFailure
    ? `${error.message} (${error.code})`
    : error instanceof Error
      ? error.message
      : `${error}`;

export class StacksStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #loads = 0;
  #state: State = {
    phase: "loading",
    list: null,
    repo: null,
    pulls: {},
    checks: {},
    busy: false,
    notice: null,
    problem: null,
  };

  constructor(sidecar: Sidecar, root: string) {
    this.#sidecar = sidecar;
    this.#root = root;
  }

  get state(): State {
    return this.#state;
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  async load(): Promise<void> {
    const mine = ++this.#loads;
    try {
      const list = await this.#sidecar.call("graft.stack.list", { root: this.#root });
      if (mine !== this.#loads) return;
      this.#set({ phase: "ready", list, problem: null });
      await this.#hosted(mine);
    } catch (error) {
      if (mine === this.#loads) this.#set({ phase: "ready", problem: message(error) });
    }
  }

  refresh(): Promise<void> {
    return this.#state.busy ? Promise.resolve() : this.load();
  }

  accountChanged(): void {
    void this.load();
  }

  /** Pull requests and checks are extras: signed out or offline, the stacks are shown without them. */
  async #hosted(mine: number): Promise<void> {
    const stacks = this.#state.list?.stacks ?? [];
    if (stacks.length === 0) return;
    try {
      const root = this.#root;
      const account = await this.#sidecar.call("graft.hosting.account", { root });
      if (!account.signedIn) return;
      const { target } = await this.#sidecar.call("graft.hosting.repo", { root });
      if (!target || mine !== this.#loads) return;
      this.#set({ repo: target });
      let pulls: Record<string, BranchPull> = {};
      for (const stack of stacks) {
        const branch = stack.branches[0]?.name;
        if (!branch) continue;
        const found = await this.#sidecar.call("graft.stack.pulls", { root, branch, repo: target });
        pulls = { ...pulls, ...found.pulls };
      }
      const { commits } = await this.#sidecar.call("graft.pipelines.states", { repo: target });
      if (mine === this.#loads) this.#set({ pulls, checks: commits });
    } catch (error) {
      if (mine === this.#loads) this.#set({ problem: message(error) });
    }
  }

  async #send(run: () => Promise<string>): Promise<void> {
    if (this.#state.busy) return;
    this.#set({ busy: true, notice: null, problem: null });
    try {
      const notice = await run();
      await this.load();
      this.#set({ busy: false, notice });
    } catch (error) {
      await this.load();
      this.#set({ busy: false, problem: message(error) });
    }
  }

  act(method: Method, branch: string): Promise<void> {
    return this.#send(async () => {
      const done = await this.#sidecar.call(`graft.stack.${method}`, { root: this.#root, branch });
      return done.note;
    });
  }

  create(name: string): Promise<void> {
    return this.#send(async () => (await this.#sidecar.call("graft.stack.new", { root: this.#root, name })).note);
  }

  setParent(branch: string, parent: string | null): Promise<void> {
    return this.#send(async () => {
      const done = await this.#sidecar.call("graft.stack.parent", { root: this.#root, branch, parent });
      return done.note;
    });
  }

  submit(branch: string): Promise<void> {
    const { repo } = this.#state;
    if (!repo) return Promise.resolve();
    return this.#send(async () => {
      const done = await this.#sidecar.call("graft.stack.submit", { root: this.#root, branch, repo });
      return done.note;
    });
  }
}
