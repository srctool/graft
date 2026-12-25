// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The compare view's DOM: the two pickers, the summary, and the files or commits that differ. */

import type { CommitFile, CompareCommit, CompareResult, DiffResult } from "@srctool/graft-protocol";
import { buildRows, button, createMarkdownPane, describe, el, lineCells, parsePatch } from "@srctool/graft-shared";
import type { CompareStore, FileView, State, Tab } from "./store.ts";

const count = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`;

export function summary(base: string, target: string, result: CompareResult): string {
  if (result.mergeBase === null) return `${target} and ${base} share no history.`;
  return `${target} is ${result.ahead} ahead and ${result.behind} behind ${base}.`;
}

export function mergeText(result: CompareResult): string {
  if (result.conflicts === null) return "";
  if (result.conflicts.length === 0) return "Would merge cleanly.";
  return `Would conflict in ${result.conflicts.map((c) => c.path).join(", ")}.`;
}

export interface CompareHooks {
  openExternal?(url: string): Promise<void>;
}

export function mountCompare(host: HTMLElement, store: CompareStore, hooks: CompareHooks = {}): () => void {
  const pane = createMarkdownPane({
    ...store.reads,
    ...(hooks.openExternal ? { openExternal: hooks.openExternal } : {}),
  });
  const refs = el("datalist", { attrs: { id: "refs" } });
  const picker = (label: string) =>
    el("input", { attrs: { type: "text", list: "refs", "aria-label": label, spellcheck: "false" } });
  const base = picker("Base");
  const target = picker("Compare");
  base.addEventListener("change", () => void store.pick({ base: base.value.trim() }));
  target.addEventListener("change", () => void store.pick({ target: target.value.trim() }));
  const direct = el("input", { attrs: { type: "checkbox" } });
  direct.addEventListener("change", () => void store.pick({ direct: direct.checked }));
  const bar = el("div", { class: "bar" }, [
    el("h1", { class: "title", text: "Compare" }),
    base,
    button("⇄", "Swap the sides", () => void store.swap()),
    target,
    el("label", {}, [direct, document.createTextNode(" Direct difference")]),
    refs,
  ]);
  const problem = el("div", { class: "problem-slot" });
  const about = el("div", { class: "about", attrs: { role: "status", "aria-live": "polite" } });
  const tabs = el("div", { class: "tabs", attrs: { role: "tablist" } });
  const body = el("div", { class: "body" });
  host.replaceChildren(bar, problem, about, tabs, body);

  function fileRow(file: CommitFile, open: boolean): HTMLElement {
    const lines = file.binary ? "binary" : `+${file.additions ?? 0} −${file.deletions ?? 0}`;
    const name = file.oldPath ? `${file.oldPath} → ${file.path}` : file.path;
    const pick = el("button", { class: "row", attrs: { type: "button", "aria-current": String(open) } }, [
      el("span", { class: "name", text: name }),
      el("span", { class: "meta", text: `${file.status} · ${lines}` }),
    ]);
    pick.addEventListener("click", () => void store.open(file));
    return el("li", {}, [pick]);
  }

  function viewSwitch(state: State): HTMLElement {
    const choice = (view: FileView, text: string, label: string) => {
      const node = button(text, label, () => void store.show(view));
      node.setAttribute("aria-pressed", String(state.view === view));
      return node;
    };
    // With nothing to mark against, Changes is not offered and the preview stands for it.
    const marks = state.preview === null || state.preview.old !== null;
    return el("div", { class: "md-views", attrs: { role: "group", "aria-label": "Show as" } }, [
      choice("diff", "Diff", "Show the changes as a diff"),
      choice("preview", "Preview", "Show the file rendered"),
      ...(marks ? [choice("changes", "Changes", "Mark what changed in the rendered file")] : []),
    ]);
  }

  function previewNodes(state: State): Node[] {
    if (state.previewProblem)
      return [el("p", { class: "problem", text: state.previewProblem, attrs: { role: "alert" } })];
    const p = state.preview;
    if (!p) return [el("p", { class: "empty", text: "Reading…" })];
    pane.show({
      key: `${state.base} ${state.target}`,
      path: p.path,
      text: p.text,
      old: state.view === "changes" ? (p.old ?? undefined) : undefined,
      note: p.note,
    });
    return [pane.element];
  }

  function patchNodes(state: State): Node[] {
    const file = state.file;
    if (!file) return [];
    if (!store.previewable) return lineNodes(state, file);
    return [viewSwitch(state), ...(state.view === "diff" ? lineNodes(state, file) : previewNodes(state))];
  }

  function lineNodes(state: State, file: CommitFile): Node[] {
    if (state.patch === null) return [el("p", { class: "empty", text: "Reading…" })];
    const hunks = parsePatch(state.patch);
    if (hunks.length === 0)
      return [
        el("p", { class: "empty", text: "No changed lines: the file is binary, or only its name or mode changed." }),
      ];
    const result: DiffResult = { hunks, binary: false, tooLarge: false };
    return [
      el(
        "div",
        { class: "difftext", attrs: { role: "group", tabindex: "0", "aria-label": `Changes in ${file.path}` } },
        buildRows(result, "unified").map((row) =>
          row.kind === "hunk"
            ? el("div", { class: "row hunk", text: row.hunk.header })
            : el("div", { class: "row line", attrs: { "aria-label": describe(row) } }, lineCells(row, "unified")),
        ),
      ),
    ];
  }

  const commitRow = (c: CompareCommit) =>
    el("li", { class: "commit" }, [
      el("span", { class: "name", text: c.subject }),
      el("span", { class: "meta", text: `${c.hash.slice(0, 7)} · ${c.author}` }),
    ]);

  function bodyNodes(state: State): Node[] {
    const result = state.result;
    if (!result) return state.comparing ? [el("p", { class: "empty", text: "Comparing…" })] : [];
    if (state.tab === "files") {
      if (result.files.length === 0) return [el("p", { class: "empty", text: "No file differs." })];
      return [
        el(
          "ul",
          { class: "list files", attrs: { "aria-label": "Files" } },
          result.files.map((f) => fileRow(f, f.path === state.file?.path)),
        ),
        ...patchNodes(state),
      ];
    }
    const commits = state.tab === "ahead" ? result.aheadCommits : result.behindCommits;
    if (commits.length === 0) return [el("p", { class: "empty", text: "No commits." })];
    return [el("ul", { class: "list commits", attrs: { "aria-label": "Commits" } }, commits.map(commitRow))];
  }

  function render(state: State): void {
    const names = state.refs.join("\n");
    if (refs.dataset.names !== names) {
      refs.dataset.names = names;
      refs.replaceChildren(...state.refs.map((name) => el("option", { attrs: { value: name } })));
    }
    // What is being typed is left alone.
    if (document.activeElement !== base) base.value = state.base;
    if (document.activeElement !== target) target.value = state.target;
    direct.checked = state.direct;
    problem.replaceChildren(
      ...(state.problem ? [el("p", { class: "problem", text: state.problem, attrs: { role: "alert" } })] : []),
    );
    const result = state.result;
    about.textContent = result ? `${summary(state.base, state.target, result)} ${mergeText(result)}` : "";
    const labels: [Tab, string][] = [
      ["files", result ? count(result.files.length, "file") : "Files"],
      ["ahead", result ? `${result.ahead} only in ${state.target}` : "Only in compare"],
      ["behind", result ? `${result.behind} only in ${state.base}` : "Only in base"],
    ];
    tabs.replaceChildren(
      ...labels.map(([tab, text]) => {
        const node = el("button", { text, attrs: { type: "button", role: "tab" } });
        node.setAttribute("aria-selected", String(state.tab === tab));
        node.addEventListener("click", () => store.tab(tab));
        return node;
      }),
    );
    body.replaceChildren(...bodyNodes(state));
  }

  render(store.state);
  return store.subscribe(render);
}
