// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The changes view's state and the actions on it. No DOM here, so it is tested with a fake sidecar. */

import { ERRORS } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { childRoot, fileRef, flatten, type Group, groupsOf, type Row, successor } from "./model.ts";

export type Phase = "loading" | "ready" | "notRepo" | "failed";

/** What went wrong, shaped for the screen: the message, its code, and git's own output behind **Show output**. */
export interface Problem {
  message: string;
  code: string;
  detail: string | null;
}

export interface State {
  phase: Phase;
  groups: Group[];
  rows: Row[];
  /** The key of the row the keyboard acts on. */
  cursor: string | null;
  /** An operation is running: the controls that would start another are disabled. */
  busy: boolean;
  /** Why the list could not be loaded (phase `failed`). */
  failure: Problem | null;
  /** Why an action failed; the list stays as it was. */
  actionError: Problem | null;
  /** A short sentence for the screen reader and the status line. */
  notice: string | null;
  /** Set while the list is narrowed to the files of a review (S1-17): how many were asked for and how many are shown. */
  review: { asked: number; shown: number } | null;
}

export function problemOf(error: unknown): Problem {
  if (error instanceof RpcFailure) {
    const detail = error.data?.detail;
    return {
      message: error.message,
      code: error.code,
      detail: detail === undefined ? null : typeof detail === "string" ? detail : JSON.stringify(detail, null, 2),
    };
  }
  return {
    message: error instanceof Error ? error.message : String(error),
    code: "GRAFT-V-CHANGES-UNKNOWN",
    detail: null,
  };
}

