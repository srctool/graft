// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Files changed: the list of files beside one file's diff, drawn from the patch GitHub gives, or for a Markdown file
 * its rendered text. Read only.
 */

import type { ChangedFile, DiffResult } from "@srctool/graft-protocol";
import {
  buildRows,
  button,
  changedCounts,
  describe,
  el,
  isMarkdownPath,
  type LinkKind,
  lineCells,
  type Mode,
  mountMarkdown,
  oldSide,
  parsePatch,
} from "@srctool/graft-shared";
import { isGithubUrl, statusLetter } from "./format.ts";
import type { FileView, PullStore, State } from "./store.ts";

export interface FilesHooks {
  store: PullStore;
  onLink(link: { href: string; kind: Exclude<LinkKind, "blocked"> }): void;
  /** The file list with its count and its "Load more", as the other paged tabs draw theirs. */
  list(): Node[];
}

export const fileRow =
  (s: State, store: PullStore) =>
  (file: ChangedFile): HTMLElement => {
    const current = (s.files.items.find((f) => f.path === s.selected) ?? s.files.items[0])?.path === file.path;
    const name = file.previousPath ? `${file.previousPath} → ${file.path}` : file.path;
    const pick = el(
      "button",
      { class: "file", attrs: { type: "button", "data-path": file.path, ...(current && { "aria-current": "true" }) } },
      [
        el("span", { class: `letter ${file.status}`, text: statusLetter(file.status), attrs: { title: file.status } }),
        el("span", { class: "name path", text: name }),
        el("span", { class: "added", text: `+${file.additions}` }),
        el("span", { class: "removed", text: `−${file.deletions}` }),
      ],
    );
    pick.addEventListener("click", () => void store.selectFile(file.path));
    return el("li", {}, [pick]);
  };

function toggle<T extends string>(
  label: string,
  current: T,
  options: ReadonlyArray<readonly [T, string, string]>,
  pick: (value: T) => void,
): HTMLElement {
  return el(
    "div",
    { class: "modes", attrs: { role: "group", "aria-label": label } },
    options.map(([value, text, name]) => {
      const b = button(text, name, () => pick(value));
      b.setAttribute("aria-pressed", String(current === value));
      return b;
    }),
  );
}

function openOnGithub(s: State): Node[] {
  const url = s.detail?.request.url;
  if (!url || !isGithubUrl(url)) return [];
  const a = el("a", { class: "md-link", text: "Open the files on GitHub", attrs: { href: `${url}/files` } });
  return [a];
}

function diffBody(s: State, file: ChangedFile, hooks: FilesHooks): Node[] {
  const link = () => {
    const nodes = openOnGithub(s) as HTMLAnchorElement[];
    for (const a of nodes) {
      a.addEventListener("click", (event) => {
        event.preventDefault();
        hooks.onLink({ href: a.href, kind: "external" });
      });
    }
    return nodes;
  };
  const note = (text: string, ...more: Node[]) => el("p", { class: "none file-note" }, [el("span", { text }), ...more]);
  if (file.patch === null) {
    if (file.additions + file.deletions > 0) {
      return [note("This diff is too large for GitHub to send. ", ...link())];
    }
    return [note("There are no changed lines to show: the file is binary, or only its name or mode changed.")];
  }
  const hunks = parsePatch(file.patch);
  const shown = changedCounts(hunks);
  const result: DiffResult = { hunks, binary: false, tooLarge: false };
  const lines = el(
    "div",
    {
      class: `difftext ${s.layout === "split" ? "split" : ""}`,
      attrs: { role: "group", tabindex: "0", "aria-label": `Changes in ${file.path}` },
    },
    buildRows(result, s.layout).map((row) =>
      row.kind === "hunk"
        ? el("div", { class: "row hunk", text: row.hunk.header })
        : el("div", { class: "row line", attrs: { "aria-label": describe(row) } }, lineCells(row, s.layout)),
    ),
  );
  const cut = shown.added < file.additions || shown.removed < file.deletions;
  return cut ? [note("This diff is too large for GitHub to send whole. ", ...link()), lines] : [lines];
}

