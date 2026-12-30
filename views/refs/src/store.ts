// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The left panel (S2b-4 to 6): which rows there are for a filter and the open sections, and the checkout of a
 * branch or tag, with the branch popup's refusals and words. Pull requests and issues are the hosted lists, read
 * only once their section is open, first page only. Solo and hide belong to the history, which tells this store
 * what is set; pins are this panel's own, and a pinned ref is first in its section.
 */

import type {
  AgentWorktree,
  BranchesResult,
  ChangeRequest,
  Issue,
  Submodule,
  TagsResult,
  Worktree,
} from "@srctool/graft-protocol";
import { checksLabel, checksTone, type ListState, ListStore, RpcFailure, type Sidecar } from "@srctool/graft-shared";

export type RefSection = "local" | "remote" | "tags";
export type HostedSection = "pulls" | "issues";
export type Section = RefSection | HostedSection | "worktrees" | "agents" | "stacks" | "bisect" | "ci" | "submodules";

export const SECTIONS: ReadonlyArray<[Section, string]> = [
  ["local", "Local"],
  ["remote", "Remote"],
  ["tags", "Tags"],
  ["worktrees", "Worktrees"],
  ["agents", "Agents"],
  ["stacks", "Stacks"],
  ["bisect", "Bisect"],
  ["pulls", "Pull Requests"],
  ["issues", "Issues"],
  ["ci", "CI"],
  ["submodules", "Submodules"],
];

export interface Ref {
  section: RefSection;
  name: string;
  fullRef: string;
  /** The commit it names. */
  hash: string;
  current: boolean;
  /** A short line after the name: `↑1 ↓2`, "gone", the worktree. */
  detail: string;
}

/** What a row that is not a ref does when it is picked. */
export type Action =
  | { kind: "reveal"; ref: string; hash: string }
  | { kind: "pull" | "issue"; number: number }
  /** The agents page, on one worktree or on the new task form. */
  | { kind: "agent"; path: string | null }
  | { kind: "ci" }
  | { kind: "stacks" }
  | { kind: "bisect" }
  | { kind: "list"; list: HostedSection }
  | { kind: "retry"; list: HostedSection }
  | { kind: "none" };

export interface Item {
  section: Section;
  name: string;
  detail: string;
  title: string;
  /** The dot before a pull request: its checks. */
  tone?: "pass" | "fail" | "wait" | "none";
  action: Action;
}

export type Row =
  | { kind: "section"; id: Section; label: string; count: number | null; open: boolean }
  | { kind: "ref"; id: string; ref: Ref }
  | { kind: "item"; id: string; item: Item };

export interface Problem {
  message: string;
  code: string;
  detail: string | null;
}

export type Open = Record<Section, boolean>;

export interface State {
  phase: "loading" | "ready" | "failed";
  refs: Ref[];
  worktrees: Worktree[];
  submodules: Submodule[];
  /** `null` until the section was opened. */
  agents: AgentWorktree[] | null;
  /** How many stacks there are, and whether a bisect is on: their sections show only then. */
  stacks: number;
  bisecting: boolean;
  /** A remote is on github.com, so there are Pull Requests and Issues sections. */
  hosted: boolean;
  /** `null` until the section was opened. */
  pulls: ListState<ChangeRequest> | null;
  issues: ListState<Issue> | null;
  filter: string;
  /** Full ref names the history shows alone, and leaves out. */
  solo: string[];
  hidden: string[];
  pinned: string[];
  open: Open;
  /** The section or full ref the cursor is on. */
  selected: string;
  /** A checkout is running. */
  busy: boolean;
  notice: string | null;
  problem: Problem | null;
  /** A tag waiting for "yes, detach HEAD". */
  confirm: Ref | null;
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
    code: "GRAFT-V-REFS-UNKNOWN",
    detail: null,
  };
}

