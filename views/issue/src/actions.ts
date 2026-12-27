// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * What can be done with an issue: comment, edit, close or reopen, and start work on it. The boxes are made once,
 * so what is typed stays when the page is drawn again.
 */

import type { IssueDetailResult } from "@srctool/graft-protocol";
import { actionButton, el, problemOf } from "@srctool/graft-shared";
import type { IssueStore } from "./store.ts";

export function mountActions(store: IssueStore): (detail: IssueDetailResult) => HTMLElement {
  const comment = el("textarea", { attrs: { "aria-label": "New comment", rows: "3" } });
  const status = el("p", { attrs: { role: "status" } });
  const editor = el("div", { class: "edit" });
  const box = el("section", { attrs: { "aria-label": "Actions" } });
  let busy = false;
  let shown: IssueDetailResult;

  const run = async (act: () => Promise<string>) => {
    if (busy) return;
    busy = true;
    status.textContent = "Working…";
    try {
      status.textContent = await act();
    } catch (error) {
      const { message, code } = problemOf(error);
      status.textContent = `${message} (${code})`;
    } finally {
      busy = false;
    }
  };

  const send = actionButton("Comment", "Comment on this issue", () => {
    if (!comment.value.trim()) return comment.focus();
    void run(async () => {
      await store.comment(comment.value);
      comment.value = "";
      return "Comment sent.";
    });
  });
  const close = actionButton("Close issue", "Close issue", () => {
    const next = shown.issue.state === "open" ? "closed" : "open";
    void run(async () => {
      await store.update({ state: next });
      return next === "closed" ? "Closed." : "Reopened.";
    });
  });
  const start = actionButton("Start work", "Start work on this issue", () => {
    void run(async () => {
      const { branch, assigned } = await store.startWork();
      return `On branch ${branch}.${assigned ? "" : " You could not be assigned."}`;
    });
  });
  const edit = actionButton("Edit", "Edit this issue", () => {
    const title = el("input", { attrs: { type: "text", "aria-label": "Title" } });
    const body = el("textarea", { attrs: { "aria-label": "Description", rows: "6" } });
    title.value = shown.issue.title;
    body.value = shown.body;
    editor.replaceChildren(
      title,
      body,
      actionButton("Save", "Save the changes", () => {
        void run(async () => {
          await store.update({ title: title.value, body: body.value });
          editor.replaceChildren();
          return "Saved.";
        });
      }),
      actionButton("Cancel", "Cancel editing", () => editor.replaceChildren()),
    );
    title.focus();
  });

  return (detail) => {
    shown = detail;
    const open = detail.issue.state === "open";
    close.textContent = open ? "Close issue" : "Reopen issue";
    close.setAttribute("aria-label", close.textContent);
    start.hidden = !open;
    box.replaceChildren(el("div", { class: "row-actions" }, [start, edit, close]), editor, comment, send, status);
    return box;
  };
}
