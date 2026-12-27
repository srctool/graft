// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The companion's Stashes and Shelves sections (Stash, Shelves): what is put aside, brought back with one press,
 * and each file opened as a diff in Graft. Making them stays with the Stash and Shelve dialogs.
 */

import type { Shelf, ShelfFile, StashEntry, StashFile } from "@srctool/graft-protocol";
import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

export interface SavedOpen {
  stash(entry: StashEntry, file: StashFile): void;
  shelf(shelf: Shelf, file: ShelfFile): void;
}

interface Item {
  key: string;
  name: string;
  files: () => Promise<{ path: string; status: string; open: () => void }[]>;
  actions: [string, () => Promise<"done" | "conflicts">][];
}

/** Draws both sections into `target`; `refresh` reads the lists again and redraws only what changed. */
export function mountSaved(target: HTMLElement, sidecar: Sidecar, root: string, open: SavedOpen) {
  const shown = new Set<string>();
  let drawn = "";
  let reading = false;
  const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });

  const section = (title: string) => {
    const summary = el("summary", { text: title });
    const list = el("ul", {});
    return { box: el("details", { attrs: { "aria-label": title } }, [summary, list]), summary, list };
  };
  const stashes = section("Stashes");
  const shelves = section("Shelves");
  target.replaceChildren(stashes.box, shelves.box, status);

  const say = (error: unknown) => {
    const { message, code } = problemOf(error);
    status.textContent = `${message} (${code})`;
  };

  const row = (item: Item): HTMLElement => {
    const files = el("ul", {});
    const fill = async () => {
      try {
        const found = await item.files();
        files.replaceChildren(
          ...found.map((f) => el("li", {}, [button(`${f.status} ${f.path}`, `Open ${f.path}`, f.open)])),
        );
      } catch (error) {
        say(error);
      }
    };
    const name = button(item.name, `Files of ${item.name}`, () => {
      if (shown.delete(item.key)) {
        files.replaceChildren();
        return;
      }
      shown.add(item.key);
      void fill();
    });
    name.classList.add("saved-name");
    if (shown.has(item.key)) void fill();
    const actions = item.actions.map(([text, act]) =>
      button(text, `${text} ${item.name}`, () => {
        status.textContent = "Working…";
        act().then(async (result) => {
          status.textContent =
            result === "conflicts" ? "It conflicts, and is kept: resolve the files above." : `${text}: done.`;
          await refresh();
        }, say);
      }),
    );
    return el("li", {}, [el("div", { class: "actions" }, [name, ...actions]), files]);
  };

  const fill = (part: ReturnType<typeof section>, title: string, items: Item[]) => {
    part.summary.textContent = `${title} (${items.length})`;
    part.list.replaceChildren(...items.map(row));
  };

  const refresh = async (): Promise<void> => {
    if (reading) return;
    reading = true;
    try {
      const [stashed, shelved] = await Promise.all([
        sidecar.call("graft.stash.list", { root }),
        sidecar.call("graft.shelf.list", { root }),
      ]);
      const now = JSON.stringify([stashed.stashes, shelved.shelves]);
      // Left alone when nothing moved: looking again must not take the focus from a button.
      if (now === drawn) return;
      drawn = now;
      fill(
        stashes,
        "Stashes",
        stashed.stashes.map((entry) => ({
          key: entry.id,
          name: entry.message,
          files: async () => {
            const { files } = await sidecar.call("graft.stash.files", { root, id: entry.id });
            return files.map((f) => ({ path: f.path, status: f.status, open: () => open.stash(entry, f) }));
          },
          actions: (["Apply", "Pop"] as const).map((text) => [
            text,
            async () => (await sidecar.call("graft.stash.apply", { root, id: entry.id, pop: text === "Pop" })).result,
          ]),
        })),
      );
      fill(
        shelves,
        "Shelves",
        shelved.shelves.map((shelf) => ({
          key: shelf.id,
          name: shelf.name,
          files: async () => {
            const { files } = await sidecar.call("graft.shelf.files", { root, id: shelf.id });
            return files.map((f) => ({ path: f.path, status: f.status, open: () => open.shelf(shelf, f) }));
          },
          actions: shelf.newer
            ? []
            : (["Unshelve", "Apply"] as const).map((text) => [
                text,
                async () =>
                  (await sidecar.call("graft.shelf.restore", { root, id: shelf.id, remove: text === "Unshelve" }))
                    .result,
              ]),
        })),
      );
    } catch (error) {
      say(error);
    } finally {
      reading = false;
    }
  };

  return { refresh };
}
