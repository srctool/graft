// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The diff view's state and actions. No DOM here, so it is tested with a fake sidecar. */

import type { DiffResult, Hunk } from "@srctool/graft-protocol";
import {
  addsOrRemovesAll,
  buildRows,
  type DiffRow,
  hunkIds,
  isMarkdownPath,
  type Mode,
  type PaneReads,
  pathRef,
  RpcFailure,
  repoReads,
  rowIds,
  type Side,
  type Sidecar,
  type Target,
} from "@srctool/graft-shared";

/** The same value goes to `graft.diff` and `graft.stage`: the ids of hunks and lines depend on it. */
export const CONTEXT = 3;

export type Phase = "idle" | "loading" | "ready" | "failed";

/** `diff` is the line diff; `preview` is the file rendered and `changes` the same with the differences marked. */
export type FileView = "diff" | "preview" | "changes";

/** The rendered side of a Markdown file. */
export interface Preview {
  phase: "idle" | "loading" | "ready" | "unavailable" | "failed";
  text: string;
  /** Set when the file has no new version on this side (it was deleted): which version is shown instead. */
  note: string | null;
  /** Why there is no preview, for `unavailable` and `failed`. */
  problem: Problem | null;
}

/** A file that can be read as rendered Markdown. The path is the text git printed (a stand-in for odd bytes). */
export function isMarkdown(target: Target | null): boolean {
  return target !== null && isMarkdownPath(target.path);
}

/** Codes of `graft.file` that mean "this file has no text to show", not "the sidecar failed". */
const NO_TEXT = new Set(["GRAFT-S-FILE-NOTTEXT", "GRAFT-S-FILE-TOOLARGE", "GRAFT-S-FILE-NOTAFILE"]);

/** The version before this side's change, for a file the change deleted. */
function before(side: Side): Side | null {
  if (side === "worktree") return "index";
  if (side === "index") return { commit: "HEAD" };
  return { commit: `${side.commit}^` };
}

const NO_PREVIEW: Preview = { phase: "idle", text: "", note: null, problem: null };

export interface Problem {
  message: string;
  code: string;
  detail: string | null;
}

export interface State {
  phase: Phase;
  target: Target | null;
  result: DiffResult | null;
  mode: Mode;
  rows: DiffRow[];
  /** The index in `rows` the keyboard acts on. */
  cursor: number;
  /** Ids of the changed lines picked with Space. */
  selected: ReadonlySet<string>;
  busy: boolean;
  failure: Problem | null;
  actionError: Problem | null;
  notice: string | null;
  /** What the pane shows for a Markdown file. Always `diff` for any other file. */
  view: FileView;
  preview: Preview;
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
    code: "GRAFT-V-DIFF-UNKNOWN",
    detail: null,
  };
}

/** What the buttons do on this side of the file: the working tree's changes are staged, the staged ones unstaged. */
export function actionOf(target: Target | null): { method: "graft.stage" | "graft.unstage"; verb: string } | null {
  if (target?.side === "worktree") return { method: "graft.stage", verb: "Stage" };
  if (target?.side === "index") return { method: "graft.unstage", verb: "Unstage" };
  return null;
}

