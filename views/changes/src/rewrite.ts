// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The history rewriting dialog (History Rewriting): change an author, take a path or a secret out of every commit,
 * drop large files, or make a folder its own repository. What it does is shown before it is done, and every ref is
 * backed up first. It draws into the slot the Changes view asks its questions in.
 */

import type { RewriteOperationParams, RewritePreview, RewriteState } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

const field = (name: string) =>
  el("input", { attrs: { type: "text", "aria-label": name, placeholder: name, spellcheck: "false" } });

type Kind = RewriteOperationParams["kind"] | "extract";

const KINDS: [Kind, string][] = [
  ["author", "Change an author"],
  ["removePath", "Remove a file or folder from all history"],
  ["replaceText", "Replace text in all history"],
  ["stripLarge", "Remove large files from all history"],
  ["extract", "Make a folder its own repository"],
];

export function rewriteDialog(
  sidecar: Sidecar,
  root: string,
  changed: () => void,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let busy = false;
    let installed = false;
    const status = el("p", { class: "hint", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});
    const inputs = el("div", { class: "fields" });
    const found = el("div", { class: "preview" });
    const backups = el("ul", { attrs: { "aria-label": "Backups" } });

    const run = async (work: () => Promise<string>) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        status.textContent = await work();
      } catch (error) {
        status.textContent = "";
        problem.replaceChildren(alert(message(error)));
      } finally {
        busy = false;
      }
    };

    // A second click deletes, since the old commits can then be lost.
    function forget(backup: string, when: string): HTMLButtonElement {
      const node = button("Delete", `Delete the backup of ${when}`, () => {
        if (node.textContent === "Delete") {
          node.textContent = "Delete for good";
          return;
        }
        void run(async () => {
          draw(await sidecar.call("graft.rewrite.forget", { root, backup }));
          return "Deleted.";
        });
      });
      return node;
    }

    function draw(state: RewriteState): void {
      installed = state.installed;
      backups.replaceChildren(
        ...(state.backups.length === 0 ? [el("li", { text: "No backups." })] : []),
        ...state.backups.map((b) => {
          const when = new Date(b.time * 1000).toLocaleString();
          return el("li", {}, [
            el("span", { class: "name", text: `${when} — ${b.refs} refs` }),
            button("Restore", `Put every ref back as it was at ${when}`, () => {
              void run(async () => {
                draw(await sidecar.call("graft.rewrite.restore", { root, backup: b.id }));
                changed();
                return "Restored.";
              });
            }),
            forget(b.id, when),
          ]);
        }),
      );
      pick();
    }

    const select = el(
      "select",
      { attrs: { "aria-label": "What to do" } },
      KINDS.map(([value, text]) => el("option", { text, attrs: { value } })),
    );
    const from = field("Old email");
    const name = field("New name");
    const email = field("New email");
    const path = field("Path in the repository");
    const text = el("textarea", {
      attrs: { "aria-label": "Text to replace, one a line, as old==>new", rows: "4", spellcheck: "false" },
    });
    const size = field("Larger than, such as 10M");
    const folder = field("Folder to extract");
    const into = field("New folder name");

    const operation = (): Omit<RewriteOperationParams, "root"> => {
      const kind = select.value as RewriteOperationParams["kind"];
      if (kind === "author")
        return { kind, from: from.value.trim(), name: name.value.trim(), email: email.value.trim() };
      if (kind === "removePath") return { kind, path: path.value.trim() };
      if (kind === "replaceText") return { kind, text: text.value };
      return { kind, size: size.value.trim() };
    };

    function preview(found_: RewritePreview): void {
      const count =
        found_.commits === null
          ? "How many commits change is known only once it is done."
          : `${found_.commits} commits are touched first.`;
      found.replaceChildren(
        el("p", { text: `${count} Every commit after the first one changed gets a new id.` }),
        ...(found_.pushed.length === 0
          ? []
          : [
              el("p", {
                class: "problem",
                text: `${found_.pushed.join(", ")} will need a force push (with lease), and others must clone again or reset. Open pull requests on them will break.`,
              }),
            ]),
        el("p", {
          class: "hint",
          text: "Every ref is backed up first. Files removed from history leave the disk too.",
        }),
        installed
          ? button("Rewrite history", "Rewrite history as previewed", () => {
              void run(async () => {
                await sidecar.call("graft.rewrite.run", { root, ...operation() });
                found.replaceChildren();
                draw(await sidecar.call("graft.rewrite.state", { root }));
                changed();
                return "Rewritten. The backup below puts it back.";
              });
            })
          : el("p", { class: "problem", text: "Install git filter-repo to run this." }),
      );
    }

    function pick(): void {
      const kind = select.value as Kind;
      found.replaceChildren();
      const secret =
        kind === "removePath" || kind === "replaceText"
          ? [
              el("p", {
                class: "problem",
                text: "If this is a secret, rotate it first: rewriting does not take back what was pushed, since forks, clones and caches keep it.",
              }),
            ]
          : [];
      const fields: Record<Kind, HTMLElement[]> = {
        author: [
          el("p", { class: "hint", text: "A .mailmap entry changes how a name shows without rewriting anything." }),
          from,
          name,
          email,
        ],
        removePath: [path],
        replaceText: [text],
        stripLarge: [size],
        extract: [
          folder,
          into,
          installed
            ? button("Extract", "Make the folder its own repository", () => {
                void run(async () => {
                  const made = await sidecar.call("graft.rewrite.extract", {
                    root,
                    folder: folder.value.trim(),
                    name: into.value.trim(),
                  });
                  return `Made ${made.path}. This repository is unchanged.`;
                });
              })
            : el("p", { class: "problem", text: "Install git filter-repo to run this." }),
        ],
      };
      inputs.replaceChildren(
        ...secret,
        ...fields[kind],
        ...(kind === "extract"
          ? []
          : [
              button("Preview", "Preview the rewrite", () => {
                void run(async () => {
                  preview(await sidecar.call("graft.rewrite.preview", { root, ...operation() }));
                  return "";
                });
              }),
            ]),
      );
    }
    select.addEventListener("change", pick);
    for (const node of [from, name, email, path, text, size]) {
      node.addEventListener("input", () => found.replaceChildren());
    }

    slot.replaceChildren(
      el("h2", { text: "Rewrite history" }),
      el("div", { class: "fields" }, [select, inputs]),
      found,
      el("h3", { text: "Backups" }),
      el("p", { class: "hint", text: "Old commits, secrets included, stay here until the backup is deleted." }),
      backups,
      status,
      problem,
      button("Close", "Close", done),
    );
    void run(async () => {
      draw(await sidecar.call("graft.rewrite.state", { root }));
      return "";
    });
  };
}
