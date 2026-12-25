// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The local history view's DOM: the snapshots on one side, what differs from the picked one on the other. */

import type { HistoryEntry, HistoryFile } from "@srctool/graft-protocol";
import { button, createMarkdownPane, el, isMarkdownPath } from "@srctool/graft-shared";
import type { HistoryStore, State } from "./store.ts";

const CHANGE = { modified: "Changed since", deleted: "Deleted since", added: "Added since" } as const;

const when = (time: number) =>
  new Date(time * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "medium" });

/** What a snapshot is called: the user's name for it, or what caused it. */
export function title(entry: HistoryEntry): string {
  if (entry.label) return entry.label;
  if (entry.trigger === "changes") return "Automatic";
  if (entry.trigger === "manual") return "Manual";
  return entry.trigger.charAt(0).toUpperCase() + entry.trigger.slice(1);
}

export interface HistoryHooks {
  openExternal?(url: string): Promise<void>;
}

export function mountHistory(host: HTMLElement, store: HistoryStore, hooks: HistoryHooks = {}): () => void {
  const pane = createMarkdownPane({
    ...store.reads,
    ...(hooks.openExternal ? { openExternal: hooks.openExternal } : {}),
  });
  const label = el("input", { attrs: { type: "text", "aria-label": "Snapshot name", placeholder: "Name (optional)" } });
  const take = el("button", { text: "Snapshot now", attrs: { type: "submit" } });
  const form = el("form", { class: "bar" }, [el("h1", { class: "title", text: "Local history" }), label, take]);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    void store.snapshot(label.value).then(() => {
      label.value = "";
    });
  });
  const problem = el("div", { class: "problem-slot" });
  const list = el("ul", { class: "list snapshots", attrs: { "aria-label": "Snapshots" } });
  const detail = el("section", { class: "detail", attrs: { "aria-label": "Files in the snapshot" } });
  const status = el("div", { class: "foot", attrs: { role: "status", "aria-live": "polite" } });
  host.replaceChildren(form, problem, el("div", { class: "columns" }, [list, detail]), status);
  /** "Restore all" asks once before it runs; picking another snapshot drops the question. */
  let asking: string | null = null;

  function entryNode(entry: HistoryEntry, selected: boolean): HTMLElement {
    const pick = el("button", { class: "row", attrs: { type: "button", "aria-current": String(selected) } }, [
      el("span", { class: "name", text: title(entry) }),
      el("span", { class: "meta", text: when(entry.time) }),
    ]);
    pick.addEventListener("click", () => {
      asking = null;
      void store.select(entry.id);
    });
    return el("li", {}, [pick]);
  }

  function fileNode(file: HistoryFile, busy: boolean): HTMLElement {
    const children: Node[] = [
      el("span", { class: "name", text: file.path }),
      el("span", { class: "meta", text: CHANGE[file.change] }),
    ];
    if (file.change !== "added") {
      if (isMarkdownPath(file.path))
        children.push(button("Preview", `Preview ${file.path} as it was`, () => void store.preview(file)));
      const restore = button("Restore", `Restore ${file.path}`, () => void store.restore(file));
      restore.disabled = busy;
      children.push(restore);
    }
    return el("li", { class: "file" }, children);
  }

  function previewNodes(state: State): Node[] {
    const p = state.preview;
    if (!p) return [];
    pane.show({ key: state.selected ?? "", path: p.path, text: p.text });
    return [
      el("div", { class: "md-bar" }, [
        el("span", { class: "md-path", text: `${p.path} in this snapshot` }),
        button("Close", "Close the preview", () => void store.preview(null)),
      ]),
      pane.element,
    ];
  }

  function detailNodes(state: State): Node[] {
    if (!state.selected) return [el("p", { class: "empty", text: "Pick a snapshot to see what changed since." })];
    if (!state.files) return [el("p", { class: "empty", text: "Reading…" })];
    if (state.files.length === 0)
      return [el("p", { class: "empty", text: "The folder is the same as in this snapshot." })];
    const id = state.selected;
    const actions = el("div", { class: "actions" });
    if (asking === id) {
      actions.append(
        el("span", { text: "Put every file back as it was then? A snapshot of the folder as it is now is kept." }),
        button("Restore", "Restore every file", () => {
          asking = null;
          void store.restore(null);
        }),
        button("Cancel", "Cancel", () => {
          asking = null;
          render(store.state);
        }),
      );
    } else {
      const all = button("Restore all", "Restore all", () => {
        asking = id;
        render(store.state);
      });
      all.disabled = state.busy || state.files.every((f) => f.change === "added");
      actions.append(all);
    }
    return [
      actions,
      el(
        "ul",
        { class: "files" },
        state.files.map((f) => fileNode(f, state.busy)),
      ),
      ...previewNodes(state),
    ];
  }

  function render(state: State): void {
    take.disabled = state.busy;
    status.textContent = state.notice ?? "";
    problem.replaceChildren(
      ...(state.problem ? [el("p", { class: "problem", text: state.problem, attrs: { role: "alert" } })] : []),
    );
    if (state.phase === "loading") list.replaceChildren(el("li", { class: "empty", text: "Reading…" }));
    else if (state.phase === "ready" && state.entries.length === 0)
      list.replaceChildren(el("li", { class: "empty", text: "No snapshots yet." }));
    else list.replaceChildren(...state.entries.map((e) => entryNode(e, e.id === state.selected)));
    detail.replaceChildren(...detailNodes(state));
  }

  render(store.state);
  return store.subscribe(render);
}
