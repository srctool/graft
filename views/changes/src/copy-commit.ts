// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A commit inside a submodule (Submodules, Review in the parent). The parent is only touched when its box is
 * ticked. It draws into the slot the Changes view asks its questions in.
 */

import { button, el } from "@srctool/graft-shared";
import type { Problem } from "./store.ts";

export function copyCommitDialog(
  commit: (key: string, message: string, stagePointer: boolean) => Promise<Problem | null>,
): (slot: HTMLElement, done: () => void, copy: { key: string; root: string }) => void {
  return (slot, done, copy) => {
    const message = el("textarea", { attrs: { "aria-label": "Commit message", rows: "3" } });
    const stage = el("input", { attrs: { type: "checkbox" } });
    const problem = el("div", {});
    let busy = false;
    const go = async () => {
      if (busy || !message.value.trim()) return message.focus();
      busy = true;
      problem.replaceChildren();
      const failed = await commit(copy.key, message.value, stage.checked);
      busy = false;
      if (!failed) return done();
      const text = `${failed.message} (${failed.code})`;
      problem.replaceChildren(el("p", { class: "problem", text, attrs: { role: "alert" } }));
    };
    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": `Commit in ${copy.root}` } }, [
        message,
        el("label", {}, [stage, el("span", { text: "Then stage the pointer in the parent" })]),
        problem,
        el("div", { class: "actions" }, [
          button("Commit", "Commit", () => void go()),
          button("Cancel", "Cancel", done),
        ]),
      ]),
    );
    message.focus();
  };
}
