// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The worktrees panel (Worktrees): each working tree with its branch, changes and upstream counts, and the
 * actions on it. It draws into the slot the Changes view asks its questions in.
 */

import type { WorktreeDetail, WorktreeDetails } from "@srctool/graft-protocol";
import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function input(label: string, value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

/** The last part of a path, either separator. */
export const leaf = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export function describeTree(tree: WorktreeDetail): string {
  const on = tree.bare ? "bare" : (tree.branch ?? `detached at ${tree.head?.slice(0, 7) ?? "nothing"}`);
  const parts = [on];
  if (tree.main) parts.push("main");
  if (tree.current) parts.push("this one");
  if (tree.changes) parts.push(`${tree.changes} changed`);
  if (tree.ahead) parts.push(`${tree.ahead} ahead`);
  if (tree.behind) parts.push(`${tree.behind} behind`);
  if (tree.locked !== null) parts.push(tree.locked ? `locked: ${tree.locked}` : "locked");
  if (tree.prunable !== null) parts.push("folder missing");
  return parts.join(", ");
}

export function worktreesDialog(
  sidecar: Sidecar,
  root: string,
  changed: () => void,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let busy = false;
    const list = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Working trees" } });
    const form = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    const run = async (call: () => Promise<WorktreeDetails>, said: string, failed?: (code: string) => void) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        const next = await call();
        draw(next);
        status.textContent = said;
        if (said) changed();
      } catch (error) {
        status.textContent = "";
        const { message, code } = problemOf(error);
        problem.replaceChildren(alert(`${message} (${code})`));
        failed?.(code);
      } finally {
        busy = false;
      }
    };

    const ask = (go: string, fields: Node[], act: () => void, note = "") => {
      problem.replaceChildren();
      status.textContent = "";
      form.replaceChildren(...(note ? [el("p", { class: "hint", text: note })] : []), ...fields, button(go, go, act));
      form.querySelector<HTMLElement>("input, select, button")?.focus();
    };

    const remove = (tree: WorktreeDetail, force: boolean) =>
      void run(
        () => sidecar.call("graft.worktree.remove", { root, path: tree.path, ...(force ? { force } : {}) }),
        force ? "Removed. Its changes are in the stash list." : "Removed.",
        (code) => {
          if (code !== "GIT-R-WORKTREE-DIRTY") return;
          ask(
            "Stash the changes and remove",
            [],
            () => remove(tree, true),
            `${leaf(tree.path)} has changes or new files. Ignored files are deleted with the folder.`,
          );
        },
      );

    const create = () => {
      const mode = el(
        "select",
        { attrs: { "aria-label": "Check out" } },
        [
          ["new", "A new branch"],
          ["existing", "A branch that exists"],
          ["detached", "A commit, detached"],
        ].map(([value = "", text = ""]) => el("option", { text, attrs: { value } })),
      );
      const name = input("Branch or commit");
      const start = input("Start from (new branch; default HEAD)");
      const path = input("Folder (default: beside the repository)");
      ask("Create worktree", [mode, name, start, path], () => {
        void run(
          () =>
            sidecar.call("graft.worktree.add", {
              root,
              mode: mode.value as "new" | "existing" | "detached",
              name: name.value.trim(),
              ...(start.value.trim() ? { start: start.value.trim() } : {}),
              ...(path.value.trim() ? { path: path.value.trim() } : {}),
            }),
          "Created.",
        );
      });
    };

    const row = (tree: WorktreeDetail) => {
      const name = leaf(tree.path);
      const act = (text: string, work: () => void) => button(text, `${text} ${name}`, work);
      const linked = tree.main
        ? []
        : [
            tree.locked === null
              ? act("Lock", () => {
                  const reason = input("Reason (optional)");
                  ask("Lock worktree", [reason], () => {
                    void run(
                      () => sidecar.call("graft.worktree.lock", { root, path: tree.path, reason: reason.value }),
                      "Locked.",
                    );
                  });
                })
              : act("Unlock", () => {
                  void run(() => sidecar.call("graft.worktree.lock", { root, path: tree.path }), "Unlocked.");
                }),
            act("Rename", () => {
              const to = input("New folder name", name);
              ask("Move worktree", [to], () => {
                void run(
                  () => sidecar.call("graft.worktree.move", { root, path: tree.path, to: to.value.trim() }),
                  "Moved.",
                );
              });
            }),
            act("Remove", () =>
              ask("Remove worktree", [], () => remove(tree, false), `${tree.path} is deleted. Its branch stays.`),
            ),
          ];
      return el("div", { class: "actions" }, [
        el("span", { text: `${name}: ${describeTree(tree)}`, attrs: { title: tree.path } }),
        ...linked,
      ]);
    };

    const draw = ({ worktrees }: WorktreeDetails) => {
      form.replaceChildren();
      list.replaceChildren(
        ...worktrees.map(row),
        el("div", { class: "actions" }, [
          button("New worktree", "New worktree", create),
          ...(worktrees.some((t) => t.prunable !== null)
            ? [
                button("Prune", "Forget the missing worktrees", () => {
                  void run(() => sidecar.call("graft.worktree.prune", { root }), "Pruned.");
                }),
                button("Repair", "Repair moved worktrees", () => {
                  const path = input("Where the folder is now");
                  ask("Repair worktree", [path], () => {
                    void run(
                      () => sidecar.call("graft.worktree.repair", { root, path: path.value.trim() }),
                      "Repaired.",
                    );
                  });
                }),
              ]
            : []),
        ]),
      );
    };

    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Worktrees" } }, [
        list,
        form,
        status,
        problem,
        button("Close", "Close", done),
      ]),
    );
    void run(() => sidecar.call("graft.worktree.details", { root }), "");
  };
}