export function refsOf(branches: BranchesResult, tags: TagsResult): Ref[] {
  const branch = (section: "local" | "remote") => (b: BranchesResult["local"][number]) => ({
    section,
    name: b.name,
    fullRef: b.fullRef,
    hash: b.id,
    current: b.current,
    detail:
      section === "remote"
        ? ""
        : b.worktree && !b.current
          ? "in another worktree"
          : b.upstreamGone
            ? "upstream gone"
            : [b.ahead > 0 ? `↑${b.ahead}` : "", b.behind > 0 ? `↓${b.behind}` : ""].filter(Boolean).join(" "),
  });
  return [
    ...branches.local.map(branch("local")),
    // `origin/HEAD` is a pointer, not a branch.
    ...branches.remote.filter((b) => !b.name.endsWith("/HEAD")).map(branch("remote")),
    ...tags.tags.map((t) => ({
      section: "tags" as const,
      name: t.name,
      fullRef: `refs/tags/${t.name}`,
      hash: t.commit,
      current: false,
      detail: "",
    })),
  ];
}

const folderName = (path: string) => path.split(/[/\\]/).filter(Boolean).pop() ?? path;

function worktreeItems(worktrees: Worktree[]): Item[] {
  return worktrees
    .filter((w) => !w.bare)
    .map((w) => ({
      section: "worktrees",
      name: w.branch ?? folderName(w.path),
      detail: w.current ? "current" : w.locked !== null ? "locked" : w.prunable !== null ? "missing" : "",
      title: w.path,
      action: w.head ? { kind: "reveal", ref: w.branch ?? w.head, hash: w.head } : { kind: "none" },
    }));
}

function agentItems(agents: AgentWorktree[] | null): Item[] {
  const items: Item[] = (agents ?? []).map((a) => {
    const name = a.branch ?? folderName(a.path);
    const overlaps = a.files.some((f) => f.overlaps);
    return {
      section: "agents",
      name,
      detail: overlaps ? "overlap" : `${a.files.length} ${a.files.length === 1 ? "file" : "files"}`,
      title: a.path,
      action: { kind: "agent", path: a.path },
    };
  });
  const note = (name: string, action: Action): Item => ({ section: "agents", name, detail: "", title: name, action });
  return agents === null
    ? [note("Reading…", { kind: "none" })]
    : [...items, note("New agent task…", { kind: "agent", path: null })];
}

/** The CI page reads its runs itself, so the sidebar only leads to it. */
const CI_ITEM: Item = { section: "ci", name: "CI runs", detail: "", title: "CI runs", action: { kind: "ci" } };

const STACKS_ITEM: Item = {
  section: "stacks",
  name: "Stacked branches",
  detail: "",
  title: "Stacked branches",
  action: { kind: "stacks" },
};

const BISECT_ITEM: Item = {
  section: "bisect",
  name: "Find the commit that broke it",
  detail: "",
  title: "Bisect",
  action: { kind: "bisect" },
};

function submoduleItems(submodules: Submodule[]): Item[] {
  return submodules.map((m) => ({
    section: "submodules",
    name: m.path,
    detail: !m.initialized ? "not initialized" : m.conflict ? "conflict" : m.dirty ? "modified" : "",
    title: m.path,
    action: { kind: "none" },
  }));
}

