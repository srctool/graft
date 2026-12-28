// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The graph view's state: windows of rows from `graft.graph`, the selected row and its details. No DOM here.
 *
 * The sidecar lays the whole history out once and serves it in windows of `CHUNK` rows; the view asks only for
 * the windows it shows (and one on each side), keeps up to `MAX_CHUNKS` of them, and ignores an answer that arrives
 * after a reload or after the selection moved on.
 */

import type {
  DetailsResult,
  GraphParams,
  GraphRow,
  PipelineState,
  Rewrite,
  Root,
  Run,
  SearchKind,
} from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { CHUNK, chunkOf, chunksFor, MAX_CHUNKS, type Range } from "./geometry.ts";

export interface Problem {
  message: string;
  code: string;
  detail: string | null;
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
    code: "GRAFT-V-GRAPH-UNKNOWN",
    detail: null,
  };
}

export type Details =
  | { phase: "none" }
  | { phase: "loading"; hash: string }
  | { phase: "ready"; hash: string; commit: DetailsResult }
  | { phase: "failed"; hash: string; problem: Problem };

/** What the history is narrowed to (Commit Graph, Filter). */
export interface Filters {
  currentOnly: boolean;
  hideRemotes: boolean;
  firstParent: boolean;
  /** Full ref names: with any, only what they reach is shown. */
  solo: readonly string[];
  /** Full ref names left out. */
  hidden: readonly string[];
}

export const NO_FILTERS: Filters = {
  currentOnly: false,
  hideRemotes: false,
  firstParent: false,
  solo: [],
  hidden: [],
};

/** The filters as `graft.graph` takes them, or nothing when none is on. */
export function filterOf(f: Filters): GraphParams["filter"] {
  const refs = f.solo.length > 0 ? [...f.solo] : f.currentOnly ? ["HEAD"] : [];
  const hidden = [...f.hidden, ...(f.hideRemotes ? ["refs/remotes/*"] : [])];
  if (refs.length === 0 && hidden.length === 0 && !f.firstParent) return undefined;
  return { refs, hidden, firstParent: f.firstParent };
}

export interface Search {
  kind: SearchKind;
  query: string;
  /** Rows that match, as positions in the history shown. */
  indices: number[];
  total: number;
  /** Which match is selected. */
  at: number;
  busy: boolean;
  problem: Problem | null;
}

export interface State {
  phase: "loading" | "ready" | "failed";
  total: number;
  /** The most lanes any loaded row spans. */
  widest: number;
  /** The selected row, which the keyboard also acts on. */
  selected: number | null;
  /** Commits picked out with Ctrl or Cmd, by hash. */
  marked: ReadonlySet<string>;
  details: Details;
  failure: Problem | null;
  /** Bumps whenever rows arrive, so a view knows to draw again. */
  version: number;
  filters: Filters;
  /** Null until something is searched for. */
  search: Search | null;
  /** Branches rewritten from outside Graft, to be put back or dismissed. */
  rewrites: Rewrite[];
  /** Why the last Restore from the banner didn't happen. */
  rewriteProblem: Problem | null;
  /** Open pull requests by head branch. */
  pulls: ReadonlyMap<string, number>;
  /** The checks of branch tips, by commit. */
  checks: ReadonlyMap<string, PipelineState>;
}

export type Move = "next" | "previous" | "first" | "last" | "pageDown" | "pageUp";

export interface StoreOptions {
  /** Wait this long after the selection settles before asking for its details (ms). */
  detailsDelay?: number;
  /** Rows a page move covers. */
  page?: () => number;
}

