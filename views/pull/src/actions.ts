// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * What can be done with a pull request: check it out, review it, merge it (Pull Requests, Actions). The boxes are
 * made once, so what is typed stays when the page is drawn again. A merge is asked about a second time.
 */

import type { PullDetailResult } from "@srctool/graft-protocol";
import { actionButton, el, problemOf } from "@srctool/graft-shared";
import type { PullStore } from "./store.ts";

export function mountActions(store: PullStore): (detail: PullDetailResult) => HTMLElement {
  const text = el("textarea", { attrs: { "aria-label": "Review comment", rows: "3" } });
  const method = el(
    "select",
    { attrs: { "aria-label": "Merge method" } },
    [
      ["merge", "Create a merge commit"],
      ["squash", "Squash and merge"],
      ["rebase", "Rebase and merge"],
    ].map(([value = "", label = ""]) => el("option", { text: label, attrs: { value } })),
  );
  const drop = el("input", { attrs: { type: "checkbox" } });
  const dropLabel = el("label", {}, [drop, el("span", { text: "Delete the branch after" })]);
  const status = el("p", { class: "status-line", attrs: { role: "status" } });
  const confirm = el("div", { class: "confirm" });
  let busy = false;

  const run = async (act: () => Promise<string>) => {
    if (busy) return;
    busy = true;
    confirm.replaceChildren();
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

  const review = (label: string, event: "approve" | "requestChanges" | "comment", said: string) =>
    actionButton(label, `${label} on this pull request`, () => {
      if (event !== "approve" && !text.value.trim()) return text.focus();
      void run(async () => {
        await store.review(event, text.value);
        text.value = "";
        return said;
      });
    });
  const approve = review("Approve", "approve", "Approved.");
  const change = review("Request changes", "requestChanges", "Changes requested.");
  const comment = review("Comment", "comment", "Comment sent.");

  const checkout = actionButton("Check out", "Check out this pull request", () => {
    void run(async () => `Switched to ${await store.checkout()}.`);
  });

  const merge = actionButton("Merge…", "Merge this pull request", () => {
    const go = actionButton("Confirm merge", "Confirm merge", () => {
      void run(async () => {
        const deleted = await store.merge(method.value as "merge" | "squash" | "rebase", drop.checked);
        return drop.checked && !deleted ? "Merged. The branch could not be deleted." : "Merged.";
      });
    });
    const cancel = actionButton("Cancel", "Cancel the merge", () => confirm.replaceChildren());
    confirm.replaceChildren(el("span", { text: "This changes the base branch on GitHub. " }), go, cancel);
    go.focus();
  });

  const reviewRow = el("div", { class: "row-actions" }, [approve, change, comment]);
  const mergeRow = el("div", { class: "row-actions" }, [method, dropLabel, merge]);
  const box = el("section", { class: "status-box", attrs: { "aria-label": "Actions" } });

  return ({ request }) => {
    const open = request.state === "open";
    // Only a branch of this repository can be deleted here.
    dropLabel.hidden = !!request.headRepo;
    mergeRow.hidden = !open || request.draft;
    for (const node of [approve, change]) node.hidden = !open;
    box.replaceChildren(el("div", { class: "row-actions" }, [checkout]), text, reviewRow, mergeRow, confirm, status);
    return box;
  };
}
