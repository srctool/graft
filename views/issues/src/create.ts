// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** "New issue": a title and a description. */

import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

export function newIssue(sidecar: Sidecar, root: string, opened: (number: number) => void): HTMLElement {
  const form = el("div", { class: "create" });
  const status = el("p", { attrs: { role: "status" } });
  const start = button("New issue", "New issue", () => {
    const title = el("input", { attrs: { type: "text", "aria-label": "Title", placeholder: "Title" } });
    const body = el("textarea", { attrs: { "aria-label": "Description", rows: "4", placeholder: "Description" } });
    let busy = false;
    status.textContent = "";
    const create = async () => {
      if (busy || !title.value.trim()) return title.focus();
      busy = true;
      try {
        const where = await sidecar.call("graft.hosting.repo", { root });
        if (!where.target) throw new Error("no repository");
        const made = { repo: where.target, title: title.value, body: body.value };
        const { number } = await sidecar.call("graft.issues.create", made);
        form.replaceChildren(start);
        status.textContent = `Opened #${number}.`;
        opened(number);
      } catch (error) {
        const { message, code } = problemOf(error);
        status.textContent = `${message} (${code})`;
      } finally {
        busy = false;
      }
    };
    form.replaceChildren(
      title,
      body,
      button("Create issue", "Create issue", () => void create()),
      button("Cancel", "Cancel", () => {
        status.textContent = "";
        form.replaceChildren(start);
      }),
    );
    title.focus();
  });
  form.append(start);
  return el("section", { attrs: { "aria-label": "New issue" } }, [form, status]);
}
