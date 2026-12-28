// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The review of one agent's work: a file's hunks as the agent committed them, as they lie uncommitted, and as they
 * were accepted (staged), with the comments on them. It works in the agent's own worktree. No DOM here.
 */

import type { AgentWorktree, Hunk, ReviewComment } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface FileReview {
  path: string;
  untracked: boolean;
  /** Committed by the agent since the base. */
  committed: Hunk[];
  /** Not committed, not accepted yet. */
  loose: Hunk[];
  /** Staged. */
  accepted: Hunk[];
  /** No hunks to show: binary or too large. */
  unreadable: boolean;
}

export interface State {
  agent: AgentWorktree | null;
  file: FileReview | null;
  comments: ReviewComment[];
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

/** `path:line: comment`, the unresolved comments of one branch, ready to paste to its agent. */
export function feedbackOf(comments: ReviewComment[], branch: string): string {
  return comments
    .filter((c) => c.branch === branch && !c.resolved)
    .map((c) => `${c.path}:${c.line}: ${c.text}`)
    .join("\n");
}

export class ReviewStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  /** The sidecar as it reaches a worktree, which is opened before the first call. */
  readonly #reach: (path: string) => Sidecar;
  readonly #trees = new Map<string, Sidecar>();
  readonly #listeners = new Set<(state: State) => void>();
  #reads = 0;
  #state: State = { agent: null, file: null, comments: [], busy: false, notice: null, problem: null };

  constructor(sidecar: Sidecar, root: string, reach: (path: string) => Sidecar) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#reach = reach;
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

  #tree(path: string): Sidecar {
    let tree = this.#trees.get(path);
    if (!tree) {
      tree = this.#reach(path);
      this.#trees.set(path, tree);
    }
    return tree;
  }

  /** The agent on screen, as last read. Another one closes the open file. */
  async show(agent: AgentWorktree | null): Promise<void> {
    const same = agent?.path === this.#state.agent?.path;
    this.#set({ agent, ...(same ? {} : { file: null, notice: null, problem: null }) });
    if (!agent) return;
    try {
      const { comments } = await this.#sidecar.call("graft.review.list", { root: this.#root });
      this.#set({ comments });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
    const open = this.#state.file;
    if (open) await this.open(open.path);
  }

  async open(path: string): Promise<void> {
    const agent = this.#state.agent;
    if (!agent) return;
    const mine = ++this.#reads;
    const changed = agent.files.find((f) => f.path === path);
    if (!changed) {
      this.#set({ file: null });
      return;
    }
    const tree = this.#tree(agent.path);
    const root = agent.path;
    try {
      const diff = (side: "index" | "worktree" | { since: string }) => tree.call("graft.diff", { root, path, side });
      const [committed, loose, accepted] = await Promise.all([
        diff({ since: agent.mergeBase }),
        diff("worktree"),
        diff("index"),
      ]);
      if (mine !== this.#reads) return;
      const hunks = [committed, loose, accepted];
      this.#set({
        file: {
          path,
          untracked: changed.untracked && accepted.hunks.length === 0,
          committed: committed.hunks,
          loose: loose.hunks,
          accepted: accepted.hunks,
          unreadable: hunks.some((d) => d.binary || d.tooLarge),
        },
      });
    } catch (error) {
      if (mine === this.#reads) this.#set({ problem: message(error) });
    }
  }

  async #act(run: (tree: Sidecar, agent: AgentWorktree) => Promise<string | null>): Promise<boolean> {
    const agent = this.#state.agent;
    if (!agent || this.#state.busy) return false;
    this.#set({ busy: true, notice: null, problem: null });
    let done = true;
    try {
      this.#set({ notice: await run(this.#tree(agent.path), agent) });
    } catch (error) {
      done = false;
      this.#set({ problem: message(error) });
    }
    this.#set({ busy: false });
    const path = this.#state.file?.path;
    if (path) await this.open(path);
    return done;
  }

  accept(path: string, hunk: string | null): Promise<boolean> {
    return this.#act(async (tree, { path: root }) => {
      await tree.call("graft.stage", { root, selection: [hunk ? { path, hunks: [hunk] } : { path }] });
      return null;
    });
  }

  unaccept(path: string, hunk: string): Promise<boolean> {
    return this.#act(async (tree, { path: root }) => {
      await tree.call("graft.unstage", { root, selection: [{ path, hunks: [hunk] }] });
      return null;
    });
  }

  /** Takes a hunk out of the files. A committed one then waits, uncommitted, to be accepted with the rest. */
  reject(path: string, hunk: string, committed: boolean): Promise<boolean> {
    return this.#act(async (tree, agent) => {
      await tree.call("graft.hunk.revert", {
        root: agent.path,
        path,
        hunk,
        ...(committed ? { since: agent.mergeBase } : {}),
      });
      return committed ? "Taken out. Accept the change under Not reviewed to commit it." : "Rejected.";
    });
  }

  /** A new file is kept or deleted whole. */
  rejectFile(path: string): Promise<boolean> {
    return this.#act(async (tree, { path: root }) => {
      await tree.call("graft.discard", { root, files: [{ path }] });
      return "Deleted. Local History has a copy.";
    });
  }

  commit(text: string): Promise<boolean> {
    return this.#act(async (tree, { path: root }) => {
      await tree.call("graft.commit", { root, message: text });
      return "Committed the accepted changes.";
    });
  }

  /** Only from the base's own checkout: merging into another branch would not be what was asked. */
  merge(): Promise<boolean> {
    return this.#act(async (_tree, agent) => {
      if (!agent.branch) throw new Error("A detached worktree has no branch to merge.");
      const { local } = await this.#sidecar.call("graft.branches", { root: this.#root });
      if (local.find((b) => b.current)?.name !== agent.base) {
        throw new Error(`Check out ${agent.base} here first, then merge.`);
      }
      await this.#sidecar.call("graft.merge", { root: this.#root, ref: agent.branch, noFf: false, squash: false });
      return `Merged ${agent.branch} into ${agent.base}. If there are conflicts, the Changes panel has them.`;
    });
  }

  async comment(path: string, line: number, text: string): Promise<boolean> {
    const branch = this.#state.agent?.branch;
    if (!branch) return false;
    try {
      const { comments } = await this.#sidecar.call("graft.review.add", {
        root: this.#root,
        branch,
        path,
        line,
        text,
      });
      this.#set({ comments, problem: null });
      return true;
    } catch (error) {
      this.#set({ problem: message(error) });
      return false;
    }
  }

  async resolve(id: number): Promise<void> {
    try {
      const { comments } = await this.#sidecar.call("graft.review.resolve", { root: this.#root, id });
      this.#set({ comments, problem: null });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
  }

  tell(notice: string | null, problem: string | null = null): void {
    this.#set({ notice, problem });
  }
}
