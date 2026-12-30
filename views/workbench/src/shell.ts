// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The main view's pages (S2b). Croft doesn't show a view the layout leaves out, so what Graft opens is a page of this
 * one view. There is one page per project: the graph, or what was opened over it, with "History ›" and `Escape` back.
 *
 * The graph stays laid out behind a page (`visibility`, not `display`), so going back finds its scroll position. A
 * resource of a project that is not on screen is shown over the current one until the user goes back or switches.
 */

import { agentsPage } from "@srctool/graft-agents/page";
import { bisectPage } from "@srctool/graft-bisect/page";
import { fileHistoryPage } from "@srctool/graft-blame/history";
import { blamePage } from "@srctool/graft-blame/page";
import { ProjectPanel } from "@srctool/graft-changes/panel";
import { comparePage } from "@srctool/graft-compare/page";
import { DiffStore, type FileView } from "@srctool/graft-diff/store";
import { mountDiff } from "@srctool/graft-diff/view";
import { columnSizes, GraphPanel, type Sizes } from "@srctool/graft-graph/panel";
import { historyPage } from "@srctool/graft-history/page";
import { IssuePanel } from "@srctool/graft-issue/page";
import { issuesPage } from "@srctool/graft-issues/page";
import { pipelinesPage } from "@srctool/graft-pipelines/page";
import { projectsPage } from "@srctool/graft-projects/page";
import { PullPanel } from "@srctool/graft-pull/page";
import { pullsPage } from "@srctool/graft-pulls/page";
import { reflogPage } from "@srctool/graft-reflog/page";
import { reposPage } from "@srctool/graft-repos/page";
import {
  blameUri,
  button,
  diffUri,
  el,
  type Filter,
  fileHistoryUri,
  type Mode,
  onHostEvent,
  publishRefsState,
  rootOf,
  type Sidecar,
  STATUS_CHANGED,
  setupButtons,
  type Target,
  type ViewHost,
} from "@srctool/graft-shared";
import { stacksPage } from "@srctool/graft-stacks/page";
import { WorkPanel } from "@srctool/graft-work/page";
import { PullSummary } from "./pull-summary.ts";
import { type Page, routeOf } from "./route.ts";
import { rightPanel } from "./selection.ts";
import { divider } from "./split.ts";

/** Below this width of the main view the right panel waits behind a button. */
const NARROW = 720;

/** A diff that is open over the graph, and where its cursor was when it was last on screen. */
interface OpenDiff {
  target: Target;
  cursor: number;
}

/** What is open over the graph. */
type Open = OpenDiff | { page: Exclude<Page, { kind: "graph" } | { kind: "diff" }> };

/** A page that is not a diff: it listens only while it is drawn, and keeps what it has read while it is not. */
interface Panel {
  attach(element: HTMLElement): void;
  detach(): void;
  look(minAge?: number): void;
}

export interface SavedState {
  selected?: string | null;
  mode?: Mode;
  views?: Record<string, FileView>;
  right?: number;
  /** The history columns' dragged widths. */
  columns?: Sizes;
  /** The projects with a page open, by root. */
  pages?: Array<[string, Open]>;
}

