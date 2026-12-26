// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One pull request's state: the detail and its checks, and the commits and files of the tab that was looked at.
 * No DOM here. Every answer carries the generation it was asked in, so one that arrives late is dropped.
 */

import type {
  ChangedFile,
  ChecksResult,
  Commit,
  HostedRepo,
  HostingAccount,
  Paged,
  PullDetailResult,
} from "@srctool/graft-protocol";
import { isMarkdownPath, type Mode, type Problem, problemOf, RpcFailure, type Sidecar } from "@srctool/graft-shared";

export type Tab = "conversation" | "commits" | "checks" | "files";

export interface PageState<T> {
  items: T[];
  next: string | null;
  total: number | null;
  /** `idle` until its tab is looked at. */
  phase: "idle" | "loading" | "ready" | "failed";
  loadingMore: boolean;
  problem: Problem | null;
}

const emptyPage = <T>(): PageState<T> => ({
  items: [],
  next: null,
  total: null,
  phase: "idle",
  loadingMore: false,
  problem: null,
});

/** `diff` is the line diff; `preview` is the file rendered, for the Markdown files that offer it. */
export type FileView = "diff" | "preview" | "changes";

/** The selected Markdown file as it is at the pull request's head. */
export interface Preview {
  /** The path and the commit the text is for; null before anything is read. */
  key: string | null;
  phase: "idle" | "loading" | "ready" | "unavailable" | "failed";
  text: string;
  note: string | null;
  problem: Problem | null;
}

const NO_PREVIEW: Preview = { key: null, phase: "idle", text: "", note: null, problem: null };

/** Codes of `graft.hosting.file` that mean the file has no text to show, not that reading failed. */
const NO_TEXT = new Set(["GRAFT-S-HOSTING-NOTTEXT", "GRAFT-S-HOSTING-TOOLARGE"]);

export interface State {
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  repo: HostedRepo | null;
  number: number;
  tab: Tab;
  detail: PullDetailResult | null;
  /** Null while they are read and when they could not be (`checksProblem` says why). */
  checks: ChecksResult | null;
  checksProblem: Problem | null;
  commits: PageState<Commit>;
  files: PageState<ChangedFile>;
  /** The path picked in Files changed; null (or a path no longer listed) means the first file. */
  selected: string | null;
  fileView: FileView;
  layout: Mode;
  preview: Preview;
  refreshing: boolean;
  problem: Problem | null;
  ghAvailable: boolean;
  signingIn: boolean;
  signInProblem: Problem | null;
}

type PageMethod = "graft.pulls.commits" | "graft.pulls.files";
type PageKey = "commits" | "files";

