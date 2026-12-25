// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The local history view's state: the snapshots, the one picked, and restoring from it. No DOM here. */

import type { HistoryEntry, HistoryFile } from "@srctool/graft-protocol";
import { type PaneReads, pathRef, repoReads, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "ready" | "failed";
  entries: HistoryEntry[];
  /** The snapshot picked, and what differs from it; `files` is null while it is read. */
  selected: string | null;
  files: HistoryFile[] | null;
  /** A Markdown file of the snapshot, rendered. */
  preview: { path: string; text: string } | null;
  busy: boolean;
  problem: string | null;
  notice: string | null;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export class HistoryStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #state: State = {
    phase: "loading",
    entries: [],
    selected: null,
    files: null,
    preview: null,
    busy: false,
    problem: null,
    notice: null,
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
    try {
      const { entries } = await this.#sidecar.call("graft.history.list", { root: this.#root });
      const kept = entries.some((e) => e.id === this.#state.selected);
      this.#set({
        phase: "ready",
        entries,
        ...(kept ? {} : { selected: null, files: null, preview: null }),
      });
    } catch (error) {
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
    }
  }

  async refresh(): Promise<void> {
    await this.load();
    if (this.#state.selected) await this.select(this.#state.selected);
  }

  /** Nothing here depends on the hosting account. */
  accountChanged(): void {}

  async select(id: string): Promise<void> {
    const again = id === this.#state.selected;
    this.#set({ selected: id, files: again ? this.#state.files : null, preview: again ? this.#state.preview : null });
    try {
      const { files } = await this.#sidecar.call("graft.history.files", { root: this.#root, id });
      // A later pick may already be on screen.
      if (this.#state.selected === id) this.#set({ files });
    } catch (error) {
      if (this.#state.selected === id) this.#set({ problem: message(error) });
    }
  }

  /** Links and images of a rendered file are read from the picked snapshot. */
  get reads(): Pick<PaneReads, "read" | "image"> {
    return repoReads(this.#sidecar, () => ({ root: this.#root, side: { commit: this.#state.selected ?? "" } }));
  }

  /** The file as the snapshot has it; `null` closes the preview. */
  async preview(file: HistoryFile | null): Promise<void> {
    const id = this.#state.selected;
    if (!file || !id) return this.#set({ preview: null });
    this.#set({ problem: null });
    try {
      const { text } = await this.#sidecar.call("graft.file", {
        root: this.#root,
        ...pathRef(file),
        side: { commit: id },
      });
      if (this.#state.selected === id) this.#set({ preview: { path: file.path, text } });
    } catch (error) {
      if (this.#state.selected === id) this.#set({ preview: null, problem: message(error) });
    }
  }

  snapshot(label: string): Promise<void> {
    const name = label.trim();
    return this.#act(async () => {
      const { entry } = await this.#sidecar.call("graft.history.snapshot", {
        root: this.#root,
        ...(name ? { label: name } : {}),
      });
      return entry ? "Snapshot taken." : "Nothing has changed since the last snapshot.";
    });
  }

  /** Puts one file back, or with no file the whole working tree. The sidecar takes a snapshot first. */
  restore(file: HistoryFile | null): Promise<void> {
    const id = this.#state.selected;
    if (!id) return Promise.resolve();
    return this.#act(async () => {
      await this.#sidecar.call("graft.history.restore", {
        root: this.#root,
        id,
        files: file ? [pathRef(file)] : [],
      });
      return file ? `Restored ${file.path}.` : "Restored the snapshot.";
    });
  }

  async #act(job: () => Promise<string>): Promise<void> {
    if (this.#state.busy) return;
    this.#set({ busy: true, problem: null, notice: null });
    try {
      this.#set({ notice: await job() });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
    await this.refresh();
    this.#set({ busy: false });
  }
}
