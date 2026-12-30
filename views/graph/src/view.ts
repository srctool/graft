// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The graph view's DOM: the history on a canvas with a list of the visible rows over it, and the details pane.
 *
 * The canvas is what is seen. Over it sits a `listbox` (the scroller) whose options are the rows in view, each at
 * the place its row is drawn, with the same text in a transparent color: the list is what the keyboard,
 * pointer and screen readers use, and it can't disagree with the picture because both come from the same rows.
 */

import type { BranchesResult, CommitFile, DetailsResult, Rewrite } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import type { Actions } from "./actions.ts";
import { columnHandles } from "./column-handles.ts";
import { draw, readTheme } from "./draw.ts";
import {
  chipsOf,
  countsText,
  fileLabel,
  personText,
  rowLabel,
  shortHash,
  signatureText,
  statusLetter,
  timeOf,
} from "./format.ts";
import { columnsOf, laneX, ROW_H, rowAtY, scrollToShow, visibleRange } from "./geometry.ts";
import { refList } from "./ref-list.ts";
import { filterOf, type GraphStore, type Problem, type State } from "./store.ts";
import { mountToolbar } from "./toolbar.ts";

const HEADINGS = {
  refs: "Branch / tag",
  graph: "Graph",
  message: "Commit message",
  author: "Author",
  date: "Date",
  hash: "SHA",
} as const;

/** The working tree's changes, for the row above the history. */
export interface Wip {
  files(): number;
  subscribe(listener: () => void): () => void;
}

export interface GraphHooks {
  wip?: Wip;
  /** A changed file of the commit on screen was chosen. */
  openFile?: (file: CommitFile, commit: string) => void;
  blameFile?: (file: CommitFile, commit: string) => void;
  fileHistory?: (file: CommitFile, commit: string) => void;
}

/** `page` is how many rows fit; `dispose` stops drawing and listening (the store, and what it holds, stay). */
function rewriteText({ branch, was, now, dropped }: Rewrite): string {
  const commits = dropped === 1 ? "1 commit" : `${dropped} commits`;
  const lost = now === null ? `${commits} only it had` : `${commits} no longer on it`;
  return `${branch} was ${now === null ? "deleted" : "rewritten"} outside Graft (was ${was.slice(0, 7)}, ${lost}).`;
}

