// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** "New pull request": pushes the checked-out branch and opens a pull request for it. */

import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

export function newPull(sidecar: Sidecar, root: string, opened: (number: number) => void): HTMLElement {
  const form = el("div", { class: "create" });
  const status = el("p", { attrs: { role: "status" } });
  const start = button("New pull request", "New pull request", () => {
    const title = el("input", { attrs: { type: "text", "aria-label": "Title", placeholder: "Title" } });
    const base = el("input", { attrs: { type: "text", "aria-label": "Base branch", placeholder: "Base branch" } });
    const body = el("textarea", { attrs: { "aria-label": "Description", rows: "4", placeholder: "Description" } });
    const draft = el("input", { attrs: { type: "checkbox" } });
    let busy = false;
    status.textContent = "";
    const create = async () => {
      if (busy || !title.value.trim() || !base.value.trim()) return title.focus();
      busy = true;
      status.textContent = "Pushing the branch and opening the pull request…";
      try {
        const where = await sidecar.call("graft.hosting.repo", { root });
        if (!where.target) throw new Error("no repository");
        const { number } = await sidecar.call("graft.pulls.create", {
          root,
          repo: where.target,
          title: title.value,
          base: base.value.trim(),
          body: body.value,
          draft: draft.checked,
        });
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
      base,
      body,
      el("label", {}, [draft, el("span", { text: "Draft" })]),
      button("Create pull request", "Create pull request", () => void create()),
      button("Cancel", "Cancel", () => {
        status.textContent = "";
        form.replaceChildren(start);
      }),
    );
    title.focus();
    void sidecar.call("graft.hosting.repo", { root }).then((where) => {
      if (!base.value) base.value = where.defaultBranch ?? "";
    });
  });
  form.append(start);
  return el("section", { attrs: { "aria-label": "New pull request" } }, [form, status]);
}