/** The rows of a hosted section: what was read, or why there is nothing, and "Show all". */
function hostedItems(section: HostedSection, list: State["pulls"] | State["issues"]): Item[] {
  const note = (name: string, action: Action = { kind: "none" }): Item => ({
    section,
    name,
    detail: "",
    title: name,
    action,
  });
  const what = section === "pulls" ? "pull requests" : "issues";
  if (!list || list.phase === "loading") return [note("Reading…")];
  if (list.phase === "signedOut") return [note("Sign in to GitHub…", { kind: "list", list: section })];
  if (list.phase === "failed") {
    return [note(`Could not be read (${list.problem?.code ?? "unknown"}). Retry`, { kind: "retry", list: section })];
  }
  if (list.phase === "noRemote") return [];
  const items: Item[] =
    section === "pulls"
      ? (list.items as ChangeRequest[]).map((p) => ({
          section,
          name: `#${p.number} ${p.title}`,
          detail: p.draft ? "draft" : "",
          title: `#${p.number} ${p.title}, ${p.headRef} into ${p.baseRef}, ${checksLabel(p.checks?.state ?? null)}`,
          tone: checksTone(p.checks?.state ?? null),
          action: { kind: "pull", number: p.number },
        }))
      : (list.items as Issue[]).map((i) => ({
          section,
          name: `#${i.number} ${i.title}`,
          detail: "",
          title: `#${i.number} ${i.title}`,
          action: { kind: "issue", number: i.number },
        }));
  if (items.length === 0) items.push(note(`No open ${what}`));
  items.push(note("Show all", { kind: "list", list: section }));
  return items;
}

export type Shown = Pick<
  State,
  | "refs"
  | "worktrees"
  | "submodules"
  | "agents"
  | "stacks"
  | "bisecting"
  | "hosted"
  | "pulls"
  | "issues"
  | "filter"
  | "open"
  | "pinned"
>;

/** The rows on screen. A filter opens every section with a match and counts its matches. */
export function rowsOf(state: Shown): Row[] {
  const needle = state.filter.trim().toLowerCase();
  const matches = (name: string) => needle === "" || name.toLowerCase().includes(needle);
  const rows: Row[] = [];
  for (const [id, label] of SECTIONS) {
    if (id === "submodules" && state.submodules.length === 0) continue;
    // Empty ones are left out; the changes panel's menu leads to them. Every linked working tree is an agent task.
    if (id === "agents" && state.worktrees.filter((w) => !w.bare).length < 2) continue;
    if (id === "stacks" && state.stacks === 0) continue;
    if (id === "bisect" && !state.bisecting) continue;
    if ((id === "pulls" || id === "issues" || id === "ci") && !state.hosted) continue;
    let found: Row[] = [];
    let count: number | null = null;
    if (id === "local" || id === "remote" || id === "tags") {
      const pinned = (r: Ref) => Number(state.pinned.includes(r.fullRef));
      found = state.refs
        .filter((r) => r.section === id && matches(r.name))
        // A stable sort: the others keep git's order.
        .sort((a, b) => pinned(b) - pinned(a))
        .map((ref) => ({ kind: "ref", id: ref.fullRef, ref }));
      count = found.length;
    } else {
      const all =
        id === "worktrees"
          ? worktreeItems(state.worktrees)
          : id === "agents"
            ? agentItems(state.agents)
            : id === "stacks"
              ? [STACKS_ITEM]
              : id === "bisect"
                ? [BISECT_ITEM]
                : id === "submodules"
                  ? submoduleItems(state.submodules)
                  : id === "ci"
                    ? [CI_ITEM]
                    : hostedItems(id, state[id]);
      const items = all.filter((item) => matches(item.name));
      // Two working trees can be on folders of one name, so a folder is told apart by its path.
      found = items.map((item) => ({
        kind: "item",
        id: `${id}:${id === "pulls" || id === "issues" ? item.name : item.title}`,
        item,
      }));
      if (id === "worktrees" || id === "submodules") count = items.length;
      else if (id === "agents") count = state.agents?.length ?? null;
      else if (id !== "ci" && id !== "stacks" && id !== "bisect" && state[id]?.phase === "ready")
        count = needle === "" ? (state[id].total ?? null) : null;
    }
    const shown = needle === "" ? state.open[id] : found.length > 0;
    rows.push({ kind: "section", id, label, count, open: shown });
    if (shown) rows.push(...found);
  }
  return rows;
}

const toggled = (list: string[], ref: string) => (list.includes(ref) ? list.filter((r) => r !== ref) : [...list, ref]);