export function mountGraph(
  app: HTMLElement,
  store: GraphStore,
  branches?: () => Promise<BranchesResult>,
  showReflog?: () => void,
  compare?: () => void,
  actions?: Actions,
  hooks: GraphHooks = {},
): { page: () => number; dispose: () => void } {
  const bar = el("div", { class: "graph-bar" });
  const banner = el("div", { class: "rewrites" });
  let announced: readonly unknown[] = [];
  const announce = (state: State) => {
    const { rewrites, rewriteProblem } = state;
    if (announced[0] === rewrites && announced[1] === rewriteProblem) return;
    announced = [rewrites, rewriteProblem];
    banner.replaceChildren(
      ...(rewriteProblem
        ? [el("p", { class: "rewrite", text: `${rewriteProblem.message} (${rewriteProblem.code})` })]
        : []),
      ...state.rewrites.map((r) => {
        const actions = [
          ...(showReflog ? [button("Show", `Show ${r.branch} in the reflog`, showReflog)] : []),
          button("Restore", `Restore ${r.branch}`, () => void store.restoreRewrite(r)),
          button("Dismiss", `Dismiss the notice about ${r.branch}`, () => void store.dismissRewrite(r.branch)),
        ];
        return el("div", { class: "rewrite", attrs: { role: "alert" } }, [
          el("span", { text: rewriteText(r) }),
          ...actions,
        ]);
      }),
    );
  };
  const status = el("div", { class: "status", attrs: { role: "status" } });
  const canvas = el("canvas", { attrs: { "aria-hidden": "true" } });
  const spacer = el("div", { class: "spacer" });
  const scroller = el("div", {
    class: "scroller",
    attrs: { role: "listbox", tabindex: "0", "aria-label": "Commits", "aria-orientation": "vertical" },
  });
  scroller.append(spacer);
  const refs = refList();
  const viewport = el("div", { class: "viewport" }, [canvas, scroller, refs.node]);
  const wip = el("button", { class: "wip", attrs: { type: "button", hidden: "" } });
  const showWip = () => {
    const files = hooks.wip?.files() ?? 0;
    wip.hidden = files === 0;
    wip.textContent = `Uncommitted changes (${files} ${files === 1 ? "file" : "files"})`;
    wip.setAttribute("aria-pressed", String(store.state.selected === null));
  };
  const selectWip = () => void store.select(null);
  wip.addEventListener("click", selectWip);
  // The column names are for the eyes only: a row's label already says what each part is.
  const headings = (["refs", "graph", "message", "author", "date", "hash"] as const).map((key) => ({
    key,
    node: el("span", { class: `col-${key}`, text: HEADINGS[key], attrs: { "aria-hidden": "true" } }),
  }));
  const handles = columnHandles(() => schedule());
  const header = el("div", { class: "history-head" }, [...headings.map((h) => h.node), ...handles.nodes]);
  const history = el("section", { class: "history", attrs: { "aria-label": "History" } }, [
    bar,
    banner,
    status,
    header,
    wip,
    viewport,
  ]);
  const aside = el("aside", { class: "details", attrs: { "aria-label": "Commit details" } });
  app.replaceChildren(history, aside);

  const ctx = canvas.getContext("2d");
  const options = new Map<number, HTMLElement>();
  let cssW = 0;
  let cssH = 0;
  let shownDetails: unknown = null;
  let lastSelected: number | null = null;
  let scheduled = false;

  const page = () => Math.max(1, Math.floor(cssH / ROW_H));

  function resize(): void {
    const dpr = window.devicePixelRatio || 1;
    cssW = scroller.clientWidth;
    cssH = scroller.clientHeight;
    canvas.style.width = `${cssW}px`;
    canvas.style.height = `${cssH}px`;
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    ctx?.setTransform(dpr, 0, 0, dpr, 0, 0);
    schedule();
  }

  function schedule(): void {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => {
      scheduled = false;
      render();
    });
  }

  function render(): void {
    const state = store.state;
    showWip();
    placeColumns(state);
    renderStatus(state);
    announce(state);
    spacer.style.height = `${state.total * ROW_H}px`;
    const range = visibleRange(scroller.scrollTop, cssH, state.total);
    // Drop the options of rows that left the view, add those that entered.
    for (const [index, node] of options) {
      if (!range || index < range.first || index > range.last) {
        node.remove();
        options.delete(index);
      }
    }
    if (range) {
      void store.ensure(range);
      for (let i = range.first; i <= range.last; i++) {
        const row = store.row(i);
        let node = options.get(i);
        if (!row) {
          node?.remove();
          options.delete(i);
          continue;
        }
        if (!node) {
          node = el("div", { class: "option", attrs: { role: "option", id: `commit-${i}` } });
          node.style.top = `${i * ROW_H}px`;
          node.addEventListener("click", (event) => {
            scroller.focus();
            if (event.ctrlKey || event.metaKey) return store.mark(i);
            store.clearMarks();
            void store.select(i);
          });
          spacer.append(node);
          options.set(i, node);
        }
        const label = rowLabel(row, state.pulls, state.checks.get(row.hash));
        // What the columns cut short is read in full on hover.
        const refs = chipsOf(row.refs, state.pulls).map((c) => c.text);
        node.title = [refs.join(", "), row.subject].filter(Boolean).join("\n");
        if (node.getAttribute("aria-label") !== label) {
          node.setAttribute("aria-label", label);
          node.textContent = label;
        }
        node.setAttribute("aria-posinset", String(i + 1));
        node.setAttribute("aria-setsize", String(state.total));
        node.setAttribute("aria-selected", String(i === state.selected));
        node.classList.toggle("marked", state.marked.has(row.hash));
      }
    }
    if (state.selected !== null && options.has(state.selected)) {
      scroller.setAttribute("aria-activedescendant", `commit-${state.selected}`);
    } else {
      scroller.removeAttribute("aria-activedescendant");
    }
    if (ctx && range && cssW > 0) {
      draw(ctx, store, readTheme(document.documentElement), {
        width: cssW,
        height: cssH,
        scrollTop: scroller.scrollTop,
        range,
        selected: state.selected,
        focused: document.activeElement === scroller,
      });
    } else if (ctx) {
      ctx.clearRect(0, 0, cssW, cssH);
    }
    actions?.show(state.details.phase === "ready" ? store.picked() : []);
    if (state.details !== shownDetails) {
      shownDetails = state.details;
      renderDetails(state);
    }
  }

  function placeColumns(state: State): void {
    const columns = columnsOf(cssW, state.widest);
    for (const { key, node } of headings) {
      const span = columns[key];
      node.hidden = span === null;
      if (!span) continue;
      node.style.left = `${span.x}px`;
      node.style.width = `${span.w}px`;
    }
    handles.place(columns);
    header.hidden = state.total === 0;
    // The working tree's row lines up with the first lane and the messages.
    wip.style.setProperty("--wip-ring", `${columns.graph.x + laneX(0) - 6}px`);
    wip.style.setProperty("--wip-text", `${columns.message.x + 8}px`);
  }

  function renderStatus(state: State): void {
    status.replaceChildren();
    status.hidden = false;
    if (state.phase === "loading") {
      status.textContent = "Loading history…";
    } else if (state.phase === "failed" && state.failure) {
      status.append(problemBlock("The history couldn't be read.", state.failure, () => void store.load()));
    } else if (state.total === 0) {
      status.textContent = filterOf(state.filters)
        ? "No commits match these filters."
        : "No commits yet. Make the first commit and it shows here.";
    } else {
      status.hidden = true;
    }
  }

  function problemBlock(title: string, problem: Problem, retry: () => void): HTMLElement {
    const block = el("div", { class: "problem", attrs: { role: "alert" } }, [
      el("p", { text: `${title} ${problem.message}` }),
      el("p", { class: "code", text: problem.code }),
    ]);
    if (problem.detail) {
      block.append(el("details", {}, [el("summary", { text: "Show output" }), el("pre", { text: problem.detail })]));
    }
    block.append(button("Retry", "Retry", retry));
    return block;
  }

  function renderDetails(state: State): void {
    const d = state.details;
    aside.replaceChildren();
    if (d.phase === "none") {
      aside.append(el("p", { class: "hint", text: state.total > 0 ? "Select a commit to see its details." : "" }));
    } else if (d.phase === "loading") {
      aside.append(el("p", { class: "hint", text: `Loading ${shortHash(d.hash)}…` }));
    } else if (d.phase === "failed") {
      aside.append(problemBlock("The commit couldn't be read.", d.problem, () => void store.retryDetails()));
    } else {
      if (actions) aside.append(actions.node);
      aside.append(...detailsNodes(d.commit, hooks));
    }
  }

  // The names a row's cell cuts short, all of them while the pointer is on it.
  function pointedRefs(event: PointerEvent): void {
    const box = scroller.getBoundingClientRect();
    const index = rowAtY(event.clientY - box.top, scroller.scrollTop, store.state.total);
    const row = index === null ? undefined : store.row(index);
    const width = columnsOf(cssW, store.state.widest).refs.w;
    if (index === null || !row || event.clientX - box.left >= width) {
      refs.hide();
      return;
    }
    const chips = chipsOf(row.refs, store.state.pulls);
    const [only] = chips;
    // One name that fits is read where it is.
    if (!only || (chips.length === 1 && !cut(only.text, width))) {
      refs.hide();
      return;
    }
    refs.show(index, chips, row.color, index * ROW_H - scroller.scrollTop, cssH);
  }

  function cut(name: string, width: number): boolean {
    if (!ctx) return false;
    ctx.font = "600 12px system-ui, sans-serif";
    // The cell's padding, the chip's own, and room for a checks or tag mark.
    return ctx.measureText(name).width > width - 34;
  }

  scroller.addEventListener("pointermove", pointedRefs);
  scroller.addEventListener("pointerleave", (event) => {
    if (!refs.node.contains(event.relatedTarget as Node | null)) refs.hide();
  });
  refs.node.addEventListener("pointerleave", () => refs.hide());
  // The list lies over the rows, so it passes their click and wheel on.
  refs.node.addEventListener("click", () => {
    const index = refs.row();
    if (index === null) return;
    scroller.focus();
    store.clearMarks();
    void store.select(index);
  });
  refs.node.addEventListener("wheel", (event) => {
    scroller.scrollTop += event.deltaY;
  });

  // Input.
  scroller.addEventListener(
    "scroll",
    () => {
      refs.hide();
      schedule();
    },
    { passive: true },
  );
  scroller.addEventListener("focus", schedule);
  scroller.addEventListener("blur", schedule);
  scroller.addEventListener("keydown", (event) => {
    const moves: Record<string, Parameters<GraphStore["move"]>[0]> = {
      ArrowDown: "next",
      ArrowUp: "previous",
      PageDown: "pageDown",
      PageUp: "pageUp",
      Home: "first",
      End: "last",
    };
    const move = moves[event.key];
    if (!move || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    // Above the first commit is the WIP row, when there is one.
    if (move === "previous" && store.state.selected === 0 && !wip.hidden) {
      selectWip();
      wip.focus();
      return;
    }
    void store.move(move);
  });
  wip.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowDown") return;
    event.preventDefault();
    scroller.focus();
    void store.move("first");
  });
  const stopWip = hooks.wip?.subscribe(schedule);
  const observer = new ResizeObserver(resize);
  observer.observe(scroller);

  let listed = -1;
  const unsubscribe = store.subscribe((state) => {
    // A reload can put another commit in the row the list is for.
    if (state.total !== listed) refs.hide();
    listed = state.total;
    // A selection moved by the keyboard scrolls into view, in the same frame as it is drawn.
    if (state.selected !== null && state.selected !== lastSelected) {
      scroller.scrollTop = scrollToShow(state.selected, scroller.scrollTop, cssH);
    }
    lastSelected = state.selected;
    schedule();
  });
  const stopBar = branches ? mountToolbar(bar, store, branches, compare) : undefined;
  resize();
  return {
    page,
    dispose: () => {
      observer.disconnect();
      unsubscribe();
      stopBar?.();
      stopWip?.();
    },
  };
}

