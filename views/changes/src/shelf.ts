// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The shelf dialog (Shelves): put named sets of changes aside and bring them back, whole or in part.
 * It draws into the slot the Changes view asks its questions in.
 */

import type { Shelf, ShelfFile, ShelfListResult, StatusResult } from "@srctool/graft-protocol";
import { button, el, pathRef, problemOf, type Sidecar } from "@srctool/graft-shared";

const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function check(label: string, on = false): [HTMLInputElement, HTMLElement] {
  const box = el("input", { attrs: { type: "checkbox" } });
  box.checked = on;
  return [box, el("label", {}, [box, el("span", { text: label })])];
}

function input(label: string, value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

/** The shelves in groups of the branch they were made on, newest group first. */
export function byBranch(shelves: Shelf[]): [string, Shelf[]][] {
  const groups = new Map<string, Shelf[]>();
  for (const shelf of shelves) {
    const branch = shelf.branch ?? "(detached)";
    groups.set(branch, [...(groups.get(branch) ?? []), shelf]);
  }
  return [...groups];
}

const label = (s: Shelf) => `${s.name} (${s.files} ${s.files === 1 ? "file" : "files"}, on ${s.base.slice(0, 7)})`;

export type OpenShelfFile = (shelf: Shelf, file: ShelfFile) => void;

export function shelfDialog(
  sidecar: Sidecar,
  root: string,
  open: OpenShelfFile,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let lists: ShelfListResult = { shelves: [], deleted: [] };
    let busy = false;
    const fresh = el("div", { class: "fields", attrs: { role: "group", "aria-label": "New shelf" } });
    const saved = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Shelves" } });
    const form = el("div", { class: "fields" });
    const shown = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    /** Runs one call; `changed` reads the lists again, which clears what was open. */
    const run = async (work: () => Promise<string>, changed = true) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        const said = await work();
        if (changed) await read();
        status.textContent = said;
      } catch (error) {
        status.textContent = "";
        const { message, code } = problemOf(error);
        problem.replaceChildren(alert(`${message} (${code})`));
      } finally {
        busy = false;
      }
    };

    const ask = (go: string, work: () => Promise<string>, fields: Node[] = [], note = "") => {
      problem.replaceChildren();
      status.textContent = "";
      form.replaceChildren(
        ...(note ? [el("p", { class: "hint", text: note })] : []),
        ...fields,
        button(go, go, () => void run(work)),
      );
      form.querySelector<HTMLElement>("input, textarea, select, button")?.focus();
    };

    const drawNew = (changes: StatusResult) => {
      const files = changes.groups.find((g) => g.root === "")?.files ?? [];
      const name = input("Shelf name");
      const description = input("Description (optional)");
      const [keep, keepLabel] = check("Shelve and keep the changes here");
      const [large, largeLabel] = check("Take files over 50 MB too");
      const picks = files.map((file) => ({ file, box: check(file.path, true) }));
      const shelve = button("Shelve", "Shelve the changes", () => {
        const selection = picks.filter((p) => p.box[0].checked).map((p) => pathRef(p.file));
        void run(async () => {
          await sidecar.call("graft.shelf.shelve", {
            root,
            selection,
            name: name.value,
            ...(description.value ? { description: description.value } : {}),
            keep: keep.checked,
            allowLarge: large.checked,
          });
          return "Shelved.";
        });
      });
      const ready = () => {
        shelve.disabled = name.value.trim() === "" || !picks.some((p) => p.box[0].checked);
      };
      name.addEventListener("input", ready);
      for (const p of picks) p.box[0].addEventListener("change", ready);
      ready();
      fresh.replaceChildren(
        name,
        description,
        keepLabel,
        largeLabel,
        ...(picks.length === 0
          ? [el("p", { class: "hint", text: "There is nothing to shelve." })]
          : [
              el(
                "div",
                { class: "stash-picks", attrs: { role: "group", "aria-label": "Files to shelve" } },
                picks.map((p) => p.box[1]),
              ),
            ]),
        shelve,
      );
    };

    const restore = (shelf: Shelf, remove: boolean, files?: ShelfFile[]) =>
      void run(async () => {
        const { result } = await sidecar.call("graft.shelf.restore", {
          root,
          id: shelf.id,
          remove,
          ...(files ? { selection: files.map((f) => pathRef(f)) } : {}),
        });
        if (result === "conflicts") return "It conflicts. The shelf is kept: resolve the files in Changes.";
        return remove ? "Unshelved." : "Applied. The shelf is kept.";
      });

    const show = async (shelf: Shelf) => {
      const { files } = await sidecar.call("graft.shelf.files", { root, id: shelf.id });
      const picks = files.map((file) => ({ file, box: check(file.path, true) }));
      const chosen = () => picks.filter((p) => p.box[0].checked).map((p) => p.file);
      const part = (text: string, remove: boolean) =>
        button(text, text, () => {
          if (chosen().length > 0) restore(shelf, remove, chosen());
        });
      shown.replaceChildren(
        ...(shelf.description ? [el("p", { class: "hint", text: shelf.description })] : []),
        el(
          "ul",
          { class: "stash-files", attrs: { "aria-label": "Files in the shelf" } },
          picks.map(({ file, box }) =>
            el("li", {}, [box[1], button("Diff", `Open ${file.path}`, () => open(shelf, file))]),
          ),
        ),
        el("div", { class: "actions" }, [part("Unshelve selected", true), part("Apply selected", false)]),
      );
      return "";
    };

    const drawSaved = () => {
      form.replaceChildren();
      shown.replaceChildren();
      const which = el(
        "select",
        { attrs: { "aria-label": "Shelf" } },
        byBranch(lists.shelves).map(([branch, shelves]) =>
          el(
            "optgroup",
            { attrs: { label: branch } },
            shelves.map((s) => el("option", { text: label(s), attrs: { value: s.id } })),
          ),
        ),
      );
      const picked = () => lists.shelves.find((s) => s.id === which.value);
      const act = (text: string, work: (s: Shelf) => void) => {
        const b = button(text, text, () => {
          const s = picked();
          if (s) work(s);
        });
        b.disabled = lists.shelves.length === 0;
        return b;
      };
      const gone = el(
        "select",
        { attrs: { "aria-label": "Deleted shelf" } },
        lists.deleted.map((s) => el("option", { text: label(s), attrs: { value: s.id } })),
      );
      saved.replaceChildren(
        ...(lists.shelves.length === 0 ? [el("p", { class: "hint", text: "No shelves." })] : [which]),
        el("div", { class: "actions" }, [
          act("Unshelve", (s) => restore(s, true)),
          act("Apply", (s) => restore(s, false)),
          act("Show files", (s) => void run(() => show(s), false)),
          act("To new branch…", (s) => {
            const name = input("New branch name");
            ask("Create branch", async () => {
              await sidecar.call("graft.shelf.toBranch", { root, id: s.id, name: name.value });
              return `Unshelved on ${name.value}.`;
            }, [name]);
          }),
          act("Rename…", (s) => {
            const name = input("New name", s.name);
            const description = input("Description", s.description);
            ask("Rename shelf", async () => {
              await sidecar.call("graft.shelf.rename", {
                root,
                id: s.id,
                name: name.value,
                description: description.value,
              });
              return "Renamed.";
            }, [name, description]);
          }),
          act("Merge with…", (s) => {
            const other = el(
              "select",
              { attrs: { "aria-label": "Other shelf" } },
              lists.shelves
                .filter((o) => o.id !== s.id)
                .map((o) => el("option", { text: o.name, attrs: { value: o.id } })),
            );
            const name = input("Name of the merged shelf", `${s.name} +`);
            ask("Merge shelves", async () => {
              await sidecar.call("graft.shelf.merge", { root, id: s.id, other: other.value, name: name.value });
              return "Merged into a new shelf.";
            }, [other, name]);
          }),
          act(
            "Export",
            (s) =>
              void run(async () => {
                const { file } = await sidecar.call("graft.shelf.export", { root, id: s.id });
                return `Written to ${file}.`;
              }),
          ),
          act("Delete…", (s) =>
            ask(
              "Delete the shelf",
              async () => {
                await sidecar.call("graft.shelf.delete", { root, id: s.id });
                return "Deleted. It can be restored for 30 days.";
              },
              [],
              `${s.name} leaves the list.`,
            ),
          ),
          button("Import…", "Import a patch", () => {
            const name = input("Shelf name");
            const patch = el("textarea", { attrs: { "aria-label": "Patch", rows: "6", spellcheck: "false" } });
            ask(
              "Make a shelf of it",
              async () => {
                await sidecar.call("graft.shelf.import", { root, name: name.value, patch: patch.value });
                return "Imported.";
              },
              [name, patch],
              "Paste a patch made by Graft, git diff or JetBrains.",
            );
          }),
        ]),
        ...(lists.deleted.length === 0
          ? []
          : [
              gone,
              button("Restore", "Restore the deleted shelf", () => {
                void run(async () => {
                  await sidecar.call("graft.shelf.undelete", { root, id: gone.value });
                  return "Restored.";
                });
              }),
            ]),
      );
    };

    const read = async () => {
      const [list, changes] = await Promise.all([
        sidecar.call("graft.shelf.list", { root }),
        sidecar.call("graft.status", { root }),
      ]);
      lists = list;
      drawNew(changes);
      drawSaved();
    };

    const dialog = el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Shelves" } }, [
      fresh,
      saved,
      form,
      shown,
      problem,
      status,
      button("Close", "Close", done),
    ]);
    dialog.addEventListener("keydown", (event) => {
      if (event.key === "Escape") done();
    });
    slot.replaceChildren(dialog);
    void run(async () => "");
  };
}
