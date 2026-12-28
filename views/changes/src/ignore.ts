// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The two dialogs of Ignore and Clean. They draw into the slot the Changes view asks its questions in, and ask the
 * sidecar themselves: nothing of theirs outlives the dialog.
 */

import type { CleanEntry, Ignored, IgnoreTarget, WirePath } from "@srctool/graft-protocol";
import { button, el, pathRef, type Sidecar } from "@srctool/graft-shared";
import { bytes, choices, deadNegation, lineKind, mergeTemplate } from "./patterns.ts";

export interface Tools {
  ignore(slot: HTMLElement, file: WirePath, done: () => void): void;
  clean(slot: HTMLElement, done: () => void): void;
  /** Branch and tag actions. */
  refs?(slot: HTMLElement, done: () => void): void;
  /** A commit inside a submodule. */
  commitCopy?(slot: HTMLElement, done: () => void, copy: { key: string; root: string }): void;
  /** The submodules panel. */
  submodules?(slot: HTMLElement, done: () => void): void;
  /** The worktrees panel. */
  worktrees?(slot: HTMLElement, done: () => void): void;
  /** The SSH keys dialog. */
  ssh?(slot: HTMLElement, done: () => void): void;
  /** The profiles dialog. */
  profile?(slot: HTMLElement, done: () => void): void;
  /** The shelf dialog. */
  shelf?(slot: HTMLElement, done: () => void): void;
  /** The fixup and absorb dialog. */
  fixup?(slot: HTMLElement, done: () => void): void;
  /** The dialog that makes and applies patches. */
  patches?(slot: HTMLElement, done: () => void): void;
  /** The history rewriting dialog. */
  rewrite?(slot: HTMLElement, done: () => void): void;
  /** The git config editor. */
  config?(slot: HTMLElement, done: () => void): void;
  /** The stash dialog. */
  stash?(slot: HTMLElement, done: () => void): void;
  /** The editor of the three ignore files. */
  edit(slot: HTMLElement, done: () => void): void;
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

    edit(slot, done) {
      const target = el(
        "select",
        { attrs: { "aria-label": "Ignore file" } },
        TARGETS.map(([value, text]) => el("option", { text, attrs: { value } })),
      );
      // The colored copy sits under the text box, which draws only the caret.
      const colors = el("pre", { class: "colors", attrs: { "aria-hidden": "true" } });
      const text = el("textarea", {
        attrs: { "aria-label": "Patterns", spellcheck: "false", wrap: "off", rows: "10" },
      });
      const about = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
      const problem = el("div", {});
      const save = button("Save", "Save the ignore file", () => {
        save.disabled = true;
        const content = text.value === "" || text.value.endsWith("\n") ? text.value : `${text.value}\n`;
        sidecar
          .call("graft.ignore.save", {
            root,
            target: target.value as IgnoreTarget,
            content: content.replace(/\n/g, eol),
            before,
          })
          .then(done, (error) => {
            problem.replaceChildren(alert(message(error)));
            save.disabled = false;
          });
      });
      let before = "";
      let eol = "\n";
      let asked = 0;
      let line = -1;
      const paint = () => {
        const lines = text.value.split("\n");
        colors.replaceChildren(...lines.map((l) => el("span", { class: lineKind(l), text: `${l}\n` })));
      };
      /** What the line with the caret does; asked again only when it is another line or it changed. */
      let shown = "";
      const look = async () => {
        const lines = text.value.split("\n");
        line = text.value.slice(0, text.selectionStart).split("\n").length - 1;
        const now = lines[line] ?? "";
        const dead = deadNegation(lines, line);
        const kind = lineKind(now);
        const key = `${line} ${now} ${dead ?? ""}`;
        if (key === shown) return;
        shown = key;
        const mine = ++asked;
        if (dead) {
          about.textContent = dead;
          return;
        }
        if (kind === "blank" || kind === "comment") return about.replaceChildren();
        try {
          const found = await sidecar.call("graft.ignore.preview", {
            root,
            pattern: kind === "negation" ? now.slice(1) : now,
          });
          if (mine !== asked) return;
          const names = found.files.slice(0, 5).map((f) => f.path);
          const more = found.total > 5 ? ` and ${found.total - 5} more` : "";
          const verb = kind === "negation" ? "Keeps" : "Matches";
          about.textContent =
            found.total === 0 ? `Line ${line + 1} matches no untracked file.` : `${verb} ${names.join(", ")}${more}.`;
        } catch (error) {
          if (mine === asked) about.textContent = message(error);
        }
      };
      text.addEventListener("input", () => {
        paint();
        void look();
      });
      for (const event of ["keyup", "click"]) text.addEventListener(event, () => void look());
      text.addEventListener("scroll", () => {
        colors.scrollTop = text.scrollTop;
        colors.scrollLeft = text.scrollLeft;
      });
      let reads = 0;
      const read = async () => {
        const mine = ++reads;
        save.disabled = true;
        text.disabled = true;
        problem.replaceChildren();
        try {
          const found = await sidecar.call("graft.ignore.read", { root, target: target.value as IgnoreTarget });
          if (mine !== reads) return;
          before = found.content;
          eol = before.includes("\r\n") ? "\r\n" : "\n";
          text.value = before.replace(/\r\n/g, "\n");
          text.disabled = false;
          save.disabled = false;
          shown = "";
          about.replaceChildren();
          paint();
        } catch (error) {
          if (mine !== reads) return;
          text.value = "";
          paint();
          problem.replaceChildren(alert(message(error)));
        }
      };
      const templates = el("select", { attrs: { "aria-label": "Template" } }, [
        el("option", { text: "Add a template…", attrs: { value: "" } }),
      ]);
      templates.addEventListener("change", () => void add());
      /** Puts the picked template's lines in the box; the file changes only on Save. */
      const add = async () => {
        const name = templates.value;
        if (!name || text.disabled) return;
        const opened = reads;
        try {
          const { content } = await sidecar.call("graft.ignore.template", { name });
          if (opened !== reads) return;
          const merged = mergeTemplate(text.value, content);
          if (merged === text.value) {
            about.textContent = `The file already has everything in ${name}.`;
            return;
          }
          text.value = merged;
          text.scrollTop = text.scrollHeight;
          shown = "";
          paint();
          about.textContent = `Added ${name}. Save to keep it.`;
        } catch (error) {
          problem.replaceChildren(alert(message(error)));
        } finally {
          templates.value = "";
        }
      };
      const list = async () => {
        try {
          const { names } = await sidecar.call("graft.ignore.templates", {});
          templates.append(...names.map((name) => el("option", { text: name, attrs: { value: name } })));
        } catch (error) {
          problem.replaceChildren(alert(message(error)));
        }
      };
      void list();
      target.addEventListener("change", () => void read());
      dialog(slot, "Ignore files", [
        target,
        el("div", { class: "editor" }, [colors, text]),
        templates,
        about,
        problem,
        el("div", { class: "actions" }, [save, button("Cancel", "Cancel", done)]),
      ]);
      void read();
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