function section(title: string, ...nodes: Node[]): HTMLElement {
  return el("section", { class: "block" }, [el("h3", { text: title }), ...nodes]);
}

function detailsNodes(c: DetailsResult, hooks: GraphHooks): HTMLElement[] {
  const { openFile, blameFile, fileHistory } = hooks;
  const out: HTMLElement[] = [];
  const body = c.message.startsWith(c.subject) ? c.message.slice(c.subject.length).replace(/^\n+/, "") : c.message;
  out.push(el("h2", { class: "subject", text: c.subject || "(no message)" }));
  if (body.trim() !== "") out.push(el("pre", { class: "message", text: body.trimEnd() }));

  const people = el("dl", { class: "facts" });
  const fact = (term: string, value: string) => people.append(el("dt", { text: term }), el("dd", { text: value }));
  fact("Author", `${personText(c.author)}, ${timeOf(c.author.time, c.author.offsetMinutes)}`);
  if (
    c.committer.name !== c.author.name ||
    c.committer.email !== c.author.email ||
    c.committer.time !== c.author.time
  ) {
    fact("Committer", `${personText(c.committer)}, ${timeOf(c.committer.time, c.committer.offsetMinutes)}`);
  }
  fact("Commit", c.id);
  fact("Parents", c.parents.length === 0 ? "none (a root commit)" : c.parents.map(shortHash).join(", "));
  const signature = signatureText(c.signature);
  if (signature) fact("Signature", signature);
  out.push(people);

  if (c.trailers.length > 0) {
    const dl = el("dl", { class: "facts" });
    for (const t of c.trailers) dl.append(el("dt", { text: t.key }), el("dd", { text: t.value }));
    out.push(section("Trailers", dl));
  }

  const list = el("ul", { class: "files", attrs: { "aria-label": "Changed files" } });
  for (const f of c.files) {
    const li = el("li", { attrs: { "aria-label": fileLabel(f) } }, [
      el("span", { class: `letter s-${f.status}`, text: statusLetter(f.status), attrs: { "aria-hidden": "true" } }),
      el("span", {
        class: "path",
        text: f.oldPath ? `${f.oldPath} → ${f.path}` : f.path,
        attrs: { "aria-hidden": "true" },
      }),
      el("span", { class: "counts", text: countsText(f), attrs: { "aria-hidden": "true" } }),
    ]);
    if (openFile) {
      const open = el("button", { class: "file", attrs: { type: "button", "aria-label": `Open ${f.path}` } });
      open.append(...li.childNodes);
      open.addEventListener("click", () => openFile(f, c.id));
      li.append(open);
    }
    if (!f.submodule) {
      const act = (text: string, label: string, run: () => void) => {
        const b = button(text, label, run);
        b.className = "trace";
        li.append(b);
      };
      // A deleted file has no lines to blame at this commit.
      if (blameFile && f.status !== "deleted") act("Blame", `Blame ${f.path}`, () => blameFile(f, c.id));
      if (fileHistory) act("History", `History of ${f.path}`, () => fileHistory(f, c.id));
    }
    list.append(li);
  }
  out.push(
    section(
      c.files.length === 1 ? "1 changed file" : `${c.files.length} changed files`,
      c.files.length === 0 ? el("p", { class: "hint", text: "No file changes (an empty or merge commit)." }) : list,
    ),
  );
  return out;
}
