// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The compare view's state: the two sides picked, what differs, and one file's changes. No DOM here. */

import type { CommitFile, CompareResult } from "@srctool/graft-protocol";
import { isMarkdownPath, type PaneReads, pathRef, RpcFailure, repoReads, type Sidecar } from "@srctool/graft-shared";

export type Tab = "files" | "ahead" | "behind";
/** How a Markdown file is shown: the line diff, the new version rendered, or that with the differences marked. */
export type FileView = "diff" | "preview" | "changes";

export interface Preview {
  path: string;
  text: string;
  /** The version before; null when the file is new or deleted, so there is nothing to mark against. */
  old: string | null;
  note: string | null;
}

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
  view: FileView;
  /** The open file rendered; null while it is read or when `view` is `diff`. */
  preview: Preview | null;
  previewProblem: string | null;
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
    view: "diff",
    preview: null,
    previewProblem: null,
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

  /** Links and images of a rendered file are read from the compare side, as the file is. */
  get reads(): Pick<PaneReads, "read" | "image"> {
    return repoReads(this.#sidecar, () => ({ root: this.#root, side: { commit: this.#state.target } }));
  }

  /** Whether the open file has a rendered form. */
  get previewable(): boolean {
    return this.#state.file !== null && isMarkdownPath(this.#state.file.path);
  }

  show(view: FileView): Promise<void> {
    this.#set({ view });
    return this.#loadPreview();
  }

  async #loadPreview(): Promise<void> {
    const { file, view, base, target, direct, result } = this.#state;
    if (view === "diff" || !file || !this.previewable) return;
    const before = direct ? base : (result?.mergeBase ?? base);
    const read = async (path: string, commit: string): Promise<string | null> => {
      try {
        return (await this.#sidecar.call("graft.file", { root: this.#root, path, side: { commit } })).text;
      } catch (error) {
        if (error instanceof RpcFailure && error.code === "GIT-R-FILE-NOTFOUND") return null;
        throw error;
      }
    };
    const stale = () => this.#state.file !== file || this.#state.target !== target || this.#state.base !== base;
    try {
      const [now, old] = await Promise.all([
        read(file.path, target),
        file.status === "added" ? Promise.resolve(null) : read(file.oldPath ?? file.path, before),
      ]);
      if (stale()) return;
      const note = now === null ? "This file is deleted on this side; the version before is shown." : null;
      const preview = { path: file.path, text: now ?? old ?? "", old: now === null ? null : old, note };
      this.#set({ preview, previewProblem: null });
    } catch (error) {
      if (!stale()) this.#set({ preview: null, previewProblem: message(error) });
    }
  }

  pick(patch: { base?: string; target?: string; direct?: boolean }): Promise<void> {
    this.#set({ ...patch, result: null, file: null, patch: null, preview: null, previewProblem: null });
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
    const again = file.path === this.#state.file?.path;
    this.#set({
      file,
      patch: again ? this.#state.patch : null,
      preview: again ? this.#state.preview : null,
      previewProblem: null,
    });
    const rendered = this.#loadPreview();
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
    await rendered;
  }
}
