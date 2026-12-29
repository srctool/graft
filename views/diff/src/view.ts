// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The diff view's DOM. It draws the store's state and sends keys and clicks back as store calls. */

import {
  blameUri,
  button,
  createMarkdownPane,
  type DiffRow,
  describe,
  el,
  fileHistoryUri,
  hunkIds,
  lineCells,
  oldSide,
  rowIds,
  sideName,
} from "@srctool/graft-shared";
import { actionOf, type DiffStore, type Problem, type State } from "./store.ts";

const PAGE = 10;
const rowId = (index: number) => `diff-row-${index}`;

const SIDE_LABEL: Record<string, string> = { worktree: "Unstaged changes", index: "Staged changes" };

export interface DiffHooks {
  /** Opens a link from a rendered file in the system browser. The view has already asked the user. */
  openExternal?(url: string): Promise<void>;
  /** Opens the file's blame or history; without it there are no buttons for them. */
  openFile?(uri: string): void;
}

/** Draws the store into `host` and keeps drawing as it changes. Returns a function that stops it. */
export function mountDiff(host: HTMLElement, store: DiffStore, hooks: DiffHooks = {}): () => void {
  const title = el("span", { class: "title" });
  const sideChip = el("span", { class: "chip" });
  const unified = button("Unified", "Unified view", () => store.setMode("unified"));
  const split = button("Side by side", "Side by side view", () => store.setMode("split"));
  const modes = el("div", { class: "modes", attrs: { role: "group", "aria-label": "Layout" } }, [unified, split]);
  const showDiff = button("Diff", "Show the changes as a diff", () => void store.setView("diff"));
  const showPreview = button("Preview", "Show the file rendered", () => void store.setView("preview"));
  const showChanges = button("Changes", "Mark what changed in the rendered file", () => store.setView("changes"));
  const views = el("div", { class: "modes views", attrs: { role: "group", "aria-label": "Show as" } }, [
    showDiff,
    showPreview,
    showChanges,
  ]);
  const blame = button("Blame", "Who last changed each line", () => {
    const target = store.state.target;
    if (!target) return;
    const rev = typeof target.side === "string" ? "worktree" : target.side.commit;
    hooks.openFile?.(blameUri(target.root, target, rev));
  });
  const past = button("File history", "The commits that changed this file", () => {
    const target = store.state.target;
    if (!target) return;
    const rev = typeof target.side === "string" ? "HEAD" : target.side.commit;
    hooks.openFile?.(fileHistoryUri(target.root, target, rev));
  });
  const act = button("Stage", "Stage", () => void store.apply());
  const stash = button("Stash", "Stash the picked lines or the hunk", () => void store.stash());
  const unshelve = button("Unshelve", "Unshelve the picked lines or the hunk", () => void store.unshelve(true));
  const reapply = button("Apply", "Apply the picked lines or the hunk", () => void store.unshelve(false));
  const clear = button("Clear selection", "Clear selection", () => store.clearSelection());
  const bar = el("div", { class: "diffbar", attrs: { role: "toolbar", "aria-label": "Diff" } }, [
    title,
    sideChip,
    views,
    modes,
    blame,
    past,
    act,
    stash,
    unshelve,
    reapply,
    clear,
  ]);
  const problem = el("div", { class: "problem-slot" });
  const list = el("div", {
    class: "list",
    attrs: {
      role: "listbox",
      tabindex: "0",
      "aria-label": "Changes in the file",
      "aria-multiselectable": "true",
    },
  });
  const preview = el("div", {
    class: "preview",
    attrs: { tabindex: "0", role: "document", "aria-label": "Rendered file", hidden: "" },
  });
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  host.replaceChildren(bar, problem, list, preview, status);

  // Mod+Alt+M switches between Diff and Preview wherever the focus is in the view.
  host.ownerDocument.addEventListener("keydown", (event) => {
    if ((event.metaKey || event.ctrlKey) && event.altKey && event.key.toLowerCase() === "m") {
      if (store.previewable) void store.cycleView();
      event.preventDefault();
    }
  });

  const pane = createMarkdownPane({
    ...store.reads,
    ...(hooks.openExternal ? { openExternal: hooks.openExternal } : {}),
  });

  list.addEventListener("keydown", (event) => {
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.altKey && event.key.toLowerCase() === "d") {
      store.setMode(store.state.mode === "unified" ? "split" : "unified");
      event.preventDefault();
      return;
    }
    if (mod || event.altKey) return;
    let handled = true;
    switch (event.key) {
      case "ArrowDown":
        store.move("next");
        break;
      case "ArrowUp":
        store.move("previous");
        break;
      case "PageDown":
        store.move("next", PAGE);
        break;
      case "PageUp":
        store.move("previous", PAGE);
        break;
      case "Home":
        store.move("first");
        break;
      case "End":
        store.move("last");
        break;
      case "F7":
        store.moveHunk(event.shiftKey ? -1 : 1);
        break;
      case " ":
        store.toggleSelect();
        break;
      case "Enter":
        void store.apply();
        break;
      case "Escape":
        store.clearSelection();
        break;
      default:
        handled = false;
    }
    if (handled) event.preventDefault();
  });

  function showProblem(p: Problem, retry: (() => void) | null, dismiss: (() => void) | null): HTMLElement {
    const output = el("pre", { class: "output", text: p.detail ?? "", attrs: { hidden: "" } });
    const actions = el("div", { class: "actions" });
    if (retry) actions.append(button("Retry", "Retry", retry));
    if (p.detail) {
      const show = button("Show output", "Show output", () => {
        const hidden = output.toggleAttribute("hidden");
        show.textContent = hidden ? "Show output" : "Hide output";
      });
      actions.append(show);
    }
    if (dismiss) actions.append(button("Dismiss", "Dismiss", dismiss));
    return el("div", { class: "problem", attrs: { role: "alert" } }, [
      el("p", { text: p.message }),
      el("p", { class: "code", text: p.code }),
      actions,
      output,
    ]);
  }

  function rowNode(row: DiffRow, index: number, state: State): HTMLElement {
    const ids = rowIds(row);
    const picked = ids.length > 0 && ids.every((id) => state.selected.has(id));
    const attrs: Record<string, string> = {
      id: rowId(index),
      role: "option",
      "aria-selected": String(picked),
      "aria-label": describe(row),
    };
    const classes = ["row", row.kind, index === state.cursor ? "active" : "", picked ? "picked" : ""];
    if (row.kind === "hunk") {
      const action = actionOf(state.target);
      const header = el("div", { class: classes.filter(Boolean).join(" "), attrs }, [
        el("span", { class: "head", text: row.hunk.header }),
      ]);
      if (action && hunkIds(row.hunk).length > 0) {
        // Mouse only: Enter on the hunk does the same.
        const b = el("button", {
          class: "hunk-act",
          text: `${action.verb} hunk`,
          attrs: { type: "button", tabindex: "-1", "aria-hidden": "true" },
        });
        b.addEventListener("click", (event) => {
          event.stopPropagation();
          void store.applyHunk(row.hunk);
        });
        header.append(b);
      }
      header.addEventListener("click", () => {
        store.setCursor(index);
        list.focus();
      });
      return header;
    }
    const body = lineCells(row, state.mode);
    const node = el("div", { class: classes.filter(Boolean).join(" "), attrs }, body);
    node.addEventListener("click", () => {
      store.setCursor(index);
      store.toggleSelect(index);
      list.focus();
    });
    return node;
  }

  let drawnPreview: unknown = null;
  let drawnOld: string | null | undefined;

  function renderPreview(state: State): void {
    const p = state.preview;
    // In Changes the old version comes from the diff; `null` when the file moved on between the two reads.
    const marking = state.view === "changes" && store.markable && p.phase === "ready";
    const old = marking ? oldSide(p.text, state.result?.hunks ?? []) : undefined;
    if (drawnPreview === p && drawnOld === old) return;
    drawnPreview = p;
    drawnOld = old;
    if (p.phase === "ready" && state.target) {
      const note =
        old === null
          ? "The file changed while it was read, so its changes can't be marked. Reload to try again."
          : p.note;
      const key = `${state.target.root} ${JSON.stringify(state.target.side)}`;
      pane.show({ key, path: state.target.path, text: p.text, old: old ?? undefined, note });
      if (pane.element.parentNode !== preview) preview.replaceChildren(pane.element);
    } else if (p.phase === "loading" || p.phase === "idle") {
      preview.replaceChildren(el("p", { class: "empty", text: "Reading the file…" }));
    } else if (p.problem) {
      const why =
        p.phase === "unavailable" ? `${p.problem.message} Switch to Diff to see what changed.` : p.problem.message;
      preview.replaceChildren(
        showProblem({ ...p.problem, message: why }, p.phase === "failed" ? () => void store.reload() : null, null),
      );
    }
  }

  let drawn: { phase: string; rows: unknown; cursor: number; selected: unknown; failure: unknown } | null = null;
  let shownError: unknown = null;

  function render(state: State): void {
    const action = actionOf(state.target);
    title.textContent = state.target ? state.target.path : "";
    const sideText = state.target
      ? (SIDE_LABEL[sideName(state.target.side)] ?? `Commit ${sideName(state.target.side).slice(0, 7)}`)
      : "";
    sideChip.textContent = sideText;
    const canPreview = store.previewable;
    const showing = canPreview && state.view !== "diff";
    // A file with nothing to mark against shows the Preview, whatever the repository last chose.
    const marking = showing && state.view === "changes" && store.markable;
    views.hidden = !canPreview;
    showDiff.setAttribute("aria-pressed", String(!showing));
    showPreview.setAttribute("aria-pressed", String(showing && !marking));
    showChanges.hidden = !store.markable;
    showChanges.setAttribute("aria-pressed", String(marking));
    // The diff's own controls belong to the diff.
    modes.hidden = showing;
    list.hidden = showing;
    preview.hidden = !showing;
    unified.setAttribute("aria-pressed", String(state.mode === "unified"));
    split.setAttribute("aria-pressed", String(state.mode === "split"));
    const count = state.selected.size;
    act.hidden = showing || action === null || state.rows.length === 0;
    clear.hidden = showing || count === 0;
    stash.hidden = act.hidden || state.target?.side !== "worktree";
    stash.disabled = state.busy;
    unshelve.hidden = reapply.hidden = showing || !state.target?.shelf || state.rows.length === 0;
    unshelve.disabled = reapply.disabled = state.busy;
    act.disabled = state.busy || state.rows.length === 0;
    if (action) {
      const text = count > 0 ? `${action.verb} ${count} ${count === 1 ? "line" : "lines"}` : `${action.verb} hunk`;
      act.textContent = text;
      act.setAttribute("aria-label", text);
    }
    if (shownError !== state.actionError) {
      shownError = state.actionError;
      problem.replaceChildren(
        ...(state.actionError ? [showProblem(state.actionError, null, () => store.dismissActionError())] : []),
      );
    }
    list.setAttribute("aria-busy", String(state.busy || state.phase === "loading"));
    status.textContent = state.notice ?? "";
    if (showing) renderPreview(state);

    if (
      drawn &&
      drawn.phase === state.phase &&
      drawn.rows === state.rows &&
      drawn.cursor === state.cursor &&
      drawn.selected === state.selected &&
      drawn.failure === state.failure
    ) {
      return;
    }
    drawn = {
      phase: state.phase,
      rows: state.rows,
      cursor: state.cursor,
      selected: state.selected,
      failure: state.failure,
    };
    list.removeAttribute("aria-activedescendant");
    list.classList.toggle("split", state.mode === "split");

    if (state.phase === "idle") {
      list.replaceChildren(el("p", { class: "empty", text: "No file is open. Pick a changed file to see its diff." }));
    } else if (state.phase === "loading") {
      list.replaceChildren(
        ...Array.from({ length: 6 }, () =>
          el("div", { class: "row skeleton", attrs: { "aria-hidden": "true" } }, [el("span", { class: "bar" })]),
        ),
      );
    } else if (state.phase === "failed" && state.failure) {
      list.replaceChildren(showProblem(state.failure, () => void store.reload(), null));
    } else if (state.result?.binary) {
      list.replaceChildren(
        el("p", { class: "empty", text: "This is a binary file, so there is no text diff to show." }),
      );
    } else if (state.result?.tooLarge) {
      list.replaceChildren(
        el("p", { class: "empty", text: "This diff is over 20,000 lines, so it isn't shown here." }),
      );
    } else if (state.rows.length === 0 && state.target?.untracked && state.target.side === "worktree") {
      list.replaceChildren(
        el("p", {
          class: "empty",
          text: "Git doesn't track this file yet, so there is no diff. Stage it to add it, then review it under Staged changes.",
        }),
        button("Stage file", "Stage file", () => void store.stageFile()),
      );
    } else if (state.rows.length === 0) {
      list.replaceChildren(el("p", { class: "empty", text: "No differences on this side of the file." }));
    } else {
      list.replaceChildren(...state.rows.map((row, i) => rowNode(row, i, state)));
      list.setAttribute("aria-activedescendant", rowId(state.cursor));
      document.getElementById(rowId(state.cursor))?.scrollIntoView({ block: "nearest" });
    }
  }

  render(store.state);
  return store.subscribe(render);
}
