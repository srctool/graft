// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The git config editor (Git Config Editor): every value with the file it comes from, changed or removed where that
 * is allowed, with the aliases, includes, hooks and a file's attributes. It draws into the slot the Changes view
 * asks its questions in.
 */

import type { ConfigEntry, ConfigHooks, ConfigListing } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";

type Writable = "global" | "local" | "worktree";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

const field = (name: string) =>
  el("input", { attrs: { type: "text", "aria-label": name, placeholder: name, spellcheck: "false" } });

export function configDialog(sidecar: Sidecar, root: string): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let listing: ConfigListing = { entries: [], includes: [] };
    const status = el("p", { class: "hint", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});
    const filter = field("Filter keys");
    const list = el("ul", { class: "config", attrs: { "aria-label": "Git config" } });
    const includes = el("ul", { attrs: { "aria-label": "Included files" } });
    const hooks = el("ul", { attrs: { "aria-label": "Hooks" } });
    const attributes = el("ul", { attrs: { "aria-label": "Attributes" } });

    // One after another: a click while the dialog is still reading must not be lost.
    let queue = Promise.resolve();
    const run = (work: () => Promise<string>) => {
      queue = queue.then(async () => {
        problem.replaceChildren();
        status.textContent = "Working…";
        try {
          status.textContent = await work();
        } catch (error) {
          status.textContent = "";
          problem.replaceChildren(alert(message(error)));
        }
      });
    };

    function row(entry: ConfigEntry): HTMLElement {
      const value = el("input", {
        attrs: { type: "text", "aria-label": `Value of ${entry.key}`, spellcheck: "false" },
      });
      value.value = entry.masked ? "" : (entry.value ?? "");
      value.placeholder = entry.masked ? "hidden: type to replace" : "";
      value.readOnly = !entry.editable;
      const scope = entry.scope as Writable;
      // A key with several values keeps the others: the one shown is named by its value.
      const one = entry.masked || entry.value === null ? {} : { value: entry.value };
      return el("li", { attrs: { "aria-label": `${entry.key} (${entry.scope})` } }, [
        el("span", { class: "name", text: entry.key, attrs: { title: entry.origin } }),
        el("span", { class: "badge", text: entry.scope }),
        ...(entry.overridden ? [el("span", { class: "badge", text: "overridden" })] : []),
        value,
        ...(entry.editable
          ? [
              button("Set", `Set ${entry.key} in ${entry.scope}`, () => {
                run(async () => {
                  listing = await sidecar.call("graft.config.set", {
                    root,
                    scope,
                    key: entry.key,
                    value: value.value,
                    ...(one.value === undefined ? {} : { replaces: one.value }),
                  });
                  draw();
                  return "Saved.";
                });
              }),
              button("Remove", `Remove ${entry.key} from ${entry.scope}`, () => {
                run(async () => {
                  listing = await sidecar.call("graft.config.unset", { root, scope, key: entry.key, ...one });
                  draw();
                  return "Removed.";
                });
              }),
            ]
          : []),
        ...(entry.doc ? [el("span", { class: "about", text: entry.doc })] : []),
      ]);
    }

    function draw(): void {
      const needle = filter.value.trim().toLowerCase();
      list.replaceChildren(...listing.entries.filter((e) => e.key.toLowerCase().includes(needle)).map(row));
      includes.replaceChildren(
        ...listing.includes.map((i) =>
          el("li", {
            text: `${i.path} — ${i.condition ? `when ${i.condition}` : "always"}, ${i.applies ? "read here" : "not read here"} (in ${i.origin})`,
          }),
        ),
      );
    }
    filter.addEventListener("input", draw);

    const key = field("Key");
    const value = field("Value");
    const scope = el(
      "select",
      { attrs: { "aria-label": "Scope" } },
      ["local", "global", "worktree"].map((s) => el("option", { text: s, attrs: { value: s } })),
    );
    const another = el("input", { attrs: { type: "checkbox" } });
    const worktree = el("input", { attrs: { type: "checkbox" } });
    const add = () => {
      if (!key.value.trim()) return key.focus();
      run(async () => {
        listing = await sidecar.call("graft.config.set", {
          root,
          scope: scope.value as Writable,
          key: key.value.trim(),
          value: value.value,
          add: another.checked,
          enableWorktree: worktree.checked,
        });
        draw();
        key.value = "";
        value.value = "";
        return "Saved.";
      });
    };

    const path = field("File path");
    const readHooks = async () => {
      const found: ConfigHooks = await sidecar.call("graft.config.hooks", { root });
      hooks.replaceChildren(
        ...(found.hooks.length === 0 ? [el("li", { text: `No hooks in ${found.folder}.` })] : []),
        ...found.hooks.map((h) =>
          el("li", {
            text: `${h.name}${h.manager ? ` — ${h.manager}` : ""}${h.runs ? "" : " — not executable, so it does not run"}`,
          }),
        ),
      );
    };

    slot.replaceChildren(
      el("h2", { text: "Git config" }),
      el("div", { class: "fields" }, [
        filter,
        list,
        el("h3", { text: "Add a setting" }),
        el("p", { class: "hint", text: "An alias is a key such as alias.co with the command as its value." }),
        key,
        value,
        scope,
        el("label", { class: "check" }, [another, el("span", { text: "Add beside the values it has" })]),
        el("label", { class: "check" }, [worktree, el("span", { text: "Turn worktree settings on if needed" })]),
        button("Add", "Add the setting", add),
        el("h3", { text: "Included files" }),
        includes,
        el("h3", { text: "Hooks" }),
        hooks,
        el("h3", { text: "Attributes of a file" }),
        path,
        button("Look up", "Look up the file's attributes", () => {
          if (!path.value.trim()) return path.focus();
          run(async () => {
            const found = await sidecar.call("graft.config.attributes", { root, path: path.value.trim() });
            attributes.replaceChildren(
              ...(found.attributes.length === 0 ? [el("li", { text: "No attributes." })] : []),
              ...found.attributes.map((a) => el("li", { text: `${a.name}: ${a.value}` })),
            );
            return "";
          });
        }),
        attributes,
      ]),
      status,
      problem,
      button("Close", "Close", done),
    );
    run(async () => {
      listing = await sidecar.call("graft.config.list", { root });
      draw();
      await readHooks();
      return "";
    });
  };
}
