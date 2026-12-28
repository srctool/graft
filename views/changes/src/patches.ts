// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The patches dialog (Patches): make one from the changes or a range of commits, and apply one that was pasted,
 * read from a file or fetched from GitHub, after looking at what it does. It draws into the slot the Changes view
 * asks its questions in.
 */

import type { PatchApplyParams, PatchCreateParams, PatchPreview } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

const field = (name: string) =>
  el("input", { attrs: { type: "text", "aria-label": name, placeholder: name, spellcheck: "false" } });

export function patchesDialog(
  sidecar: Sidecar,
  root: string,
  changed: () => void,
  copy: (text: string) => Promise<void>,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let busy = false;
    const status = el("p", { class: "hint", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});
    const found = el("div", { class: "preview" });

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

    const create = (what: Omit<PatchCreateParams, "root">) =>
      void run(async () => {
        const made = await sidecar.call("graft.patch.create", { root, ...what });
        if (made.file) {
          changed();
          return `Written to ${made.file}.`;
        }
        await copy(made.patch ?? "");
        return "Copied.";
      });

    const base = field("From commit");
    const target = field("To commit");
    const mails = el("input", { attrs: { type: "checkbox" } });
    mails.checked = true;
    const range = (save: boolean) => {
      if (!base.value.trim()) return base.focus();
      create({
        from: "range",
        base: base.value.trim(),
        target: target.value.trim() || "HEAD",
        mails: mails.checked,
        save,
      });
    };

    const patch = el("textarea", { attrs: { "aria-label": "Patch to apply", rows: "6", spellcheck: "false" } });
    const url = field("GitHub pull request or commit address");
    const file = el("input", { attrs: { type: "file", "aria-label": "Patch file", accept: ".patch,.diff,.mbox" } });
    file.addEventListener("change", () => {
      const picked = file.files?.[0];
      if (picked) {
        void picked.text().then((text) => {
          patch.value = text;
          found.replaceChildren();
        });
      }
    });
    patch.addEventListener("input", () => found.replaceChildren());

    const apply = (how: PatchApplyParams["as"], name?: string) =>
      void run(async () => {
        const { result } = await sidecar.call("graft.patch.apply", {
          root,
          patch: patch.value,
          as: how,
          ...(name ? { name } : {}),
        });
        changed();
        found.replaceChildren();
        if (result === "conflicts") return "Stopped on conflicts. Fix them in Changes.";
        return how === "shelf" ? "Made a shelf of it." : "Applied.";
      });

    function show(preview: PatchPreview): void {
      const name = field("Shelf name");
      name.value = preview.subjects[0] ?? "Patch";
      const count = (n: number | null) => (n === null ? "binary" : n);
      found.replaceChildren(
        el("p", {
          class: "hint",
          text: preview.clean
            ? "It applies as it is."
            : "It does not apply as it is: a three-way merge is tried, which can leave conflicts.",
        }),
        ...(preview.subjects.length > 0
          ? [
              el(
                "ol",
                { attrs: { "aria-label": "Commits in the patch" } },
                preview.subjects.map((s) => el("li", { text: s })),
              ),
            ]
          : []),
        el(
          "ul",
          { attrs: { "aria-label": "Files in the patch" } },
          preview.files.map((f) => el("li", { text: `${f.path}  +${count(f.added)} −${count(f.removed)}` })),
        ),
        ...(preview.kind === "mail"
          ? [button("Apply as commits", "Apply the patch as commits", () => apply("commits"))]
          : []),
        button("Apply to working tree", "Apply the patch to the working tree", () => apply("worktree")),
        name,
        button("Make a shelf", "Keep the patch as a new shelf", () => apply("shelf", name.value)),
      );
    }

    slot.replaceChildren(
      el("h2", { text: "Patches" }),
      el("div", { class: "fields" }, [
        el("h3", { text: "Make a patch" }),
        button("Save all changes", "Save all changes as a patch file", () => create({ from: "changes", save: true })),
        button("Copy all changes", "Copy all changes as a patch", () => create({ from: "changes" })),
        base,
        target,
        el("label", { class: "check" }, [mails, el("span", { text: "Keep commits and authors" })]),
        button("Save range", "Save the commits as a patch file", () => range(true)),
        button("Copy range", "Copy the commits as a patch", () => range(false)),
        el("h3", { text: "Apply a patch" }),
        file,
        url,
        button("Fetch", "Fetch the patch from GitHub", () => {
          if (!url.value.trim()) return url.focus();
          void run(async () => {
            patch.value = (await sidecar.call("graft.patch.fetch", { root, url: url.value.trim() })).patch;
            found.replaceChildren();
            return "Fetched. Preview it before applying.";
          });
        }),
        patch,
        button("Preview", "Preview the patch", () => {
          if (!patch.value.trim()) return patch.focus();
          void run(async () => {
            show(await sidecar.call("graft.patch.preview", { root, patch: patch.value }));
            return "";
          });
        }),
      ]),
      found,
      status,
      problem,
      button("Close", "Close", done),
    );
  };
}