export class Shell {
  readonly #host: ViewHost;
  readonly #sidecar: Sidecar;
  readonly #diff: DiffStore;
  /** The page over the graph: its breadcrumb and its content. */
  readonly #over: HTMLElement;
  readonly #graphPage = el("div", { class: "graph" });
  readonly #diffPage = el("div", { class: "diff" });
  readonly #otherPage = el("div", { class: "page" });
  /** Pages already read, by root and page: going back to one shows it as it was. */
  readonly #others = new Map<string, Panel>();
  #other: Panel | null = null;
  /** The sync bar, the stopped operation and the branch's pull request. */
  readonly #top = el("div", { class: "changes top" });
  readonly #changesPage = el("aside", { class: "changes right", attrs: { "aria-label": "Changes" } });
  readonly #area = el("div", { class: "area" });
  readonly #summaryPage = el("aside", { class: "summary", attrs: { "aria-label": "Pull request summary" } });
  readonly #summary: PullSummary;
  /** The pull request picked in the left panel, and the commit that was selected then: picking another ends it. */
  #summarized: { number: number; selected: string | null } | null = null;
  readonly #split = divider(this.#area);
  readonly #toggle = button("Changes", "Show or hide the right panel", () => {
    this.#area.classList.toggle("open");
  });
  readonly #changes = new Map<string, ProjectPanel>();
  #shownChanges: ProjectPanel | null = null;
  #stopSelection: (() => void) | null = null;
  #stopBare: (() => void) | null = null;
  readonly #empty = el("p", { class: "no-project" });
  readonly #start: HTMLElement;
  /** The project on screen is a folder that is not a repository. */
  #bare = false;
  /** A panel for every project shown, by root: switching back finds the selection where it was left. */
  readonly #panels = new Map<string, GraphPanel>();
  /** A project with no entry shows its graph. */
  readonly #pages = new Map<string, Open>();
  #root: string | null = null;
  /** The root whose diff is shown over another project's screen. */
  #peek: string | null = null;
  #shown: GraphPanel | null = null;
  #drawn: Open | null = null;
  #restoredSelection: string | null = null;

  constructor(app: HTMLElement, host: ViewHost, sidecar: Sidecar) {
    this.#host = host;
    this.#sidecar = sidecar;
    this.#diff = new DiffStore(sidecar);
    const crumbs = el("nav", { class: "crumbs", attrs: { "aria-label": "Breadcrumb" } }, [
      button("History ›", "History ›", () => this.back()),
    ]);
    this.#over = el("div", { class: "over", attrs: { hidden: "" } }, [crumbs, this.#diffPage, this.#otherPage]);
    this.#toggle.classList.add("toggle");
    this.#summary = new PullSummary(this.#summaryPage, sidecar, {
      open: (root, number) => void this.open([`${root}?pull=${number}`]),
      close: () => {
        this.#summarized = null;
        this.#layout();
      },
    });
    this.#area.append(
      this.#graphPage,
      this.#changesPage,
      this.#summaryPage,
      this.#split.node,
      this.#over,
      this.#toggle,
    );
    this.#start = setupButtons({ host, sidecar });
    app.replaceChildren(this.#top, this.#area, this.#empty, this.#start);
    new ResizeObserver(() => this.#area.classList.toggle("narrow", this.#area.clientWidth < NARROW)).observe(
      this.#area,
    );
    mountDiff(this.#diffPage, this.#diff, {
      openFile: (uri) => void this.open([uri]),
      // A web link in a rendered file, after the view asked: the system browser, which the host asks about once more.
      openExternal: async (url) => {
        await host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
      },
    });
    // The file may have changed under the open diff. `graft.statusChanged` only says the *list* of changed files
    // moved, which an edit inside an already changed file doesn't do, so this also listens to the host's `fs.changed`.
    for (const topic of [STATUS_CHANGED, "fs.changed"]) {
      onHostEvent(host, topic, (payload) => {
        if (rootOf(payload) === this.#drawnDiff?.target.root) this.#reloadDiff();
      });
    }
    window.addEventListener("focus", () => this.#reloadDiff());
    // Before the diff's own handler, which takes `Escape` to clear a selection of lines: only then is it not "back".
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Escape" || !this.#drawnDiff || this.#diff.state.selected.size > 0) return;
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        event.preventDefault();
        event.stopPropagation();
        this.back();
      },
      { capture: true },
    );
    // Other pages: after their own handlers, and never out of a field or a dialog being filled in.
    window.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !this.#other || event.defaultPrevented) return;
      if (event.target instanceof HTMLElement && event.target.closest("input, textarea, select, dialog")) return;
      this.back();
    });
  }

  /** The project on screen. */
  get root(): string | null {
    return this.#root;
  }

  /** The active project changed, or was found. */
  show(root: string | null): void {
    if (root === this.#root && (root === null || this.#shown?.attached)) return;
    this.#keepCursor();
    this.#root = root;
    this.#peek = null;
    this.#summarized = null;
    this.#shown?.detach();
    this.#shown = null;
    this.#shownChanges?.detach();
    this.#shownChanges = null;
    this.#stopSelection?.();
    this.#stopSelection = null;
    this.#stopBare?.();
    this.#stopBare = null;
    this.#bare = false;
    this.#top.replaceChildren();
    if (root) {
      // The status item and the dock badge speak for the active project; the sidecar can't ask which one it is.
      void this.#sidecar.call("graft.activate", { root }).catch(() => {});
      let changes = this.#changes.get(root);
      if (!changes) {
        changes = new ProjectPanel(this.#host, this.#sidecar, root);
        this.#changes.set(root, changes);
      }
      changes.attach(this.#changesPage, this.#top);
      this.#shownChanges = changes;
      let panel = this.#panels.get(root);
      if (!panel) {
        panel = new GraphPanel(this.#host, this.#sidecar, root);
        this.#panels.set(root, panel);
        this.#tellFilters(panel);
      }
      const { store } = changes;
      this.#stopBare = store.subscribe((state) => this.#setBare(state.phase === "notRepo"));
      this.#bare = store.state.phase === "notRepo";
      panel.attach(this.#graphPage, {
        wip: {
          files: () => new Set(store.state.rows.map((r) => `${r.groupKey}/${r.file.path}`)).size,
          subscribe: (listener) => store.subscribe(listener),
        },
        openFile: (file, commit) => {
          const uri = diffUri(root, file, { commit });
          void this.#host.request("openers.open", { uri, preferSprout: "srctool.graft" }).catch(() => {});
        },
        blameFile: (file, commit) => void this.open([blameUri(root, file, commit)]),
        fileHistory: (file, commit) => void this.open([fileHistoryUri(root, file, commit)]),
      });
      this.#shown = panel;
      this.#stopSelection = panel.store.subscribe(() => this.#layout());
      if (this.#restoredSelection) {
        const hash = this.#restoredSelection;
        this.#restoredSelection = null;
        void this.#select(panel, hash);
      }
    }
    void this.#render();
  }

  /** Shows the first of `uris` that is a page of this view; false when none is, so the next opener gets it. */
  async open(uris: string[]): Promise<boolean> {
    for (const uri of uris) {
      const route = routeOf(uri);
      if (!route) continue;
      if ("review" in route) {
        const changes = this.#shownChanges;
        if (!changes || route.root !== this.#root) continue;
        this.#pages.delete(route.root);
        void this.#shown?.store.select(null);
        await this.#render();
        const first = await changes.store.review(route.review);
        if (first) changes.openDiff(first);
        return true;
      }
      this.#keepCursor();
      const { page } = route;
      if (page.kind === "graph") this.#pages.delete(route.root);
      else this.#pages.set(route.root, page.kind === "diff" ? { target: page.target, cursor: 0 } : { page });
      this.#peek = route.root === this.#root ? null : route.root;
      await this.#render();
      if (page.kind === "agents") {
        const { store } = this.#panel(route.root, page) as ReturnType<typeof agentsPage>;
        if (page.add) store.add(true);
        else store.pick(page.pick);
      }
      return true;
    }
    return false;
  }

  /** A ref picked in the left panel: the graph comes back, with the ref's commit selected. */
  async reveal(root: string, hash: string): Promise<void> {
    if (root !== this.#root) return;
    this.#summarized = null;
    this.#pages.delete(root);
    this.#peek = null;
    await this.#render();
    if (this.#shown) await this.#select(this.#shown, hash);
  }

  /** A pull request picked in the left panel: its summary in the right panel, the centre as it was. */
  summarize(root: string, number: number): void {
    if (root !== this.#root) return;
    this.#summarized = { number, selected: this.#shown?.store.selectedRow()?.hash ?? null };
    this.#area.classList.add("open");
    void this.#summary.show(root, number);
    this.#layout();
  }

  /** The left panel soloed or hid refs, or asks what is set. */
  filter(filter: Filter): void {
    const panel = this.#panels.get(filter.root);
    if (!panel) return;
    if ("solo" in filter) void panel.store.setFilters({ solo: filter.solo, hidden: filter.hidden });
    else this.#publishFilters(panel);
  }

  #publishFilters(panel: GraphPanel): void {
    const { solo, hidden } = panel.store.state.filters;
    publishRefsState(this.#host, { root: panel.root, solo: [...solo], hidden: [...hidden] });
  }

  /** Now, and whenever its solo or hidden refs change, from the left panel or from the graph's own list. */
  #tellFilters(panel: GraphPanel): void {
    let told = panel.store.state.filters;
    panel.store.subscribe(({ filters }) => {
      if (filters === told) return;
      const changed = filters.solo !== told.solo || filters.hidden !== told.hidden;
      told = filters;
      if (changed) this.#publishFilters(panel);
    });
    this.#publishFilters(panel);
  }

  /** Back to the graph of the project on screen. */
  back(): void {
    const focused = document.hasFocus();
    if (this.#peek) this.#pages.delete(this.#peek);
    if (this.#root) this.#pages.delete(this.#root);
    this.#peek = null;
    void this.#render();
    if (focused) this.#graphPage.querySelector<HTMLElement>("[role=listbox]")?.focus();
  }

  look(): void {
    this.#shown?.look();
    this.#shownChanges?.look();
    this.#other?.look(500);
    this.#reloadDiff();
    if (this.#summarized) this.#summary.look();
  }

  save(): SavedState {
    this.#keepCursor();
    return {
      selected: this.#shown?.store.selectedRow()?.hash ?? null,
      mode: this.#diff.state.mode,
      views: this.#diff.views,
      right: this.#split.width(),
      columns: { ...columnSizes },
      pages: [...this.#pages],
    };
  }

  async restore(state: SavedState): Promise<void> {
    if (state.mode) this.#diff.setMode(state.mode);
    this.#diff.restoreViews(state.views);
    if (state.right) this.#split.set(state.right);
    Object.assign(columnSizes, state.columns);
    // What was opened since the frame loaded is newer than what was saved.
    for (const [root, open] of state.pages ?? []) if (!this.#pages.has(root)) this.#pages.set(root, open);
    if (state.selected) {
      if (this.#shown) await this.#select(this.#shown, state.selected);
      else this.#restoredSelection = state.selected;
    }
    await this.#render();
  }

  /** The first window may not be loaded yet, so this waits for it. */
  async #select(panel: GraphPanel, hash: string): Promise<void> {
    for (let i = 0; i < 50 && panel.store.state.phase === "loading"; i++) await new Promise((r) => setTimeout(r, 20));
    await panel.store.reveal(hash);
  }

  /** Which parts show, from the page on screen and the selected commit. */
  #layout(open: Open | null = this.#drawn): void {
    const kind = !open ? "graph" : "target" in open ? "diff" : open.page.kind;
    if (this.#summarized && this.#summarized.selected !== (this.#shown?.store.selectedRow()?.hash ?? null)) {
      this.#summarized = null;
    }
    const right =
      this.#root === null
        ? null
        : rightPanel(kind, this.#shown?.store.state.selected ?? null, this.#summarized !== null);
    this.#area.dataset.page = kind;
    this.#area.dataset.right = right ?? "none";
    this.#toggle.textContent = right === "changes" ? "Changes" : "Details";
  }

  get #drawnDiff(): OpenDiff | null {
    return this.#drawn && "target" in this.#drawn ? this.#drawn : null;
  }

  #keepCursor(): void {
    const diff = this.#drawnDiff;
    if (diff) diff.cursor = this.#diff.state.cursor;
  }

  #reloadDiff(): void {
    if (this.#drawnDiff && this.#diff.state.phase === "ready") void this.#diff.reload();
  }

  #panel(root: string, page: Exclude<Page, { kind: "graph" } | { kind: "diff" }>): Panel {
    const file = "file" in page ? `${page.file.rev}|${page.file.pathB64 ?? page.file.path}` : "";
    const key = `${root}|${page.kind}|${"number" in page ? page.number : file}`;
    let panel = this.#others.get(key);
    if (panel) return panel;
    const host = this.#host;
    const sidecar = this.#sidecar;
    const openExternal = (url: string) => {
      host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
    };
    switch (page.kind) {
      case "pull":
        panel = new PullPanel(host, sidecar, root, page.number, {
          openExternal,
          openIssue: (number) => void this.open([`${root}?issue=${number}`]),
        });
        break;
      case "issue":
        panel = new IssuePanel(host, sidecar, root, page.number, { openExternal });
        break;
      case "work":
        panel = new WorkPanel(host, sidecar, () => root);
        break;
      case "blame":
        panel = blamePage(host, sidecar, page.file, {
          open: (uri) => void this.open([uri]),
          reveal: (hash) => void this.reveal(root, hash),
        });
        break;
      case "fileHistory":
        panel = fileHistoryPage(host, sidecar, page.file, (uri) => void this.open([uri]));
        break;
      case "bisect":
        panel = bisectPage(host, sidecar, root);
        break;
      case "projects":
        panel = projectsPage(host, sidecar, root, (uri) => void this.open([uri]));
        break;
      case "stacks":
        panel = stacksPage(host, sidecar, root, (uri) => void this.open([uri]));
        break;
      case "pipelines":
        panel = pipelinesPage(host, sidecar, root, (uri) => void this.open([uri]));
        break;
      default:
        panel = {
          pulls: pullsPage,
          issues: issuesPage,
          history: historyPage,
          reflog: reflogPage,
          repos: reposPage,
          compare: comparePage,
          agents: agentsPage,
        }[page.kind](host, sidecar, root);
    }
    this.#others.set(key, panel);
    return panel;
  }

  #setBare(bare: boolean): void {
    if (bare === this.#bare) return;
    this.#bare = bare;
    void this.#render();
  }

  #create(): void {
    const panel = this.#shown;
    this.#shownChanges?.create(() => void panel?.store.load());
  }

  async #render(): Promise<void> {
    const root = this.#peek ?? this.#root;
    const open = (root && this.#pages.get(root)) || null;
    this.#over.hidden = !open;
    const none = open === null && this.#root === null;
    const bare = open === null && this.#bare;
    this.#empty.textContent = bare
      ? "This folder isn't a Git repository."
      : "No project is open. Open a folder to see its history.";
    this.#empty.hidden = !none && !bare;
    this.#start.hidden = !none && !bare;
    this.#start.replaceChildren(
      ...(bare
        ? [button("New repository…", "New repository", () => this.#create())]
        : setupButtons({ host: this.#host, sidecar: this.#sidecar }).children),
    );
    this.#area.hidden = none || bare;
    this.#top.hidden = bare;
    this.#layout(open);
    this.#diffPage.hidden = !!open && !("target" in open);
    this.#otherPage.hidden = !open || "target" in open;
    if (open === this.#drawn) return;
    this.#drawn = open;
    this.#other?.detach();
    this.#other = null;
    if (!open) return;
    if ("target" in open) return this.#diff.show(open.target, open.cursor);
    this.#other = this.#panel(root as string, open.page);
    // A fresh element for each page: what one panel drew is never seen under another.
    // The class the view's own page gives its root, which its styles go by.
    const element = el("div", { class: open.page.kind === "issue" ? "pull issue" : open.page.kind });
    this.#otherPage.replaceChildren(element);
    this.#other.attach(element);
  }
}
