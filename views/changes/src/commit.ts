// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The commit box's state and actions: the message, the guard findings, and the commit itself. No DOM here.
 *
 * The findings come from the sidecar already masked (`ghp_****…a91F`); the view never sees a secret and never shows
 * anything but `masked`. The sidecar also enforces the guards inside `graft.commit`, so a stale check here can't let
 * a blocked commit through.
 */

import { type Changelists, ERRORS, type Finding, type GraftMethods, type PathRef } from "@srctool/graft-protocol";
import { pathRef, RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { type Problem, problemOf } from "./store.ts";

/** The 50/72 guide: a summary over 50 characters is long, over 72 it is cut off in most tools. */
export const SUMMARY_GOOD = 50;
export const SUMMARY_MAX = 72;

export interface CommitState {
  summary: string;
  description: string;
  amend: boolean;
  signoff: boolean;
  /** How many files are staged, from the changes list. */
  staged: number;
  findings: Finding[];
  /** Fingerprints of blocking findings the user allowed for this commit. */
  allowed: ReadonlySet<string>;
  busy: boolean;
  error: Problem | null;
  notice: string | null;
  /** While the repository shows changelists: the one the box commits, and the ones to choose from. */
  list: { id: number; files: number; choices: { id: number; name: string }[] } | null;
}

export function messageOf(summary: string, description: string): string {
  const head = summary.trim();
  const body = description.trim();
  return body === "" ? head : `${head}\n\n${body}`;
}

/** What the summary line says about its length, or null when it is fine. */
export function summaryHint(summary: string): string | null {
  const n = [...summary].length;
  if (n > SUMMARY_MAX) return `${n} characters: most tools cut the summary at ${SUMMARY_MAX}.`;
  if (n > SUMMARY_GOOD) return `${n} characters: a summary of ${SUMMARY_GOOD} or fewer reads best.`;
  return null;
}

/** Why Commit can't be pressed, or null when it can. */
export function blockedReason(s: CommitState): string | null {
  if (s.busy) return "A commit is running.";
  if (s.list) {
    if (s.list.files === 0 && !s.amend) return "This changelist has no changes.";
  } else if (s.staged === 0 && !s.amend) return "Stage changes to commit them.";
  if (s.summary.trim() === "" && !s.amend) return "Write a summary for the commit.";
  const blocking = s.findings.filter((f) => f.severity === "block" && !s.allowed.has(f.fingerprint)).length;
  if (blocking > 0) return `${blocking} ${blocking === 1 ? "finding blocks" : "findings block"} this commit.`;
  return null;
}

export class CommitStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #changed: () => Promise<void>;
  readonly #listeners = new Set<(state: CommitState) => void>();
  /** The session is opened once, before the first call: the box can be used before the list has finished loading. */
  #opened: Promise<unknown> | null = null;
  /** Bumped on every check, so an answer that arrives late is dropped. */
  #checking = 0;
  #state: CommitState = {
    summary: "",
    description: "",
    amend: false,
    signoff: false,
    staged: 0,
    findings: [],
    allowed: new Set(),
    busy: false,
    error: null,
    notice: null,
    list: null,
  };
  #lists: Changelists | null = null;
  /** The list the user picked; without one the box follows the active list. */
  #picked: number | null = null;
  /** The message written for the staging area, kept while changelists are shown. */
  #staging = { summary: "", description: "" };
  /** The draft as the sidecar has it, so an unchanged one is not written again. */
  #draft = "";
  /** Which of a list's files its commit takes; null for all of them. */
  #included: (id: number) => PathRef[] | null = () => null;

  /** `changed` reloads the changes list after the box changed the index or made a commit. */
  constructor(sidecar: Sidecar, root: string, changed: () => Promise<void>) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#changed = changed;
  }

  async #call<M extends keyof GraftMethods>(
    method: M,
    params: GraftMethods[M]["params"],
  ): Promise<GraftMethods[M]["result"]> {
    this.#opened ??= this.#sidecar.call("graft.open", { root: this.#root }).catch((error) => {
      this.#opened = null;
      throw error;
    });
    await this.#opened;
    return this.#sidecar.call(method, params);
  }

  get state(): CommitState {
    return this.#state;
  }

  subscribe(listener: (state: CommitState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<CommitState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** Called with every reload of the changes list. */
  lists(lists: Changelists | null, included: (id: number) => PathRef[] | null = () => null): void {
    this.#lists = lists;
    this.#included = included;
    this.#target();
  }

  async pickList(id: number): Promise<void> {
    await this.saveDraft();
    this.#picked = id;
    this.#target();
  }

  #target(): void {
    const lists = this.#lists;
    const was = this.#state.list;
    if (!lists?.enabled) {
      if (!was) return;
      this.#picked = null;
      this.#set({ list: null, ...this.#staging, findings: [], allowed: new Set() });
      void this.check();
      return;
    }
    const find = (id: number | null) => lists.lists.find((l) => l.id === id);
    const list = find(this.#picked) ?? find(lists.active);
    if (!list) return;
    const next = {
      id: list.id,
      files: this.#included(list.id)?.length ?? list.files.length,
      choices: lists.lists.map((l) => ({ id: l.id, name: l.name })),
    };
    if (was?.id === list.id) {
      if (JSON.stringify(was) !== JSON.stringify(next)) this.#set({ list: next });
      return;
    }
    if (!was) this.#staging = { summary: this.#state.summary, description: this.#state.description };
    // The message of the list left behind is saved before its fields are replaced.
    else void this.saveDraft();
    this.#checking += 1;
    this.#draft = list.draft;
    const [summary = "", ...rest] = list.draft.split("\n");
    const description = rest.join("\n").replace(/^\n+/, "");
    this.#set({ list: next, summary, description, amend: false, findings: [], allowed: new Set() });
  }

  /** Writes the box's message to the list it belongs to. */
  async saveDraft(): Promise<void> {
    const { list, summary, description, amend } = this.#state;
    // An amend shows the last commit's message, which is not the list's draft.
    if (!list || amend) return;
    const draft = messageOf(summary, description);
    if (draft === this.#draft) return;
    this.#draft = draft;
    try {
      await this.#call("graft.changelists.edit", { root: this.#root, id: list.id, draft });
    } catch (error) {
      this.#set({ error: problemOf(error) });
    }
  }

  setSummary(summary: string): void {
    this.#set({ summary, error: null });
  }

  setDescription(description: string): void {
    this.#set({ description });
  }

  setSignoff(signoff: boolean): void {
    this.#set({ signoff });
  }

  /** Amend: with an empty box, fills in the last commit's message so it can be edited. */
  async setAmend(amend: boolean): Promise<void> {
    this.#set({ amend, error: null });
    if (!amend || this.#state.summary !== "" || this.#state.description !== "") return;
    try {
      const { head } = await this.#call("graft.snapshot", { root: this.#root });
      if (!head) return;
      const { message } = await this.#call("graft.commit.details", { root: this.#root, hash: head });
      // The user may have typed or switched amend off while this ran.
      if (!this.#state.amend || this.#state.summary !== "" || this.#state.description !== "") return;
      const [summary = "", ...rest] = message.replace(/\n+$/, "").split("\n");
      this.#set({ summary, description: rest.join("\n").replace(/^\n+/, "") });
    } catch (error) {
      this.#set({ error: problemOf(error) });
    }
  }

  /** Called when the list of staged files may have changed: checks them with the guards. */
  async staged(count: number): Promise<void> {
    this.#set({ staged: count });
    await this.check();
  }

  async check(): Promise<void> {
    const mine = ++this.#checking;
    // A list is not in the index: the sidecar checks it when it commits, and its findings stay until then.
    if (this.#state.list) return;
    if (this.#state.staged === 0) {
      this.#set({ findings: [] });
      return;
    }
    try {
      const result = await this.#call("graft.guardCheck", {
        root: this.#root,
        scope: "staged",
        allow: [...this.#state.allowed],
      });
      if (mine === this.#checking) this.#set({ findings: result.findings });
    } catch (error) {
      if (mine === this.#checking) this.#set({ error: problemOf(error) });
    }
  }

  /** Lets one blocking finding through for the next commit. Nothing is stored: it lasts until the commit. */
  async allowOnce(fingerprint: string): Promise<void> {
    this.#set({ allowed: new Set([...this.#state.allowed, fingerprint]) });
    await this.check();
  }

  async clearAllowed(): Promise<void> {
    this.#set({ allowed: new Set() });
    await this.check();
  }

  /** The fix the note names first: take the file out of the commit. */
  async unstage(finding: Finding): Promise<void> {
    this.#set({ busy: true, error: null });
    try {
      await this.#call("graft.unstage", { root: this.#root, selection: [pathRef(finding)] });
      this.#set({ notice: `Unstaged ${finding.path}.` });
    } catch (error) {
      this.#set({ error: problemOf(error) });
    } finally {
      this.#set({ busy: false });
    }
    await this.#changed();
  }

  /** Commits, and says whether it did. */
  async commit(): Promise<boolean> {
    const s = this.#state;
    let done = false;
    const why = blockedReason(s);
    if (why) {
      // The sidecar refuses too; this keeps the round trip and tells the user why.
      this.#set({ error: { message: why, code: "GRAFT-V-COMMIT-BLOCKED", detail: null } });
      return false;
    }
    this.#set({ busy: true, error: null, notice: null });
    try {
      const request = {
        root: this.#root,
        message: messageOf(s.summary, s.description),
        amend: s.amend,
        signoff: s.signoff,
        allow: [...s.allowed],
      };
      const files = s.list ? this.#included(s.list.id) : null;
      const { commit } = s.list
        ? await this.#call("graft.changelists.commit", { ...request, id: s.list.id, ...(files ? { files } : {}) })
        : await this.#call("graft.commit", request);
      this.#draft = "";
      done = true;
      this.#set({
        summary: "",
        description: "",
        amend: false,
        allowed: new Set(),
        findings: [],
        notice: `${s.amend ? "Amended" : "Committed"} ${commit.slice(0, 7)}.`,
      });
    } catch (error) {
      if (error instanceof RpcFailure && error.rpcCode === ERRORS.guardBlocked && error.data?.findings) {
        // The index changed since the last check: show what the sidecar found.
        this.#set({ findings: error.data.findings });
      } else {
        this.#set({ error: problemOf(error) });
      }
    } finally {
      this.#set({ busy: false });
    }
    await this.#changed();
    return done;
  }
}
