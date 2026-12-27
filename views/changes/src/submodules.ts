// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The submodules panel (Submodules): each one, nested ones indented, with its state, and the actions on the
 * repository's own. It draws into the slot the Changes view asks its questions in.
 */

import type { Submodule, SubmoduleList } from "@srctool/graft-protocol";
import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function input(label: string, value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

export function describeSubmodule(s: Submodule): string {
  if (s.conflict) return "its pointer is in conflict";
  if (!s.initialized) return "not initialized";
  const parts: string[] = [];
  if (s.head !== s.recorded) {
    const moved = [s.ahead ? `${s.ahead} ahead` : "", s.behind ? `${s.behind} behind` : ""].filter(Boolean);
    parts.push(`moved${moved.length > 0 ? `: ${moved.join(", ")} of recorded` : " from recorded"}`);
  }
  if (s.dirty) parts.push("has changes");
  if (s.urlDiffers) parts.push("URL out of sync");
  return parts.join(", ") || "in sync";
}

export function submodulesDialog(
  sidecar: Sidecar,
  root: string,
  changed: () => void,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let busy = false;
    const list = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Submodules" } });
    const form = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    const run = async (call: () => Promise<SubmoduleList>, said: string) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        draw(await call());
        status.textContent = said;
        if (said) changed();
      } catch (error) {
        status.textContent = "";
        const { message, code } = problemOf(error);
        problem.replaceChildren(alert(`${message} (${code})`));
      } finally {
        busy = false;
      }
    };

    const ask = (go: string, fields: Node[], act: () => void, note = "") => {
      problem.replaceChildren();
      status.textContent = "";
      form.replaceChildren(...(note ? [el("p", { class: "hint", text: note })] : []), ...fields, button(go, go, act));
      form.querySelector<HTMLElement>("input, button")?.focus();
    };

    const update = (path: string, remote = false) =>
      void run(() => sidecar.call("graft.submodule.update", { root, path, ...(remote ? { remote } : {}) }), "Updated.");

    const row = (s: Submodule) => {
      const act = (text: string, work: () => void) => button(text, `${text} ${s.path}`, work);
      // A nested one is its parent's business.
      const actions =
        s.depth > 0
          ? []
          : [
              ...(!s.initialized
                ? [act("Init & update", () => update(s.path))]
                : [
                    ...(s.head !== s.recorded
                      ? [
                          act("Stage pointer", () => {
                            void run(
                              () => sidecar.call("graft.submodule.stage", { root, path: s.path }),
                              "Pointer staged.",
                            );
                          }),
                          act("Reset to recorded", () => update(s.path)),
                        ]
                      : []),
                    act("Update from remote", () => update(s.path, true)),
                  ]),
              act("Change…", () => {
                const url = input("URL", s.url);
                const branch = input("Branch (optional)", s.branch ?? "");
                ask("Change submodule", [url, branch], () => {
                  void run(
                    () =>
                      sidecar.call("graft.submodule.set", {
                        root,
                        path: s.path,
                        ...(url.value.trim() === s.url ? {} : { url: url.value.trim() }),
                        ...(branch.value.trim() ? { branch: branch.value.trim() } : {}),
                      }),
                    "Changed in .gitmodules.",
                  );
                });
              }),
              act("Remove…", () =>
                ask(
                  "Remove submodule",
                  [],
                  () => void run(() => sidecar.call("graft.submodule.remove", { root, path: s.path }), "Removed."),
                  `${s.path} leaves the repository. Its commits are kept in .git/modules.`,
                ),
              ),
            ];
      const name = el("span", { text: `${s.path}: ${describeSubmodule(s)}`, attrs: { title: s.url } });
      name.style.paddingInlineStart = `${s.depth * 16}px`;
      return el("div", { class: "actions" }, [name, ...actions]);
    };

    const add = () => {
      const url = input("Repository URL");
      const path = input("Folder in this repository");
      const branch = input("Branch (optional)");
      ask("Add submodule", [url, path, branch], () => {
        void run(
          () =>
            sidecar.call("graft.submodule.add", {
              root,
              url: url.value.trim(),
              path: path.value.trim(),
              ...(branch.value.trim() ? { branch: branch.value.trim() } : {}),
            }),
          "Added.",
        );
      });
    };

    const draw = ({ submodules }: SubmoduleList) => {
      form.replaceChildren();
      list.replaceChildren(
        ...(submodules.length === 0 ? [el("p", { class: "hint", text: "No submodules." })] : []),
        ...submodules.map(row),
        el("div", { class: "actions" }, [
          button("Add submodule", "Add a submodule", add),
          ...(submodules.length === 0
            ? []
            : [
                button("Update all", "Update every submodule", () => {
                  void run(() => sidecar.call("graft.submodule.update", { root }), "Updated.");
                }),
                button("Sync URLs", "Sync the URLs", () => {
                  void run(() => sidecar.call("graft.submodule.sync", { root }), "Synced.");
                }),
              ]),
        ]),
      );
    };

    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Submodules" } }, [
        list,
        form,
        status,
        problem,
        button("Close", "Close", done),
      ]),
    );
    void run(() => sidecar.call("graft.submodule.list", { root }), "");
  };
}