/** A file that was there before and still is, with a diff to make the old version from. */
function markable(file: ChangedFile): boolean {
  return (
    file.status !== "added" &&
    file.status !== "removed" &&
    (file.patch !== null || file.additions + file.deletions === 0)
  );
}

/** The version the diff starts from; `null` when the patch is cut short or doesn't fit the text at the head. */
function oldOf(text: string, file: ChangedFile): string | null {
  const hunks = parsePatch(file.patch ?? "");
  const shown = changedCounts(hunks);
  return shown.added < file.additions || shown.removed < file.deletions ? null : oldSide(text, hunks);
}

function previewBody(s: State, hooks: FilesHooks): Node[] {
  const file = hooks.store.selectedFile;
  const p = s.preview;
  if (p.phase === "ready") {
    const page = el("div", { class: "preview-page" });
    const old = s.fileView === "changes" && file && markable(file) ? oldOf(p.text, file) : undefined;
    mountMarkdown(page, p.text, { onLink: hooks.onLink }, old ?? undefined);
    const note = old === null ? "GitHub didn't send the whole diff, so the changes can't be marked." : p.note;
    return [...(note ? [el("p", { class: "none file-note", text: note })] : []), page];
  }
  if (p.phase === "unavailable") {
    return [
      el("p", { class: "none file-note", text: `${p.problem?.message ?? ""} Switch to Diff to see what changed.` }),
    ];
  }
  if (p.phase === "failed") {
    return [
      el("div", { class: "empty", attrs: { role: "alert" } }, [
        el("p", { text: p.problem?.message ?? "Something went wrong." }),
        el("p", { class: "code", text: p.problem?.code ?? "" }),
        button("Retry", "Retry: Read the file again", () => void hooks.store.retryPreview()),
      ]),
    ];
  }
  return [el("p", { class: "empty", text: "Reading the file…", attrs: { role: "status" } })];
}

function pane(s: State, file: ChangedFile, hooks: FilesHooks): HTMLElement {
  const markdown = isMarkdownPath(file.path);
  const preview = markdown && s.fileView !== "diff";
  const marking = preview && s.fileView === "changes" && markable(file);
  const bar = el("div", { class: "filebar", attrs: { role: "toolbar", "aria-label": "File" } }, [
    el("span", { class: "path title-path", text: file.path }),
  ]);
  if (markdown) {
    bar.append(
      toggle(
        "Show as",
        marking ? "changes" : preview ? "preview" : "diff",
        [
          ["diff", "Diff", "Show the changes as a diff"],
          ["preview", "Preview", "Show the file rendered"],
          ...(markable(file)
            ? [["changes", "Changes", "Mark what changed in the rendered file"] as [FileView, string, string]]
            : []),
        ],
        (value) => void hooks.store.setFileView(value),
      ),
    );
  }
  if (!preview) {
    bar.append(
      toggle<Mode>(
        "Layout",
        s.layout,
        [
          ["unified", "Unified", "Unified view"],
          ["split", "Side by side", "Side by side view"],
        ],
        (value) => hooks.store.setLayout(value),
      ),
    );
  }
  return el("section", { class: "filepane", attrs: { "aria-label": file.path } }, [
    bar,
    ...(preview ? previewBody(s, hooks) : diffBody(s, file, hooks)),
  ]);
}

export function filesPanel(s: State, hooks: FilesHooks): Node[] {
  const list = hooks.list();
  const file = hooks.store.selectedFile;
  if (s.files.phase !== "ready") return list;
  if (!file) return [el("p", { class: "empty", text: "This pull request changes no files." })];
  return [el("div", { class: "files-layout" }, [el("div", { class: "files-list" }, list), pane(s, file, hooks)])];
}
