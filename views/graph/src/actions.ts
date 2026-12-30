// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What can be done with the selected commit, or the marked ones: cherry-pick, revert and reset. */

import type { IntegrateResult, ResetPreviewResult, Root } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";
import { rebaseEditor } from "./rebase.ts";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export function outcomeText(result: IntegrateResult["result"], done: string): string {
  if (result === "conflicts") return "Stopped on conflicts. Fix them in Changes, then continue or abort there.";
  if (result === "stopped") return "Stopped at the commit to edit. Change it in Changes, then continue there.";
  return result === "upToDate" ? "There was nothing to apply." : done;
}

export function resetText(found: ResetPreviewResult): string {
  const files = found.changed
    ? ` A hard reset overwrites ${found.changed} changed files (a copy goes to Local history).`
    : "";
  const pushed = found.pushed ? " Some are pushed already: you will need a force push." : "";
  return `${found.total} commits leave the current branch.${pushed}${files}`;
}

export interface Actions {
  node: HTMLElement;
  /** Draws the buttons for `commits`, newest first. */
  show(commits: string[]): void;
}

export function commitActions(sidecar: Sidecar, root: Root, bisecting: () => void = () => {}): Actions {
  const bar = el("div", { class: "actions", attrs: { role: "group", "aria-label": "Commit actions" } });
  const toggle = button("Actions ⋯", "Commit actions", () => setOpen(Boolean(bar.hidden)));
  toggle.setAttribute("aria-haspopup", "true");
  const menu = el("div", { class: "actions-menu" }, [toggle, bar]);
  const form = el("div", { class: "reset-form" });
  const status = el("p", { class: "hint", attrs: { role: "status", "aria-live": "polite" } });
  const node = el("section", { class: "block commit-actions" }, [menu, form, status]);

  // The listeners on the document are there only while the menu is open.
  const outside = (event: Event) => {
    if (!menu.contains(event.target as Node)) setOpen(false);
  };
  const closeOnEscape = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    setOpen(false);
    toggle.focus();
  };
  function setOpen(open: boolean): void {
    bar.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    const change = open ? "addEventListener" : "removeEventListener";
    document[change]("pointerdown", outside);
    document[change]("keydown", closeOnEscape as EventListener);
  }
  // Choosing an entry closes the menu; what it did is said below the button.
  bar.addEventListener("click", () => setOpen(false));
  setOpen(false);
  let shown = "";
  let busy = false;

  const run = async (work: () => Promise<string>) => {
    if (busy) return;
    busy = true;
    status.textContent = "Working…";
    try {
      status.textContent = await work();
    } catch (error) {
      status.textContent = message(error);
    } finally {
      busy = false;
    }
  };

  const rebase = (from: string) =>
    run(async () => {
      const plan = await sidecar.call("graft.rebase.plan", { root, from });
      form.replaceChildren(
        rebaseEditor(
          sidecar,
          root,
          from,
          plan,
          (work) => void run(async () => outcomeText(await work(), "Rebased. Undo in Changes takes it back.")),
          () => form.replaceChildren(),
        ),
      );
      return "";
    });

  const reset = (target: string) =>
    run(async () => {
      const found = await sidecar.call("graft.reset.preview", { root, target });
      const mode = el(
        "select",
        { attrs: { "aria-label": "Reset mode" } },
        (
          [
            ["mixed", "Mixed: keep the changes, unstaged"],
            ["soft", "Soft: keep the changes, staged"],
            ["hard", "Hard: discard the changes"],
          ] as const
        ).map(([value, text]) => el("option", { text, attrs: { value } })),
      );
      form.replaceChildren(
        el("p", { text: resetText(found) }),
        el(
          "ul",
          {},
          found.commits.map((c) => el("li", { text: `${c.id} ${c.subject}` })),
        ),
        mode,
        button("Reset", "Reset", () => {
          void run(async () => {
            await sidecar.call("graft.reset", { root, target, mode: mode.value as "soft" });
            form.replaceChildren();
            return "Reset. Undo in Changes takes it back.";
          });
        }),
        button("Cancel", "Cancel the reset", () => form.replaceChildren()),
      );
      return "";
    });

  return {
    node,
    show(commits) {
      const key = commits.join(" ");
      if (key === shown) return;
      shown = key;
      form.replaceChildren();
      status.textContent = "";
      setOpen(false);
      menu.hidden = commits.length === 0;
      const many = commits.length > 1 ? ` ${commits.length} commits` : "";
      const [first] = commits;
      if (!first) return bar.replaceChildren();
      bar.replaceChildren(
        button(`Cherry-pick${many}`, `Cherry-pick${many}`, () => {
          // Oldest first, as they were made.
          const oldest = [...commits].reverse();
          void run(async () => {
            const { result } = await sidecar.call("graft.cherryPick", { root, commits: oldest });
            return outcomeText(result, "Cherry-picked.");
          });
        }),
        button(`Revert${many}`, `Revert${many}`, () => {
          void run(async () => {
            const { result } = await sidecar.call("graft.revert", { root, commits });
            return outcomeText(result, "Reverted.");
          });
        }),
        button(`Save patch${many}`, `Save${many || " the commit"} as a patch file`, () => {
          const oldest = [...commits].reverse();
          void run(async () => {
            const { file } = await sidecar.call("graft.patch.create", {
              root,
              from: "commits",
              commits: oldest,
              save: true,
            });
            return `Written to ${file}.`;
          });
        }),
        ...(commits.length === 1
          ? [
              button("Reset here…", "Reset the current branch here", () => void reset(first)),
              button("Rebase from here…", "Interactive rebase from here", () => void rebase(first)),
              button("Bisect from here", "Bisect: this commit is good, HEAD is bad", () => {
                void run(async () => {
                  await sidecar.call("graft.bisect.start", { root, bad: "HEAD", good: first });
                  bisecting();
                  return "The bisect started.";
                });
              }),
            ]
          : []),
      );
    },
  };
}