export class DiffStore {
  readonly #sidecar: Sidecar;
  readonly #listeners = new Set<(state: State) => void>();
  readonly #opened = new Set<string>();
  #queue: Promise<unknown> = Promise.resolve();
  #pending = 0;
  /** The last diff as text: a reload that finds the same diff leaves the rows and the picked lines alone. */
  #seen = "";
  #state: State = {
    phase: "idle",
    target: null,
    result: null,
    mode: "unified",
    rows: [],
    cursor: 0,
    selected: new Set(),
    busy: false,
    failure: null,
    actionError: null,
    notice: null,
    view: "diff",
    preview: NO_PREVIEW,
  };
  /** The choice per repository, for as long as this view lives (and across a saved state). */
  readonly #views = new Map<string, FileView>();
  #previewTicket = 0;

  constructor(sidecar: Sidecar) {
    this.#sidecar = sidecar;
  }

  /** Other files of the repository, on the side the diff shows: links and images of the preview. */
  get reads(): Pick<PaneReads, "read" | "image"> {
    return repoReads(this.#sidecar, () => {
      if (!this.#state.target) throw new Error("No file is open.");
      const { root, side } = this.#state.target;
      return { root, side };
    });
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

  /** Shows another file, or the same one on another side. */
  show(target: Target, cursor = 0): Promise<void> {
    this.#reset(target, cursor);
    return this.#enqueue(async () => {
      await this.#load(cursor);
      if (this.#state.view !== "diff") await this.#loadPreview();
    }, false);
  }

  /** What each repository was last shown as, for `lifecycle.saveState`. */
  get views(): Record<string, FileView> {
    return Object.fromEntries(this.#views);
  }

  restoreViews(saved: Record<string, FileView> | undefined): void {
    for (const [root, view] of Object.entries(saved ?? {})) {
      if (view === "diff" || view === "preview" || view === "changes") this.#views.set(root, view);
    }
  }

  get previewable(): boolean {
    return isMarkdown(this.#state.target);
  }

  /** Changes needs a diff of the file to make the old version from: not for a new, deleted or too large one. */
  get markable(): boolean {
    const { result, preview } = this.#state;
    return (
      this.previewable &&
      result !== null &&
      !result.binary &&
      !result.tooLarge &&
      !addsOrRemovesAll(result.hunks) &&
      preview.note === null
    );
  }

  /** Diff, Preview or Changes. The choice is kept for the repository, and a file that is not Markdown stays on Diff. */
  setView(view: FileView): Promise<void> {
    const { target } = this.#state;
    if (!target || !isMarkdown(target)) return Promise.resolve();
    this.#views.set(target.root, view);
    if (view === this.#state.view) return Promise.resolve();
    this.#set({ view, notice: null });
    return view === "diff" ? Promise.resolve() : this.#enqueue(() => this.#loadPreview(), false);
  }

  /** Mod+Alt+M. */
  cycleView(): Promise<void> {
    const { view } = this.#state;
    if (view === "diff") return this.setView("preview");
    return this.setView(view === "preview" && this.markable ? "changes" : "diff");
  }

  /** The file's text on this side; a deleted file shows the version before the change, and says so. */
  async #loadPreview(): Promise<void> {
    const target = this.#state.target;
    if (!target) return;
    const ticket = ++this.#previewTicket;
    const stale = () => ticket !== this.#previewTicket || this.#state.target !== target;
    // The first look at a file draws a placeholder; a look again keeps the text until the new one arrives.
    if (this.#state.preview.phase !== "ready") {
      this.#set({ preview: { ...NO_PREVIEW, phase: "loading" } });
    }
    try {
      await this.#ensureOpen(target.root);
      const read = (side: Side) => this.#sidecar.call("graft.file", { root: target.root, ...pathRef(target), side });
      let note: string | null = null;
      let file: { text: string };
      try {
        file = await read(target.side);
      } catch (error) {
        const older = before(target.side);
        if (!(error instanceof RpcFailure) || error.code !== "GIT-R-FILE-NOTFOUND" || !older) throw error;
        file = await read(older);
        note = "This file is deleted in this change; the version before it is shown.";
      }
      if (stale()) return;
      this.#set({ preview: { phase: "ready", text: file.text, note, problem: null } });
    } catch (error) {
      if (stale()) return;
      const problem = problemOf(error);
      const noText = error instanceof RpcFailure && NO_TEXT.has(error.code);
      this.#set({
        preview: { phase: noText ? "unavailable" : "failed", text: "", note: null, problem },
      });
    }
  }

  async #ensureOpen(root: string): Promise<void> {
    if (this.#opened.has(root)) return;
    const opened = await this.#sidecar.call("graft.open", { root });
    if (!opened.isRepo) {
      throw new RpcFailure(-32002, "This folder isn't a Git repository.", { code: "GRAFT-S-SESSION-NOTOPEN" });
    }
    this.#opened.add(root);
  }

  #reset(target: Target, cursor: number): void {
    this.#seen = "";
    this.#set({
      target,
      phase: "loading",
      result: null,
      rows: [],
      cursor,
      selected: new Set(),
      failure: null,
      actionError: null,
      notice: null,
      // The repository's choice, but only a Markdown file has a preview to show.
      view: isMarkdown(target) ? (this.#views.get(target.root) ?? "diff") : "diff",
      preview: NO_PREVIEW,
    });
  }

  reload(): Promise<void> {
    return this.#enqueue(async () => {
      await this.#load(this.#state.cursor);
      if (this.#state.view !== "diff") await this.#loadPreview();
    }, false);
  }

  async #load(cursor: number): Promise<void> {
    const target = this.#state.target;
    if (!target) return;
    try {
      await this.#ensureOpen(target.root);
      const result = await this.#sidecar.call("graft.diff", {
        root: target.root,
        ...pathRef(target),
        side: target.side,
        context: CONTEXT,
      });
      // A URI from another sprout (Farmhand's Outputs) can't know the file is new to git: ask, so the view says "stage it"
      // instead of showing an empty diff.
      if (target.side === "worktree" && !target.untracked && result.hunks.length === 0 && !result.binary) {
        if (await this.#isUntracked(target)) this.#set({ target: { ...target, untracked: true } });
      }
      const text = JSON.stringify(result);
      if (text === this.#seen && this.#state.phase === "ready") return;
      this.#seen = text;
      const rows = buildRows(result, this.#state.mode);
      const ids = new Set(rows.flatMap(rowIds));
      this.#set({
        phase: "ready",
        result,
        rows,
        cursor: Math.max(0, Math.min(cursor, rows.length - 1)),
        // Lines that are still in the diff stay picked.
        selected: new Set([...this.#state.selected].filter((id) => ids.has(id))),
        failure: null,
      });
    } catch (error) {
      this.#set({ phase: "failed", failure: problemOf(error) });
    }
  }

  async #isUntracked(target: Target): Promise<boolean> {
    try {
      const status = await this.#sidecar.call("graft.status", { root: target.root });
      return status.groups.some((g) =>
        g.files.some((f) => f.untracked && (target.pathB64 ? f.pathB64 === target.pathB64 : f.path === target.path)),
      );
    } catch {
      return false;
    }
  }

  setMode(mode: Mode): void {
    const { result, rows, cursor } = this.#state;
    if (mode === this.#state.mode) return;
    const here = rows[cursor];
    const next = result ? buildRows(result, mode) : [];
    // Stay on the same hunk, and on the same line when the new layout still has it.
    let at = next.findIndex((r) => r.kind === "hunk" && here && r.hunkIndex === here.hunkIndex);
    if (here?.kind === "line") {
      const lines = [here.left, here.right].filter((l) => l !== null);
      const found = next.findIndex((r) => r.kind === "line" && lines.some((l) => r.left === l || r.right === l));
      if (found >= 0) at = found;
    }
    this.#set({ mode, rows: next, cursor: Math.max(0, at) });
  }

  move(to: "next" | "previous" | "first" | "last", by = 1): void {
    const { rows, cursor } = this.#state;
    if (rows.length === 0) return;
    const target = {
      next: Math.min(rows.length - 1, cursor + by),
      previous: Math.max(0, cursor - by),
      first: 0,
      last: rows.length - 1,
    }[to];
    this.setCursor(target);
  }

  /** F7 and Shift+F7: the header of the next or the previous hunk. */
  moveHunk(direction: 1 | -1): void {
    const { rows, cursor } = this.#state;
    const heads = rows.flatMap((r, i) => (r.kind === "hunk" ? [i] : []));
    const at = direction === 1 ? heads.find((i) => i > cursor) : [...heads].reverse().find((i) => i < cursor);
    if (at !== undefined) this.setCursor(at);
  }

  setCursor(index: number): void {
    if (index === this.#state.cursor) return;
    this.#set({ cursor: index, notice: null });
  }

  clearSelection(): void {
    if (this.#state.selected.size > 0) this.#set({ selected: new Set() });
  }

  dismissActionError(): void {
    this.#set({ actionError: null });
  }

  /** Space: picks the row's changed lines, or drops them when all are picked. A hunk header picks the whole hunk. */
  toggleSelect(index = this.#state.cursor): void {
    const row = this.#state.rows[index];
    // Lines can be picked where something can be done with them: staged, unstaged, or brought back from a shelf.
    if (!row || !(actionOf(this.#state.target) || this.#state.target?.shelf)) return;
    const ids = rowIds(row);
    if (ids.length === 0) return;
    const next = new Set(this.#state.selected);
    const all = ids.every((id) => next.has(id));
    for (const id of ids) {
      if (all) next.delete(id);
      else next.add(id);
    }
    this.#set({ selected: next, notice: null });
  }

  /** The whole file, for one git doesn't track yet: there are no hunks to pick from. Then its staged diff shows. */
  stageFile(): Promise<void> {
    const { target } = this.#state;
    if (!target) return Promise.resolve();
    return this.#enqueue(async () => {
      this.#set({ actionError: null });
      try {
        await this.#sidecar.call("graft.stage", {
          root: target.root,
          selection: [pathRef(target)],
          context: CONTEXT,
        });
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
        return;
      }
      const { untracked: _gone, ...rest } = target;
      this.#reset({ ...rest, side: "index" }, 0);
      await this.#load(0);
      this.#set({ notice: `Staged ${target.path}.` });
    });
  }

  /** Enter: stages (or unstages) the picked lines, or the hunk under the cursor when none are picked. */
  apply(): Promise<void> {
    const { selected, rows, cursor } = this.#state;
    if (selected.size > 0)
      return this.#send({ lines: [...selected] }, `${selected.size} ${selected.size === 1 ? "line" : "lines"}`);
    const row = rows[cursor];
    return row ? this.applyHunk(row.hunk) : Promise.resolve();
  }

  /** Puts the picked lines, or the hunk under the cursor, into a stash of their own. */
  stash(): Promise<void> {
    const { target, selected, rows, cursor } = this.#state;
    if (target?.side !== "worktree") return Promise.resolve();
    const row = rows[cursor];
    const part = selected.size > 0 ? { lines: [...selected] } : row && { hunks: [row.hunk.id] };
    if (!part) return Promise.resolve();
    return this.#enqueue(async () => {
      this.#set({ actionError: null });
      try {
        await this.#sidecar.call("graft.stash.pushSelection", {
          root: target.root,
          selection: [{ ...pathRef(target), ...part }],
          context: CONTEXT,
        });
        this.#set({ notice: "Stashed." });
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
      }
      this.#seen = "";
      this.#set({ selected: new Set() });
      await this.#load(this.#state.cursor);
    });
  }

  /** Brings the picked lines, or the hunk under the cursor, back from a shelf; `remove` takes them off it. */
  unshelve(remove: boolean): Promise<void> {
    const { target, selected, rows, cursor } = this.#state;
    const shelf = target?.shelf;
    const row = rows[cursor];
    const part = selected.size > 0 ? { lines: [...selected] } : row && { hunks: [row.hunk.id] };
    if (!target || !shelf || !part) return Promise.resolve();
    return this.#enqueue(async () => {
      this.#set({ actionError: null, notice: null });
      try {
        const { result } = await this.#sidecar.call("graft.shelf.restore", {
          root: target.root,
          id: shelf,
          selection: [{ ...pathRef(target), ...part }],
          context: CONTEXT,
          remove,
        });
        const done = remove ? "Unshelved." : "Applied. The shelf is kept.";
        this.#set({ notice: result === "conflicts" ? "It conflicts: resolve the file in Changes." : done });
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
      }
      this.#set({ selected: new Set() });
    });
  }

  applyHunk(hunk: Hunk): Promise<void> {
    if (hunkIds(hunk).length === 0) return Promise.resolve();
    const number = (this.#state.result?.hunks.indexOf(hunk) ?? 0) + 1;
    return this.#send({ hunks: [hunk.id] }, `hunk ${number}`);
  }

  #send(part: { lines: string[] } | { hunks: string[] }, what: string): Promise<void> {
    const { target } = this.#state;
    const action = actionOf(target);
    if (!target || !action) return Promise.resolve();
    return this.#enqueue(async () => {
      this.#set({ actionError: null });
      try {
        await this.#sidecar.call(action.method, {
          root: target.root,
          selection: [{ ...pathRef(target), ...part }],
          context: CONTEXT,
        });
        this.#set({ notice: `${action.verb}d ${what}.` });
      } catch (error) {
        this.#set({ actionError: problemOf(error) });
      }
      // What was picked is staged now (or failed); ids may change with the diff, so start over.
      this.#seen = "";
      this.#set({ selected: new Set() });
      await this.#load(this.#state.cursor);
    });
  }
}
