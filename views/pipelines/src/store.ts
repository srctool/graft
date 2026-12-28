// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The CI page's state: the runs a filter lets through, the one picked, and what is done with it. No DOM here. */

import type {
  HostedRepo,
  Pipeline,
  PipelineActParams,
  PipelineDetail,
  PipelineInput,
  PipelineListParams,
  PipelineState,
  PipelineWorkflow,
} from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface Filter {
  workflow: string;
  branch: string;
  status: string;
  actor: string;
  event: string;
}

/** A workflow being started by hand: its inputs, or `null` when the file says it can't be. */
export interface Starting {
  workflow: PipelineWorkflow;
  ref: string;
  inputs: PipelineInput[] | null;
}

export interface State {
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  repo: HostedRepo | null;
  /** The repository's default branch, where a workflow is started unless told otherwise. */
  branch: string;
  pipelines: Pipeline[];
  workflows: PipelineWorkflow[];
  filter: Filter;
  picked: number | null;
  detail: PipelineDetail | null;
  starting: Starting | null;
  busy: boolean;
  notice: string | null;
  problem: string | null;
}

const message = (error: unknown) =>
  error instanceof RpcFailure
    ? `${error.message} (${error.code})`
    : error instanceof Error
      ? error.message
      : `${error}`;

export const isLive = (state: PipelineState): boolean => state === "queued" || state === "running";

export class PipelinesStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #runs = 0;
  #opens = 0;
  #state: State = {
    phase: "loading",
    repo: null,
    branch: "",
    pipelines: [],
    workflows: [],
    filter: { workflow: "", branch: "", status: "", actor: "", event: "" },
    picked: null,
    detail: null,
    starting: null,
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

  /** Something on screen is still going, so it is worth reading again soon. */
  get live(): boolean {
    const { pipelines, detail } = this.#state;
    return pipelines.some((p) => isLive(p.state)) || (detail !== null && isLive(detail.pipeline.state));
  }

  async load(): Promise<void> {
    const mine = ++this.#runs;
    try {
      const root = this.#root;
      const { signedIn } = await this.#sidecar.call("graft.hosting.account", { root });
      if (mine !== this.#runs) return;
      if (!signedIn) return this.#set({ phase: "signedOut", pipelines: [], detail: null, picked: null });
      const where = await this.#sidecar.call("graft.hosting.repo", { root });
      if (mine !== this.#runs) return;
      if (!where.target) return this.#set({ phase: "noRemote" });
      this.#set({ repo: where.target, branch: where.defaultBranch ?? "" });
      await this.#read(mine);
    } catch (error) {
      this.#failed(mine, error);
    }
  }

  #failed(mine: number, error: unknown): void {
    if (mine !== this.#runs) return;
    this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
  }

  async #read(mine: number): Promise<void> {
    const { repo, filter } = this.#state;
    if (!repo) return;
    const params: PipelineListParams = { repo };
    if (filter.workflow) params.workflow = Number(filter.workflow);
    for (const key of ["branch", "status", "actor", "event"] as const) {
      if (filter[key]) params[key] = filter[key];
    }
    const { pipelines, workflows } = await this.#sidecar.call("graft.pipelines.list", params);
    if (mine !== this.#runs) return;
    this.#set({ phase: "ready", pipelines, workflows, problem: null });
    if (this.#state.picked !== null) await this.#readPicked();
  }

  async refresh(): Promise<void> {
    if (this.#state.phase !== "ready") return this.load();
    const mine = ++this.#runs;
    try {
      await this.#read(mine);
    } catch (error) {
      this.#failed(mine, error);
    }
  }

  accountChanged(): void {
    void this.load();
  }

  filterBy(patch: Partial<Filter>): Promise<void> {
    this.#set({ filter: { ...this.#state.filter, ...patch }, picked: null, detail: null });
    return this.refresh();
  }

  async pick(id: number): Promise<void> {
    this.#set({ picked: id, detail: null, starting: null, notice: null, problem: null });
    await this.#readPicked();
  }

  async #readPicked(): Promise<void> {
    const { repo, picked } = this.#state;
    if (!repo || picked === null) return;
    const mine = ++this.#opens;
    try {
      const detail = await this.#sidecar.call("graft.pipelines.get", { repo, id: picked });
      if (mine === this.#opens && picked === this.#state.picked) this.#set({ detail });
    } catch (error) {
      if (mine === this.#opens) this.#set({ problem: message(error) });
    }
  }

  async #send(run: (repo: HostedRepo) => Promise<unknown>, done: string): Promise<boolean> {
    const { repo, busy } = this.#state;
    if (!repo || busy) return false;
    this.#set({ busy: true, notice: null, problem: null });
    try {
      await run(repo);
      this.#set({ busy: false, notice: done });
    } catch (error) {
      this.#set({ busy: false, problem: message(error) });
      return false;
    }
    await this.refresh();
    return true;
  }

  act(action: PipelineActParams["action"], environment?: number): Promise<boolean> {
    const id = this.#state.picked;
    if (id === null) return Promise.resolve(false);
    return this.#send(
      (repo) =>
        this.#sidecar.call("graft.pipelines.act", {
          repo,
          id,
          action,
          ...(environment === undefined ? {} : { environment }),
        }),
      "Asked. GitHub takes a few seconds to show it.",
    );
  }

  /** The inputs of a workflow, read from its file on `ref`. */
  async start(workflow: PipelineWorkflow, ref: string = this.#state.branch): Promise<void> {
    const { repo } = this.#state;
    if (!repo) return;
    this.#set({ starting: { workflow, ref, inputs: null }, picked: null, detail: null, notice: null, problem: null });
    try {
      const { inputs } = await this.#sidecar.call("graft.pipelines.inputs", { repo, path: workflow.path, ref });
      if (this.#state.starting?.workflow.id !== workflow.id) return;
      this.#set({
        starting: { workflow, ref, inputs },
        problem: inputs === null ? "This workflow can't be started by hand." : null,
      });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
  }

  async dispatch(ref: string, inputs: Record<string, string>): Promise<void> {
    const starting = this.#state.starting;
    if (!starting) return;
    const sent = await this.#send(
      (repo) => this.#sidecar.call("graft.pipelines.dispatch", { repo, workflow: starting.workflow.id, ref, inputs }),
      `Started ${starting.workflow.name}. It shows in the list in a few seconds.`,
    );
    if (sent) this.#set({ starting: null });
  }
}
