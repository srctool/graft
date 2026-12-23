// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The line under the toolbar: the branch's pull request and its checks. A click opens the pull request. */

import type { ChangeRequest } from "@srctool/graft-protocol";
import { checksLabel, checksTone, el } from "@srctool/graft-shared";
import type { BranchPullStore } from "./branch-pull.ts";

export function mountBranchPull(
  host: HTMLElement,
  store: BranchPullStore,
  open: (pull: ChangeRequest) => void,
): () => void {
  function render(pull: ChangeRequest | null): void {
    host.hidden = pull === null;
    if (!pull) {
      host.replaceChildren();
      return;
    }
    const checks = pull.checks?.state ?? null;
    const words = checksLabel(checks);
    const button = el(
      "button",
      {
        class: "branch-pull",
        attrs: { type: "button", "aria-label": `Pull request #${pull.number} ${pull.title}, ${words}. Open it` },
      },
      [
        el("span", { class: `dot ${checksTone(checks)}`, attrs: { "aria-hidden": "true" } }),
        el("span", { class: "number", text: `#${pull.number}` }),
        el("span", { class: "title", text: pull.title }),
        el("span", { class: "words", text: words }),
      ],
    );
    button.addEventListener("click", () => open(pull));
    host.replaceChildren(button);
  }
  render(store.pull);
  return store.subscribe(render);
}