export class ChangesStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #opened = new Set<string>();
  readonly #listeners = new Set<(state: State) => void>();
  #queue: Promise<unknown> = Promise.resolve();
  /** The last status as text: a reload that finds the same list leaves the rows alone, so the screen doesn't redraw. */
  #seen = "";
  #pending = 0;
  #state: State = {
    phase: "loading",
    groups: [],
    rows: [],
    cursor: null,
    busy: false,
    failure: null,
    actionError: null,
    notice: null,
    review: null,
  };
  /** The project-relative paths a review narrows the list to. */
  #review: Set<string> | null = null;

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

  /**
   * Runs one operation after the ones before it, so a held key stages files in the order of the presses. Only a
   * change to the repository marks the view busy: a background reload (the window gaining focus) must not disable
   * the button the user is pressing.
   */
  #enqueue<T>(job: () => Promise<T>, writes = true): Promise<T> {
    if (writes) {
      this.#pending += 1;
      this.#set({ busy: true });
    }
    const run = this.#queue.then(job, job);
    this.#queue = run
      .catch(() => {})
      .finally(() => {
        if (!writes) return;
        this.#pending -= 1;
        if (this.#pending === 0) this.#set({ busy: false });
      });
    return run;
  }

  async #ensureOpen(root: string): Promise<boolean> {
    if (this.#opened.has(root)) return true;
    const result = await this.#sidecar.call("graft.open", { root });
    if (result.isRepo) this.#opened.add(root);
    return result.isRepo;
  }

  /** Reads the status again. The first call shows the loading state; later ones keep the list on screen. */
  load(prefer?: string | null): Promise<void> {
    return this.#enqueue(() => this.#load(prefer ?? null), false);
  }

  async #load(prefer: string | null): Promise<void> {
    const first = this.#state.phase === "loading" || this.#state.phase === "failed";
    if (first) this.#set({ phase: "loading", failure: null });
    try {
      if (!(await this.#ensureOpen(this.#root))) {
        this.#set({ phase: "notRepo", groups: [], rows: [], cursor: null });
        return;
      }
      const status = await this.#sidecar.call("graft.status", { root: this.#root, includeSubmodules: true });
      const text = JSON.stringify(status.groups);
      const same = text === this.#seen && this.#state.phase === "ready";
      this.#seen = text;
      const groups = same ? this.#state.groups : this.#narrow(groupsOf(status));
      const rows = same ? this.#state.rows : flatten(groups);
      const wanted = prefer ?? this.#state.cursor;
      const cursor = rows.some((r) => r.key === wanted) ? wanted : (rows[0]?.key ?? null);
      this.#set({ phase: "ready", groups, rows, cursor, failure: null, review: this.#reviewState(rows) });
    } catch (error) {
      if (this.#state.phase === "ready") this.#set({ actionError: problemOf(error) });
      else this.#set({ phase: "failed", failure: problemOf(error) });
    }
  }

  /** The rows of the files in the review only, or all of them when there is none. */
  #narrow(groups: Group[]): Group[] {
    const wanted = this.#review;
    if (!wanted) return groups;
    const keep = (g: Group) => (r: Row) => wanted.has(g.root === "" ? r.file.path : `${g.root}/${r.file.path}`);
    return groups
      .map((g) => ({ ...g, staged: g.staged.filter(keep(g)), unstaged: g.unstaged.filter(keep(g)) }))
      .filter((g) => g.staged.length + g.unstaged.length > 0);
  }

  #reviewState(rows: Row[]): State["review"] {
    if (!this.#review) return null;
    return { asked: this.#review.size, shown: new Set(rows.map((r) => `${r.groupKey}\0${r.file.path}`)).size };
  }

  /**
   * Narrows the list to a chat's files (Farmhand's "Review in Graft"), or back to all changes with `null`. Returns
   * the first row to show, so the caller can open its diff.
   */
  async review(paths: readonly string[] | null): Promise<Row | null> {
    this.#review = paths && paths.length > 0 ? new Set(paths) : null;
    this.#seen = "";
    await this.load();
    return this.#state.rows[0] ?? null;
  }

  setCursor(key: string | null): void {
    if (key === this.#state.cursor) return;
    this.#set({ cursor: key, notice: null });
  }

  move(to: "next" | "previous" | "first" | "last", by = 1): void {
    const { rows, cursor } = this.#state;
    if (rows.length === 0) return;
    const at = rows.findIndex((r) => r.key === cursor);
    const target = {
      next: Math.min(rows.length - 1, at < 0 ? 0 : at + by),
      previous: Math.max(0, at < 0 ? 0 : at - by),
      first: 0,
      last: rows.length - 1,
    }[to];
    this.setCursor(rows[target]?.key ?? null);
  }

  dismissActionError(): void {
    this.#set({ actionError: null });
  }

  /** Stages the row, or unstages it when it is staged (Space). The cursor goes to the next row of its list. */
  toggle(key: string | null = this.#state.cursor): Promise<void> {
    const row = this.#state.rows.find((r) => r.key === key);
    if (!row) return Promise.resolve();
    if (!row.canToggle) {
      this.#set({ notice: `${row.name} has a conflict. Resolve it before staging.` });
      return Promise.resolve();
    }
    const next = successor(this.#state.rows, row.key);
    return this.#apply(row.section === "staged" ? "graft.unstage" : "graft.stage", row.groupKey, [row], next);
  }

  /** Throws away a file's unstaged changes; the sidecar takes a snapshot of them first. */
  discard(key: string): Promise<void> {
    const row = this.#state.rows.find((r) => r.key === key);
    if (!row || row.section !== "unstaged" || !row.canToggle) return Promise.resolve();
    const next = successor(this.#state.rows, row.key);
    return this.#apply("graft.discard", row.groupKey, [row], next);
  }

  /** Stages every unstaged file, or unstages every staged one, of each working copy. */
  all(section: "staged" | "unstaged"): Promise<void> {
    const method = section === "staged" ? "graft.unstage" : "graft.stage";
    const jobs = this.#state.groups.map((g) => ({
      g,
      rows: (section === "staged" ? g.staged : g.unstaged).filter((r) => r.canToggle),
    }));
    return this.#enqueue(async () => {
      this.#set({ actionError: null });
      try {
        for (const { g, rows } of jobs) {
          if (rows.length === 0) continue;
          const root = this.#rootOf(g.key);
          if (root === null || !(await this.#ensureOpen(root))) throw this.#cannotReach(g);
          await this.#sidecar.call(method, { root, selection: rows.map((r) => fileRef(r.file)) });
        }
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
      }
      await this.#load(null);
    });
  }

  #rootOf(groupKey: string): string | null {
    const group = this.#state.groups.find((g) => g.key === groupKey);
    if (!group) return null;
    if (group.root === "") return this.#root;
    return group.rootIsBytes ? null : childRoot(this.#root, group.root);
  }

  #cannotReach(group: Group): RpcFailure {
    return new RpcFailure(ERRORS.notFound, `Can't reach the working copy in ${group.root}.`, {
      code: "GRAFT-V-CHANGES-ROOT",
    });
  }

  #apply(
    method: "graft.stage" | "graft.unstage" | "graft.discard",
    groupKey: string,
    rows: Row[],
    next: string | null,
  ): Promise<void> {
    const group = this.#state.groups.find((g) => g.key === groupKey);
    return this.#enqueue(async () => {
      this.#set({ actionError: null });
      try {
        const root = this.#rootOf(groupKey);
        if (!group || root === null || !(await this.#ensureOpen(root))) {
          throw group
            ? this.#cannotReach(group)
            : new RpcFailure(ERRORS.notFound, "That file is no longer in the list.");
        }
        const files = rows.map((r) => fileRef(r.file));
        if (method === "graft.discard") await this.#sidecar.call(method, { root, files });
        else await this.#sidecar.call(method, { root, selection: files });
        const verb = { "graft.stage": "Staged", "graft.unstage": "Unstaged", "graft.discard": "Discarded" }[method];
        this.#set({ notice: `${verb} ${rows.map((r) => r.name).join(", ")}.` });
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
      }
      await this.#load(next);
    });
  }
}
