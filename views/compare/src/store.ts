// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The compare view's state: the two sides picked, what differs, and one file's changes. No DOM here. */

import type { CommitFile, CompareResult } from "@srctool/graft-protocol";
import { pathRef, type Sidecar } from "@srctool/graft-shared";

export type Tab = "files" | "ahead" | "behind";

export interface State {
  phase: "loading" | "ready" | "failed";
  /** Branch names to pick from; any tag or commit can be typed. */
  refs: string[];
  base: string;
  target: string;
  direct: boolean;
  tab: Tab;
  result: CompareResult | null;
  comparing: boolean;
  /** The file open below the list, and its patch once read. */
  file: CommitFile | null;
  patch: string | null;
  problem: string | null;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export class CompareStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #runs = 0;
  #state: State = {
    phase: "loading",
    refs: [],
    base: "",
    target: "",
    direct: false,
    tab: "files",
    result: null,
    comparing: false,
    file: null,
    patch: null,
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

  /** Reads the branches, and on the first run picks `main` against the current one. */
  async load(): Promise<void> {
    try {
      const { local, remote } = await this.#sidecar.call("graft.branches", { root: this.#root });
      const refs = [...local, ...remote.filter((b) => !b.name.endsWith("/HEAD"))].map((b) => b.name);
      const main = ["main", "master", "origin/main", "origin/master"].find((n) => refs.includes(n));
      const current = local.find((b) => b.current)?.name;
      const base = this.#state.base || main || refs[0] || "";
      const target = this.#state.target || current || refs.find((n) => n !== base) || base;
      this.#set({ phase: "ready", refs, base, target });
      await this.compare();
    } catch (error) {
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
    }
  }

  /** A branch may have moved since: what is on screen is compared again. */
  refresh(): Promise<void> {
    return this.load();
  }

  accountChanged(): void {}

  pick(patch: { base?: string; target?: string; direct?: boolean }): Promise<void> {
    this.#set({ ...patch, result: null, file: null, patch: null });
    return this.compare();
  }

  swap(): Promise<void> {
    return this.pick({ base: this.#state.target, target: this.#state.base });
  }

  tab(tab: Tab): void {
    this.#set({ tab });
  }

  async compare(): Promise<void> {
    const { base, target, direct } = this.#state;
    if (!base || !target) return;
    const mine = ++this.#runs;
    this.#set({ comparing: true, problem: null });
    try {
      const result = await this.#sidecar.call("graft.compare", { root: this.#root, base, target, direct });
      if (mine !== this.#runs) return;
      // The open file stays open while it still differs.
      const file = result.files.find((f) => f.path === this.#state.file?.path) ?? null;
      this.#set({ result, comparing: false, file, ...(file ? {} : { patch: null }) });
      if (file) await this.open(file);
    } catch (error) {
      if (mine !== this.#runs) return;
      this.#set({ result: null, file: null, patch: null, comparing: false, problem: message(error) });
    }
  }

  async open(file: CommitFile): Promise<void> {
    const { base, target, direct } = this.#state;
    this.#set({ file, patch: file.path === this.#state.file?.path ? this.#state.patch : null });
    try {
      const { patch } = await this.#sidecar.call("graft.compare.patch", {
        root: this.#root,
        base,
        target,
        direct,
        file: pathRef(file),
        ...(file.oldPath ? { oldFile: pathRef({ path: file.oldPath, pathB64: file.oldPathB64 }) } : {}),
      });
      if (this.#state.file === file) this.#set({ patch });
    } catch (error) {
      if (this.#state.file === file) this.#set({ problem: message(error) });
    }
  }
}
