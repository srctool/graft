// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The two dialogs of Ignore and Clean. They draw into the slot the Changes view asks its questions in, and ask the
 * sidecar themselves: nothing of theirs outlives the dialog.
 */

import type { CleanEntry, Ignored, IgnoreTarget, WirePath } from "@srctool/graft-protocol";
import { button, el, pathRef, type Sidecar } from "@srctool/graft-shared";
import { bytes, choices } from "./patterns.ts";

export interface Tools {
  ignore(slot: HTMLElement, file: WirePath, done: () => void): void;
  clean(slot: HTMLElement, done: () => void): void;
}

const TARGETS: [IgnoreTarget, string][] = [
  ["repository", ".gitignore (committed, shared)"],
  ["exclude", ".git/info/exclude (this clone only)"],
  ["global", "Global ignore file (every repository)"],
];

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function dialog(slot: HTMLElement, label: string, body: Node[]): void {
  slot.replaceChildren(el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": label } }, body));
}

export function ignoreTools(sidecar: Sidecar, root: string): Tools {
  return {
    ignore(slot, file, done) {
      const offered = choices(file.path);
      const choice = el(
        "select",
        { attrs: { "aria-label": "What to ignore" } },
        [...offered.map((c) => c.label), "Custom pattern"].map((text, i) =>
          el("option", { text, attrs: { value: String(i) } }),
        ),
      );
      const pattern = el("input", { attrs: { type: "text", "aria-label": "Pattern", spellcheck: "false" } });
      const target = el(
        "select",
        { attrs: { "aria-label": "Where" } },
        TARGETS.map(([value, text]) => el("option", { text, attrs: { value } })),
      );
      const preview = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
      const problem = el("div", {});
      let asked = 0;
      const look = async () => {
        const mine = ++asked;
        if (!pattern.value.trim()) return preview.replaceChildren();
        try {
          const found = await sidecar.call("graft.ignore.preview", { root, pattern: pattern.value });
          if (mine !== asked) return;
          const more = found.total > 5 ? ` and ${found.total - 5} more` : "";
          const names = found.files.slice(0, 5).map((f) => f.path);
          preview.textContent =
            found.total === 0 ? "Matches no untracked file." : `Matches ${names.join(", ")}${more}.`;
        } catch (error) {
          if (mine === asked) preview.textContent = message(error);
        }
      };
      const fill = () => {
        pattern.value = offered[Number(choice.value)]?.pattern ?? "";
        void look();
      };
      choice.addEventListener("change", fill);
      pattern.addEventListener("input", () => void look());
      const add = button("Ignore", "Add the pattern", () => {
        sidecar
          .call("graft.ignore.add", { root, pattern: pattern.value, target: target.value as IgnoreTarget })
          .then(done, (error) => problem.replaceChildren(alert(message(error))));
      });
      dialog(slot, "Ignore", [
        el("div", { class: "fields" }, [choice, pattern, target]),
        preview,
        problem,
        el("div", { class: "actions" }, [add, button("Cancel", "Cancel", done)]),
      ]);
      fill();
    },

    clean(slot, done) {
      const kind = el(
        "select",
        { attrs: { "aria-label": "Files to list" } },
        (
          [
            ["no", "Untracked"],
            ["also", "Untracked and ignored"],
            ["only", "Ignored only"],
          ] as const
        ).map(([value, text]) => el("option", { text, attrs: { value } })),
      );
      const list = el("ul", { class: "removable", attrs: { "aria-label": "Files to delete" } });
      const problem = el("div", {});
      const note = el("p", { class: "hint" });
      const picked = new Set<CleanEntry>();
      const remove = button("Delete", "Delete the ticked files", () => {
        remove.disabled = true;
        sidecar
          .call("graft.clean.run", { root, ignored: kind.value as Ignored, files: [...picked].map(pathRef) })
          .then(done, (error) => {
            problem.replaceChildren(alert(message(error)));
            count();
          });
      });
      const count = () => {
        remove.disabled = picked.size === 0;
        const size = [...picked].reduce((sum, e) => sum + e.size, 0);
        remove.textContent = picked.size === 0 ? "Delete" : `Delete ${picked.size} (${bytes(size)})`;
        const lost = [...picked].some((e) => e.ignored || e.repository || e.size > 10 * 1024 * 1024);
        note.textContent = lost
          ? "Ignored files, repositories and files over 10 MB are not kept in Local history: they can't be restored."
          : "A copy is kept in Local history first.";
      };
      const why = async (entry: CleanEntry, at: HTMLElement) => {
        try {
          const { reason } = await sidecar.call("graft.ignore.why", { root, file: pathRef(entry) });
          at.textContent = reason ? `${reason.source} line ${reason.line}: ${reason.pattern}` : "Nothing ignores it.";
        } catch (error) {
          at.textContent = message(error);
        }
      };
      const row = (entry: CleanEntry) => {
        const box = el("input", { attrs: { type: "checkbox" } });
        box.addEventListener("change", () => {
          if (box.checked) picked.add(entry);
          else picked.delete(entry);
          count();
        });
        const name = `${entry.path}${entry.folder ? "/" : ""}`;
        const about = [bytes(entry.size), entry.repository ? "a repository" : "", entry.ignored ? "ignored" : ""]
          .filter(Boolean)
          .join(" · ");
        const children: Node[] = [
          el("label", {}, [box, el("span", { class: "name", text: name })]),
          el("span", { class: "meta", text: about }),
        ];
        if (entry.ignored) {
          const at = el("span", { class: "meta why" });
          children.push(
            button("Why?", `Why is ${name} ignored?`, () => void why(entry, at)),
            at,
          );
        }
        return el("li", {}, children);
      };
      let asked = 0;
      const read = async () => {
        const mine = ++asked;
        picked.clear();
        count();
        list.replaceChildren(el("li", { text: "Reading…" }));
        try {
          const { entries } = await sidecar.call("graft.clean.list", { root, ignored: kind.value as Ignored });
          if (mine !== asked) return;
          list.replaceChildren(...(entries.length ? entries.map(row) : [el("li", { text: "Nothing to delete." })]));
        } catch (error) {
          if (mine !== asked) return;
          list.replaceChildren();
          problem.replaceChildren(alert(message(error)));
        }
      };
      kind.addEventListener("change", () => void read());
      dialog(slot, "Clean", [
        kind,
        list,
        note,
        problem,
        el("div", { class: "actions" }, [remove, button("Cancel", "Cancel", done)]),
      ]);
      void read();
    },
  };
}