export class RefsStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #loads = 0;
  #pulls: ListStore<ChangeRequest> | null = null;
  #issues: ListStore<Issue> | null = null;
  #state: State = {
    phase: "loading",
    refs: [],
    worktrees: [],
    submodules: [],
    agents: null,
    stacks: 0,
    bisecting: false,
    hosted: false,
    pulls: null,
    issues: null,
    filter: "",
    solo: [],
    hidden: [],
    pinned: [],
    open: {
      local: true,
      remote: true,
      tags: false,
      worktrees: false,
      agents: false,
      ci: false,
      stacks: false,
      bisect: false,
      pulls: false,
      issues: false,
      submodules: false,
    },
    selected: "local",
    busy: false,
    notice: null,
    problem: null,
    confirm: null,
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
    const mine = ++this.#loads;
    try {
      const root = this.#root;
      const [branches, tags, worktrees, submodules] = await Promise.all([
        this.#sidecar.call("graft.branches", { root }),
        this.#sidecar.call("graft.tags", { root }),
        // These two are extras: the branches are shown without them.
        this.#sidecar.call("graft.worktree.list", { root }).then(
          (r) => r.worktrees,
          () => this.#state.worktrees,
        ),
        this.#sidecar.call("graft.submodule.list", { root }).then(
          (r) => r.submodules,
          () => this.#state.submodules,
        ),
      ]);
      if (mine !== this.#loads) return;
      const next = { refs: refsOf(branches, tags), worktrees, submodules };
      const { refs, phase } = this.#state;
      // What did not change is not drawn again: a list of thousands would lose its place for nothing.
      const same =
        phase === "ready" &&
        JSON.stringify(next) ===
          JSON.stringify({ refs, worktrees: this.#state.worktrees, submodules: this.#state.submodules });
      if (!same) {
        this.#set({ phase: "ready", ...next, problem: phase === "failed" ? null : this.#state.problem });
      }
    } catch (error) {
      if (mine === this.#loads) this.#set({ phase: "failed", problem: problemOf(error) });
      return;
    }
    await Promise.all([this.#readAgents(), this.#readStanding(), this.#findRemote()]);
  }

  /** Several git commands for every worktree, so only for an open section. */
  async #readAgents(): Promise<void> {
    if (!this.#state.open.agents) return;
    const found = await this.#sidecar.call("graft.agents.list", { root: this.#root }).catch(() => null);
    if (!found || JSON.stringify(found.agents) === JSON.stringify(this.#state.agents)) return;
    this.#set({ agents: found.agents });
  }

  /** Whether there is a stack or a bisect. A read that fails leaves what was known. */
  async #readStanding(): Promise<void> {
    const root = this.#root;
    const [stacks, bisecting] = await Promise.all([
      this.#sidecar.call("graft.stack.list", { root }).then(
        (r) => r.stacks.length,
        () => this.#state.stacks,
      ),
      this.#sidecar.call("graft.bisect.state", { root }).then(
        (r) => r.bisect !== null,
        () => this.#state.bisecting,
      ),
    ]);
    if (stacks !== this.#state.stacks || bisecting !== this.#state.bisecting) this.#set({ stacks, bisecting });
  }

  /** Asked until a github.com remote is there: with none it costs no request, with one GitHub is asked about it. */
  async #findRemote(): Promise<void> {
    if (this.#state.hosted) return;
    const found = await this.#sidecar.call("graft.hosting.repo", { root: this.#root }).catch(() => null);
    if (!found?.remote || this.#state.hosted) return;
    this.#set({ hosted: true });
    this.#readOpened();
  }

  #readOpened(): void {
    if (!this.#state.hosted) return;
    if (this.#state.open.pulls && !this.#pulls) {
      this.#pulls = new ListStore<ChangeRequest>(this.#sidecar, this.#root, "graft.pulls.list");
      this.#pulls.subscribe((pulls) => this.#set({ pulls }));
      void this.#pulls.load();
    }
    if (this.#state.open.issues && !this.#issues) {
      this.#issues = new ListStore<Issue>(this.#sidecar, this.#root, "graft.issues.list");
      this.#issues.subscribe((issues) => this.#set({ issues }));
      void this.#issues.load();
    }
  }

  /** The open hosted sections read again (the minute's tick). */
  refreshHosted(): void {
    if (this.#state.open.pulls) void this.#pulls?.refresh();
    if (this.#state.open.issues) void this.#issues?.refresh();
  }

  /** Signed in or out. */
  accountChanged(): void {
    this.#pulls?.accountChanged();
    this.#issues?.accountChanged();
  }

  retry(section: HostedSection): void {
    void (section === "pulls" ? this.#pulls : this.#issues)?.load();
  }

  /** What the history has set; the same again is not a change. */
  setRefFilters(solo: string[], hidden: string[]): void {
    if (JSON.stringify([solo, hidden]) === JSON.stringify([this.#state.solo, this.#state.hidden])) return;
    this.#set({ solo, hidden });
  }

  /** Puts a ref into solo or hidden, or takes it out. The lists are what the history is then asked for. */
  toggleRefFilter(list: "solo" | "hidden", ref: string): { solo: string[]; hidden: string[] } {
    this.#set({ [list]: toggled(this.#state[list], ref) });
    return { solo: this.#state.solo, hidden: this.#state.hidden };
  }

  togglePin(ref: string): void {
    this.#set({ pinned: toggled(this.#state.pinned, ref) });
  }

  restorePinned(pinned: string[] | undefined): void {
    if (pinned) this.#set({ pinned });
  }

  setFilter(filter: string): void {
    this.#set({ filter });
  }

  select(selected: string): void {
    if (selected !== this.#state.selected) this.#set({ selected });
  }

  toggle(section: Section, open = !this.#state.open[section]): void {
    this.#set({ open: { ...this.#state.open, [section]: open } });
    this.#readOpened();
    if (section === "agents") void this.#readAgents();
  }

  restoreOpen(open: Partial<Open> | undefined): void {
    if (!open) return;
    this.#set({ open: { ...this.#state.open, ...open } });
    this.#readOpened();
    if (this.#state.phase === "ready") void this.#readAgents();
  }

  /** Double click or `Enter`. A tag detaches `HEAD`, so it is asked about first. */
  async choose(ref: Ref): Promise<void> {
    if (this.#state.busy) return;
    if (ref.section === "tags") {
      this.#set({ confirm: ref, problem: null, notice: null });
      return;
    }
    // A remote branch with a local twin is reached through that one, as in the branch popup.
    let name = ref.name;
    let target = ref;
    if (ref.section === "remote") {
      const short = ref.name.slice(ref.name.indexOf("/") + 1);
      const twin = this.#state.refs.find((r) => r.section === "local" && r.name === short);
      if (twin) {
        name = twin.name;
        target = twin;
      }
    }
    if (target.current) {
      this.#set({ problem: null, notice: "This is the current branch." });
      return;
    }
    await this.#checkout(async () => {
      const { snapshot } = await this.#sidecar.call("graft.checkout", { root: this.#root, ref: name });
      return `Switched to ${snapshot.branch ?? "a detached HEAD"}.`;
    });
  }

  async checkoutTag(): Promise<void> {
    const tag = this.#state.confirm;
    if (!tag || this.#state.busy) return;
    await this.#checkout(async () => {
      await this.#sidecar.call("graft.tag.checkout", { root: this.#root, name: tag.name });
      return `Checked out ${tag.name}. HEAD is detached.`;
    });
  }

  cancel(): void {
    this.#set({ confirm: null });
  }

  dismissProblem(): void {
    this.#set({ problem: null });
  }

  async #checkout(run: () => Promise<string>): Promise<void> {
    this.#set({ busy: true, problem: null, notice: null, confirm: null });
    try {
      this.#set({ notice: await run() });
    } catch (error) {
      this.#set({ problem: problemOf(error) });
    } finally {
      this.#set({ busy: false });
    }
    await this.load();
  }
}