export class PullStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #generation = 0;
  #state: State;

  constructor(sidecar: Sidecar, root: string, number: number) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#state = {
      phase: "loading",
      repo: null,
      number,
      tab: "conversation",
      detail: null,
      checks: null,
      checksProblem: null,
      commits: emptyPage(),
      files: emptyPage(),
      selected: null,
      fileView: "diff",
      layout: "unified",
      preview: NO_PREVIEW,
      refreshing: false,
      problem: null,
      ghAvailable: false,
      signingIn: false,
      signInProblem: null,
    };
  }

  get state(): State {
    return this.#state;
  }

  get root(): string {
    return this.#root;
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  get selectedFile(): ChangedFile | null {
    const { files, selected } = this.#state;
    return files.items.find((f) => f.path === selected) ?? files.items[0] ?? null;
  }

  /** A review on the pull request; the page is read again. */
  async review(event: "approve" | "requestChanges" | "comment", body: string): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    await this.#sidecar.call("graft.pulls.review", { repo, number, event, body });
    void this.refresh();
  }

  /** Merges the head that is on screen. Says whether the branch was deleted. */
  async merge(method: "merge" | "squash" | "rebase", deleteBranch: boolean): Promise<boolean> {
    const { repo, number, detail } = this.#state;
    const sha = detail?.request.headSha;
    if (!repo || !detail || !sha) return false;
    const { headRef, headRepo } = detail.request;
    const { branchDeleted } = await this.#sidecar.call("graft.pulls.merge", {
      repo,
      number,
      method,
      sha,
      ...(deleteBranch && !headRepo ? { deleteBranch: headRef } : {}),
    });
    void this.refresh();
    return branchDeleted;
  }

  /** Switches the working copy to the pull request's commits. Returns the branch. */
  async checkout(): Promise<string> {
    const { repo, number } = this.#state;
    if (!repo) return "";
    return (await this.#sidecar.call("graft.pulls.checkout", { root: this.#root, repo, number })).branch;
  }

  async selectFile(path: string): Promise<void> {
    this.#set({ selected: path });
    await this.#readPreview();
  }

  /** Diff or Preview, kept for every Markdown file of this repository the view shows. */
  async setFileView(fileView: FileView): Promise<void> {
    this.#set({ fileView });
    await this.#readPreview();
  }

  setLayout(layout: Mode): void {
    this.#set({ layout });
  }

  /** The selected Markdown file's text at the head; a removed one as the base branch has it. */
  async #readPreview(): Promise<void> {
    const { repo, detail, fileView } = this.#state;
    const file = this.selectedFile;
    if (fileView === "diff" || !repo || !detail || !file || !isMarkdownPath(file.path)) return;
    const removed = file.status === "removed";
    const ref = removed ? detail.request.baseRef : detail.request.headSha;
    const key = `${ref}:${file.path}`;
    if (this.#state.preview.key === key && this.#state.preview.phase !== "failed") return;
    if (!ref) {
      const problem = { message: "GitHub no longer has this pull request's head.", code: "", resetsAt: null };
      this.#set({ preview: { ...NO_PREVIEW, key, phase: "unavailable", problem } });
      return;
    }
    this.#set({ preview: { ...NO_PREVIEW, key, phase: "loading" } });
    try {
      const read = await this.#sidecar.call("graft.hosting.file", { repo, path: file.path, ref });
      if (this.#state.preview.key !== key) return;
      const note = removed ? "This pull request removes the file; the version on the base branch is shown." : null;
      this.#set({ preview: { key, phase: "ready", text: read.text, note, problem: null } });
    } catch (error) {
      if (this.#state.preview.key !== key) return;
      const noText = error instanceof RpcFailure && NO_TEXT.has(error.code);
      const phase = noText ? "unavailable" : "failed";
      this.#set({ preview: { key, phase, text: "", note: null, problem: problemOf(error) } });
    }
  }

  /** Account, repository, then the pull request and its checks. */
  async load(): Promise<void> {
    const generation = ++this.#generation;
    this.#set({
      phase: "loading",
      problem: null,
      detail: null,
      checks: null,
      checksProblem: null,
      commits: emptyPage(),
      files: emptyPage(),
      preview: NO_PREVIEW,
      refreshing: false,
    });
    try {
      const account: HostingAccount = await this.#sidecar.call("graft.hosting.account", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!account.signedIn) {
        this.#set({ phase: "signedOut", ghAvailable: account.ghAvailable });
        return;
      }
      const where = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!where.target) {
        this.#set({ phase: "noRemote", repo: null });
        return;
      }
      this.#set({ repo: where.target });
    } catch (error) {
      if (generation === this.#generation) this.#fail(error);
      return;
    }
    if (!(await this.#readDetail(generation, false))) return;
    // A tab picked (or restored) while this was loading has read nothing yet.
    await this.setTab(this.#state.tab);
  }

  /** The pull request and the open tab again, keeping what is on screen until the new answer is there. */
  async refresh(): Promise<void> {
    const { phase, refreshing } = this.#state;
    if (phase === "loading" || refreshing) return;
    if (phase !== "ready") return void (await this.load());
    const generation = ++this.#generation;
    this.#set({ refreshing: true });
    // The other tabs' lists are read again when they are next looked at.
    const tab = this.#state.tab;
    if (tab !== "commits") this.#set({ commits: emptyPage() });
    if (tab !== "files") this.#set({ files: emptyPage() });
    const read = await this.#readDetail(generation, true);
    if (generation !== this.#generation || !read) return;
    if (tab === "commits") await this.#readPage(generation, "commits", "graft.pulls.commits", true);
    if (tab === "files") {
      await this.#readPage(generation, "files", "graft.pulls.files", true);
      await this.#readPreview();
    }
    if (generation === this.#generation) this.#set({ refreshing: false });
  }

  /** False when the pull request itself could not be read. */
  async #readDetail(generation: number, keep: boolean): Promise<boolean> {
    const { repo, number } = this.#state;
    if (!repo) return false;
    const params = { repo, number };
    const checks = this.#sidecar.call("graft.pulls.checks", params).then(
      (result) => ({ result, problem: null }),
      (error) => ({ result: null, problem: problemOf(error) }),
    );
    try {
      const detail = await this.#sidecar.call("graft.pulls.get", params);
      if (generation !== this.#generation) return false;
      this.#set({ phase: "ready", detail, problem: null });
    } catch (error) {
      if (generation !== this.#generation) return false;
      if (keep) this.#set({ problem: problemOf(error), refreshing: false });
      else this.#fail(error);
      return false;
    }
    const answer = await checks;
    if (generation !== this.#generation) return false;
    this.#set({ checks: answer.result ?? (keep ? this.#state.checks : null), checksProblem: answer.problem });
    return true;
  }

  async setTab(tab: Tab): Promise<void> {
    this.#set({ tab });
    if (this.#state.phase !== "ready") return;
    const generation = this.#generation;
    if (tab === "commits" && this.#state.commits.phase === "idle") {
      await this.#readPage(generation, "commits", "graft.pulls.commits", false);
    }
    if (tab === "files" && this.#state.files.phase === "idle") {
      await this.#readPage(generation, "files", "graft.pulls.files", false);
    }
    if (tab === "files") await this.#readPreview();
  }

  #patchPage(key: PageKey, patch: Partial<PageState<unknown>>): void {
    this.#set({ [key]: { ...this.#state[key], ...patch } } as Partial<State>);
  }

  async #readPage(generation: number, key: PageKey, method: PageMethod, keep: boolean): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    if (!keep) this.#patchPage(key, { phase: "loading", problem: null });
    try {
      const page = (await this.#sidecar.call(method, { repo, number })) as Paged<unknown>;
      if (generation !== this.#generation) return;
      this.#patchPage(key, {
        items: page.items,
        next: page.next,
        total: page.total,
        phase: "ready",
        loadingMore: false,
        problem: null,
      });
    } catch (error) {
      if (generation !== this.#generation) return;
      this.#patchPage(key, { phase: keep ? "ready" : "failed", problem: problemOf(error) });
    }
  }

  /** The next page of the commits or the files, appended. */
  async more(key: PageKey): Promise<void> {
    const { repo, number, phase } = this.#state;
    const page = this.#state[key];
    if (phase !== "ready" || !repo || !page.next || page.loadingMore) return;
    const generation = this.#generation;
    this.#patchPage(key, { loadingMore: true });
    try {
      const method: PageMethod = key === "commits" ? "graft.pulls.commits" : "graft.pulls.files";
      const next = (await this.#sidecar.call(method, { repo, number, after: page.next })) as Paged<unknown>;
      if (generation !== this.#generation) return;
      this.#patchPage(key, {
        items: [...this.#state[key].items, ...next.items],
        next: next.next,
        total: next.total,
        loadingMore: false,
        problem: null,
      });
    } catch (error) {
      if (generation === this.#generation) this.#patchPage(key, { loadingMore: false, problem: problemOf(error) });
    }
  }

  /** Reads a tab's list again after it failed. */
  async retryTab(): Promise<void> {
    const { tab } = this.#state;
    if (tab === "commits") await this.#readPage(this.#generation, "commits", "graft.pulls.commits", false);
    if (tab === "files") {
      await this.#readPage(this.#generation, "files", "graft.pulls.files", false);
      await this.#readPreview();
    }
  }

  async retryPreview(): Promise<void> {
    await this.#readPreview();
  }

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

  accountChanged(): void {
    void this.load();
  }
}