export class GraphStore {
  readonly #sidecar: Sidecar;
  readonly #root: Root;
  readonly #delay: number;
  readonly #page: () => number;
  readonly #chunks = new Map<number, { rows: GraphRow[]; runs: Run[] }>();
  readonly #inflight = new Map<number, Promise<void>>();
  readonly #listeners = new Set<(state: State) => void>();
  #generation = 0;
  #refsVersion = -1;
  #searches = 0;
  #state: State = {
    phase: "loading",
    total: 0,
    widest: 1,
    selected: null,
    marked: new Set(),
    details: { phase: "none" },
    failure: null,
    version: 0,
    filters: NO_FILTERS,
    search: null,
    rewrites: [],
    rewriteProblem: null,
    pulls: new Map(),
    checks: new Map(),
  };

  constructor(sidecar: Sidecar, root: Root, options: StoreOptions = {}) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#delay = options.detailsDelay ?? 0;
    this.#page = options.page ?? (() => 20);
  }

  get state(): State {
    return this.#state;
  }

  /** The open pull requests' head branches, for the badges. Signed out, offline or no remote: none. */
  async readPulls(): Promise<void> {
    const pulls = new Map<string, number>();
    try {
      const account = await this.#sidecar.call("graft.hosting.account", { root: this.#root as string });
      if (account.signedIn) {
        const { target } = await this.#sidecar.call("graft.hosting.repo", { root: this.#root as string });
        if (target) {
          const list = await this.#sidecar.call("graft.pulls.list", { repo: target });
          // A fork's branch of the same name is not this one.
          for (const pull of list.items) if (!pull.headRepo) pulls.set(pull.headRef, pull.number);
          const { commits } = await this.#sidecar.call("graft.pipelines.states", { repo: target });
          const checks = new Map(Object.entries(commits));
          if (checks.size > 0 || this.#state.checks.size > 0) this.#set({ checks });
        }
      }
    } catch {
      // Badges are an extra: the graph says nothing about why there are none.
    }
    if (pulls.size > 0 || this.#state.pulls.size > 0) this.#set({ pulls });
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** The row at `index` when its window is loaded. */
  row(index: number): GraphRow | undefined {
    return this.#chunks.get(chunkOf(index))?.rows[index - chunkOf(index) * CHUNK];
  }

  /** The lines passing through a window's lanes (rows `first..=last`, absolute). */
  runs(chunk: number): Run[] {
    return this.#chunks.get(chunk)?.runs ?? [];
  }

  /**
   * Loads the first window, forgetting the others: the history changed or the view opened. Keeps the selected
   * commit when it is still in the first window.
   */
  async load(): Promise<void> {
    const generation = ++this.#generation;
    this.#inflight.clear();
    if (this.#state.phase !== "ready") this.#set({ phase: "loading", failure: null });
    try {
      const [first, snapshot] = await Promise.all([
        this.#fetch(0, generation),
        this.#sidecar.call("graft.snapshot", { root: this.#root }),
      ]);
      if (generation !== this.#generation || !first) return;
      this.#refsVersion = snapshot.refsVersion;
      // Read now, not when the load started: the user may have selected a row while the answer was on its way.
      const keep = this.selectedRow()?.hash ?? null;
      this.#chunks.clear();
      this.#chunks.set(0, first.chunk);
      const total = first.total;
      let selected: number | null = null;
      if (keep) {
        const at = first.chunk.rows.findIndex((r) => r.hash === keep);
        selected = at < 0 ? null : at;
      }
      this.#set({
        phase: "ready",
        total,
        widest: Math.max(1, ...first.chunk.rows.map((r) => r.width)),
        selected,
        // The rows may have moved: what was marked is picked again.
        marked: new Set(),
        details: selected === null ? { phase: "none" } : this.#state.details,
        failure: null,
        version: this.#state.version + 1,
      });
    } catch (error) {
      if (generation !== this.#generation) return;
      if (this.#state.phase === "ready") return;
      this.#set({ phase: "failed", failure: problemOf(error) });
    }
  }

  async #fetch(
    chunk: number,
    generation: number,
  ): Promise<{ chunk: { rows: GraphRow[]; runs: Run[] }; total: number } | null> {
    const filter = filterOf(this.#state.filters);
    const result = await this.#sidecar.call("graft.graph", {
      root: this.#root,
      from: chunk * CHUNK,
      count: CHUNK,
      ...(filter ? { filter } : {}),
    });
    if (generation !== this.#generation) return null;
    return { chunk: { rows: result.rows, runs: result.runs }, total: result.total };
  }

  /** What was moved from outside; a failed read leaves the banner as it was. */
  async readRewrites(): Promise<void> {
    try {
      const { rewrites } = await this.#sidecar.call("graft.reflog.rewrites", { root: this.#root });
      if (JSON.stringify(rewrites) !== JSON.stringify(this.#state.rewrites)) this.#set({ rewrites });
    } catch {
      // The graph's own reads report what is wrong with the repository.
    }
  }

  /** Puts a rewritten branch back, or makes a deleted one again. */
  async restoreRewrite({ branch, was, now }: Rewrite): Promise<void> {
    this.#set({ rewriteProblem: null });
    try {
      if (now === null)
        await this.#sidecar.call("graft.reflog.branch", { root: this.#root, name: branch, commit: was });
      else await this.#sidecar.call("graft.reflog.restore", { root: this.#root, branch, commit: was });
    } catch (error) {
      this.#set({ rewriteProblem: problemOf(error) });
    }
    await this.readRewrites();
    await this.load();
  }

  async dismissRewrite(branch: string): Promise<void> {
    await this.#sidecar.call("graft.reflog.dismiss", { root: this.#root, branch });
    await this.readRewrites();
  }

  /** Narrows the history, then searches the new one again. */
  async setFilters(patch: Partial<Filters>): Promise<void> {
    this.#set({ filters: { ...this.#state.filters, ...patch } });
    await this.load();
    const search = this.#state.search;
    if (search) await this.find(search.kind, search.query);
  }

  /** Puts a ref into `solo` or `hidden`, or takes it out. */
  toggleRef(list: "solo" | "hidden", ref: string): Promise<void> {
    const now = this.#state.filters[list];
    return this.setFilters({ [list]: now.includes(ref) ? now.filter((r) => r !== ref) : [...now, ref] });
  }

  /** Looks for `query` and selects the first match; an empty query ends the search. */
  async find(kind: SearchKind, query: string): Promise<void> {
    const mine = ++this.#searches;
    if (query.trim() === "") {
      this.#set({ search: null });
      return;
    }
    const search: Search = { kind, query, indices: [], total: 0, at: 0, busy: true, problem: null };
    this.#set({ search });
    try {
      const filter = filterOf(this.#state.filters);
      const found = await this.#sidecar.call("graft.graph.find", {
        root: this.#root,
        kind,
        query,
        ...(filter ? { filter } : {}),
      });
      if (mine !== this.#searches) return;
      this.#set({ search: { ...search, ...found, busy: false } });
      const first = found.indices[0];
      if (first !== undefined) await this.select(first);
    } catch (error) {
      if (mine === this.#searches) this.#set({ search: { ...search, busy: false, problem: problemOf(error) } });
    }
  }

  /** The next (older) or previous match, going round at the ends. */
  async step(by: 1 | -1): Promise<void> {
    const search = this.#state.search;
    const count = search?.indices.length ?? 0;
    if (!search || count === 0) return;
    const at = (search.at + by + count) % count;
    this.#set({ search: { ...search, at } });
    await this.select(search.indices[at] ?? 0);
  }

  /** Reads the history again only when the sidecar's refs version moved since the last load (the view came back, or took focus). */
  async refreshIfStale(): Promise<void> {
    if (this.#state.phase !== "ready") return;
    try {
      const snapshot = await this.#sidecar.call("graft.snapshot", { root: this.#root });
      if (snapshot.refsVersion !== this.#refsVersion) await this.load();
    } catch {
      // Not being able to look is not a reason to disturb what is on screen.
    }
  }

  /** Loads what rows `range` need, and one window on each side. */
  async ensure(range: Range): Promise<void> {
    if (this.#state.phase !== "ready") return;
    const wanted = new Set(chunksFor(range));
    const before = chunkOf(range.first) - 1;
    const after = chunkOf(range.last) + 1;
    if (before >= 0) wanted.add(before);
    if (after * CHUNK < this.#state.total) wanted.add(after);
    await Promise.all([...wanted].map((c) => this.#chunk(c)));
    this.#evict(range);
  }

  #chunk(chunk: number): Promise<void> {
    if (this.#chunks.has(chunk)) return Promise.resolve();
    const running = this.#inflight.get(chunk);
    if (running) return running;
    const generation = this.#generation;
    const run = (async () => {
      try {
        const got = await this.#fetch(chunk, generation);
        if (!got) return;
        this.#chunks.set(chunk, got.chunk);
        const widest = Math.max(this.#state.widest, ...got.chunk.rows.map((r) => r.width));
        this.#set({ widest, total: got.total, version: this.#state.version + 1 });
      } catch {
        // A window that fails stays blank and is asked for again at the next scroll.
      } finally {
        this.#inflight.delete(chunk);
      }
    })();
    this.#inflight.set(chunk, run);
    return run;
  }

  #evict(range: Range): void {
    if (this.#chunks.size <= MAX_CHUNKS) return;
    const middle = (chunkOf(range.first) + chunkOf(range.last)) / 2;
    const far = [...this.#chunks.keys()].sort((a, b) => Math.abs(b - middle) - Math.abs(a - middle));
    for (const c of far.slice(0, this.#chunks.size - MAX_CHUNKS)) this.#chunks.delete(c);
  }

  selectedRow(): GraphRow | undefined {
    const at = this.#state.selected;
    return at === null ? undefined : this.row(at);
  }

  /** Marks a commit, or takes its mark away. The first mark joins the selected commit. */
  mark(index: number): void {
    const hash = this.row(index)?.hash;
    if (!hash) return;
    const marked = new Set(this.#state.marked);
    const selected = this.selectedRow()?.hash;
    if (marked.size === 0 && selected) marked.add(selected);
    if (!marked.delete(hash)) marked.add(hash);
    this.#set({ marked });
  }

  clearMarks(): void {
    if (this.#state.marked.size > 0) this.#set({ marked: new Set() });
  }

  /** The commits an action works on, newest first: the marked ones, else the selected one. */
  picked(): string[] {
    const { marked } = this.#state;
    if (marked.size === 0) {
      const row = this.selectedRow();
      return row ? [row.hash] : [];
    }
    const at: [number, string][] = [];
    for (const [c, { rows }] of this.#chunks)
      rows.forEach((r, i) => {
        if (marked.has(r.hash)) at.push([c * CHUNK + i, r.hash]);
      });
    return at.sort((a, b) => a[0] - b[0]).map(([, hash]) => hash);
  }

  /** Selects a row (its window is loaded first) and, after the delay, reads its details. */
  async select(index: number | null): Promise<void> {
    if (index === null) {
      this.#set({ selected: null, details: { phase: "none" } });
      return;
    }
    const { total } = this.#state;
    if (total === 0) return;
    const at = Math.max(0, Math.min(total - 1, index));
    if (!this.row(at)) await this.#chunk(chunkOf(at));
    const row = this.row(at);
    if (!row) return;
    if (at === this.#state.selected && this.#state.details.phase !== "none") return;
    this.#set({ selected: at, details: { phase: "loading", hash: row.hash } });
    if (this.#delay > 0) {
      // Holding an arrow key moves the selection faster than details can be read: only the row it rests on is asked for.
      await new Promise<void>((done) => setTimeout(done, this.#delay));
      if (this.#state.selected !== at) return;
    }
    await this.#readDetails(row.hash);
  }

  async #readDetails(hash: string): Promise<void> {
    try {
      const commit = await this.#sidecar.call("graft.commit.details", { root: this.#root, hash });
      if (this.#state.details.phase !== "loading" || this.#state.details.hash !== hash) return;
      this.#set({ details: { phase: "ready", hash, commit } });
    } catch (error) {
      if (this.#state.details.phase !== "loading" || this.#state.details.hash !== hash) return;
      this.#set({ details: { phase: "failed", hash, problem: problemOf(error) } });
    }
  }

  /** Reads the selected commit's details again (Retry). */
  async retryDetails(): Promise<void> {
    const row = this.selectedRow();
    if (!row) return;
    this.#set({ details: { phase: "loading", hash: row.hash } });
    await this.#readDetails(row.hash);
  }

  async move(to: Move): Promise<void> {
    const { selected, total } = this.#state;
    if (total === 0) return;
    const page = Math.max(1, this.#page() - 1);
    const at = selected ?? -1;
    const target = {
      next: at + 1,
      previous: at < 0 ? 0 : at - 1,
      first: 0,
      last: total - 1,
      pageDown: at + page,
      pageUp: Math.max(0, at - page),
    }[to];
    await this.select(Math.max(0, Math.min(total - 1, target)));
  }

  /**
   * Selects a commit wherever it is in the history, reading the rows around it when they are not held. False when the
   * history on screen doesn't have it (solo or hidden refs).
   */
  async reveal(hash: string): Promise<boolean> {
    if (await this.selectHash(hash)) return true;
    const filter = filterOf(this.#state.filters);
    const found = await this.#sidecar.call("graft.graph.find", {
      root: this.#root,
      kind: "hash",
      query: hash,
      ...(filter ? { filter } : {}),
    });
    const at = found.indices[0];
    if (at === undefined) return false;
    await this.select(at);
    return true;
  }

  /** Selects a commit by its hash when it is in a loaded window. */
  async selectHash(hash: string): Promise<boolean> {
    for (const [c, { rows }] of this.#chunks) {
      const at = rows.findIndex((r) => r.hash === hash);
      if (at >= 0) {
        await this.select(c * CHUNK + at);
        return true;
      }
    }
    return false;
  }
}
