// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The stash dialog (Stash): put changes aside, then apply, look at, branch from, rename or drop what was
 * put aside. It draws into the slot the Changes view asks its questions in.
 */

import type { StashEntry, StashFile, StashListResult, StatusResult } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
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

export type OpenFile = (file: StashFile) => void;

export function stashDialog(
  sidecar: Sidecar,
  root: string,
  open: OpenFile,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let lists: StashListResult = { stashes: [], dropped: [] };
    let busy = false;
    const fresh = el("div", { class: "fields", attrs: { role: "group", "aria-label": "New stash" } });
    const saved = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Stashes" } });
    const form = el("div", { class: "fields" });
    const shown = el("ul", { class: "stash-files", attrs: { "aria-label": "Files in the stash" } });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    /** Runs one call; `changed` reads the lists again, which clears what was open. */
    const run = async (work: () => Promise<string | null>, changed = true) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        const said = await work();
        if (changed) await read();
        status.textContent = said ?? "";
      } catch (error) {
        status.textContent = "";
        problem.replaceChildren(alert(message(error)));
      } finally {
        busy = false;
      }
    };

    const ask = (go: string, work: () => Promise<string | null>, fields: Node[] = [], note = "") => {
      problem.replaceChildren();
      status.textContent = "";
      form.replaceChildren(
        ...(note ? [el("p", { class: "hint", text: note })] : []),
        ...fields,
        button(go, go, () => void run(work)),
      );
      form.querySelector<HTMLElement>("input, button")?.focus();
    };

    const drawNew = (changes: StatusResult) => {
      const files = changes.groups.find((g) => g.root === "")?.files ?? [];
      const text = input("Message (optional)");
      const [untracked, untrackedLabel] = check("Include untracked files", true);
      const [keep, keepLabel] = check("Keep what is staged");
      const picks = files.map((file) => ({ file, box: check(file.path, true) }));
      const push = button("Stash", "Stash the changes", () => {
        const chosen = picks.filter((p) => p.box[0].checked && (untracked.checked || !p.file.untracked));
        const all = picks.every((p) => p.box[0].checked);
        void run(async () => {
          if (!all && chosen.length === 0) return "Pick at least one file.";
          await sidecar.call("graft.stash.push", {
            root,
            includeUntracked: untracked.checked,
            keepIndex: keep.checked,
            ...(text.value ? { message: text.value } : {}),
            ...(all
              ? {}
              : {
                  files: chosen.map(({ file }) => (file.pathB64 ? { pathB64: file.pathB64 } : { path: file.path })),
                }),
          });
          return "Stashed.";
        });
      });
      push.disabled = files.length === 0;
      fresh.replaceChildren(
        text,
        untrackedLabel,
        keepLabel,
        ...(picks.length === 0
          ? [el("p", { class: "hint", text: "There is nothing to stash." })]
          : [
              el(
                "div",
                { class: "stash-picks", attrs: { role: "group", "aria-label": "Files to stash" } },
                picks.map((p) => p.box[1]),
              ),
            ]),
        push,
      );
    };

    const show = async (entry: StashEntry) => {
      const { files } = await sidecar.call("graft.stash.files", { root, id: entry.id });
      shown.replaceChildren(
        ...files.map((file) =>
          el("li", {}, [button(`${file.status} ${file.path}`, `Open ${file.path}`, () => open(file))]),
        ),
      );
      return `${files.length} ${files.length === 1 ? "file" : "files"}.`;
    };

    const drawSaved = () => {
      form.replaceChildren();
      shown.replaceChildren();
      const which = el(
        "select",
        { attrs: { "aria-label": "Stash" } },
        lists.stashes.map((s, i) => el("option", { text: `stash@{${i}}: ${s.message}`, attrs: { value: s.id } })),
      );
      const entry = () => lists.stashes.find((s) => s.id === which.value);
      const act = (text: string, work: (s: StashEntry) => void) => {
        const b = button(text, text, () => {
          const s = entry();
          if (s) work(s);
        });
        b.disabled = lists.stashes.length === 0;
        return b;
      };
      const [index, indexLabel] = check("Restore what was staged");
      const apply = (s: StashEntry, pop: boolean) =>
        void run(async () => {
          const { result } = await sidecar.call("graft.stash.apply", { root, id: s.id, pop, index: index.checked });
          if (result === "conflicts") return "It conflicts. The stash is kept: resolve the files in Changes.";
          return pop ? "Applied and dropped." : "Applied.";
        });
      const gone = el(
        "select",
        { attrs: { "aria-label": "Dropped stash" } },
        lists.dropped.map((s) => el("option", { text: s.message, attrs: { value: s.id } })),
      );
      saved.replaceChildren(
        ...(lists.stashes.length === 0 ? [el("p", { class: "hint", text: "No stashes." })] : [which, indexLabel]),
        el("div", { class: "actions" }, [
          act("Apply", (s) => apply(s, false)),
          act("Pop", (s) => apply(s, true)),
          act("Show files", (s) => void run(() => show(s), false)),
          act("Branch…", (s) => {
            const name = input("New branch name");
            ask("Create branch", async () => {
              await sidecar.call("graft.stash.branch", { root, id: s.id, name: name.value });
              return `On ${name.value} with the stash applied.`;
            }, [name]);
          }),
          act("Rename…", (s) => {
            const text = input("New message", s.message.replace(/^(On|WIP on) [^:]*: /, ""));
            ask("Rename stash", async () => {
              await sidecar.call("graft.stash.rename", { root, id: s.id, message: text.value });
              return "Renamed.";
            }, [text]);
          }),
          act("Drop…", (s) =>
            ask(
              "Drop the stash",
              async () => {
                await sidecar.call("graft.stash.drop", { root, id: s.id });
                return "Dropped. It can be restored for 30 days.";
              },
              [],
              `${s.message} leaves the list.`,
            ),
          ),
          act("Clear all…", () =>
            ask(
              "Drop every stash",
              async () => {
                await sidecar.call("graft.stash.clear", { root });
                return "Cleared. They can be restored for 30 days.";
              },
              [],
              `All ${lists.stashes.length} stashes leave the list.`,
            ),
          ),
        ]),
        ...(lists.dropped.length === 0
          ? []
          : [
              gone,
              button("Restore", "Restore the dropped stash", () => {
                void run(async () => {
                  await sidecar.call("graft.stash.restore", { root, id: gone.value });
                  return "Restored.";
                });
              }),
            ]),
      );
    };

    const read = async () => {
      const [list, changes] = await Promise.all([
        sidecar.call("graft.stash.list", { root }),
        sidecar.call("graft.status", { root }),
      ]);
      lists = list;
      drawNew(changes);
      drawSaved();
    };

    const close = button("Close", "Close", done);
    const dialog = el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Stash" } }, [
      fresh,
      saved,
      form,
      shown,
      problem,
      status,
      close,
    ]);
    dialog.addEventListener("keydown", (event) => {
      if (event.key === "Escape") done();
    });
    slot.replaceChildren(dialog);
    void run(async () => "");
  };
}
