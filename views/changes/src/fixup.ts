// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The fixup dialog (Fixup and Absorb): the staged changes go into an earlier commit of the branch, one picked
 * here or each hunk's own, and waiting `fixup!` commits are squashed. It draws into the slot the Changes view
 * asks its questions in.
 */

import type { AbsorbPlan, FixupCommit, FixupDone } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

const told = (done: FixupDone, said: string) =>
  done.result === "conflicts" ? "Stopped on conflicts. Fix them in Changes, then continue or abort there." : said;

const label = (c: FixupCommit) => `${c.id.slice(0, 7)} ${c.subject}${c.pushed ? " (pushed)" : ""}`;

function select(name: string, commits: FixupCommit[], none?: string): HTMLSelectElement {
  const options = commits.map((c) => el("option", { text: label(c), attrs: { value: c.id } }));
  if (none) options.unshift(el("option", { text: none, attrs: { value: "" } }));
  return el("select", { attrs: { "aria-label": name } }, options);
}

export function fixupDialog(
  sidecar: Sidecar,
  root: string,
  changed: () => void,
): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let commits: FixupCommit[] = [];
    let busy = false;
    const body = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    const run = async (work: () => Promise<string>, again = true) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        const said = await work();
        if (again) {
          changed();
          await read();
        }
        status.textContent = said;
      } catch (error) {
        status.textContent = "";
        problem.replaceChildren(alert(message(error)));
      } finally {
        busy = false;
      }
    };

    const commit = (mode: "fixup" | "amend" | "reword", target: string, text?: string) =>
      run(async () => {
        const done = await sidecar.call("graft.fixup.commit", {
          root,
          target,
          mode,
          ...(text === undefined ? {} : { message: text }),
        });
        const said = { fixup: "Made a fixup commit.", amend: "Amended the commit.", reword: "Reworded the commit." };
        return told(done, said[mode]);
      });

    function preview(plan: AbsorbPlan): void {
      const offered = plan.commits.filter((c) => !c.fixup);
      const rows = plan.hunks.map((hunk) => {
        const where = hunk.line ? `${hunk.path}:${hunk.line}` : hunk.path;
        const target = select(`Commit for ${where}`, offered, "Leave staged");
        target.value = hunk.target ?? "";
        const node = el("li", {}, [
          el("span", { class: "name", text: where }),
          target,
          el("pre", { text: hunk.preview.trimEnd() }),
        ]);
        return { node, target };
      });
      const pushed = offered.some((c) => c.pushed)
        ? [el("p", { class: "hint", text: "Rewriting a pushed commit means a force push (with lease) after." })]
        : [];
      body.replaceChildren(
        ...pushed,
        el(
          "ul",
          { class: "absorb", attrs: { "aria-label": "Absorb preview" } },
          rows.map((r) => r.node),
        ),
        button("Absorb", "Absorb the changes as shown", () => {
          const targets = rows.map((r) => r.target.value || null);
          void run(async () => {
            const done = await sidecar.call("graft.absorb.run", { root, token: plan.token, targets });
            return told(done, "Absorbed. What had no commit is still staged.");
          });
        }),
      );
    }

    async function read(): Promise<void> {
      commits = (await sidecar.call("graft.fixup.commits", { root })).commits;
      const offered = commits.filter((c) => !c.fixup);
      if (offered.length === 0) {
        body.replaceChildren(el("p", { class: "hint", text: "This branch has no commits of its own to fix up." }));
        return;
      }
      const target = select("Commit to fix up", offered);
      const text = el("input", {
        attrs: { type: "text", "aria-label": "New message", placeholder: "New message", spellcheck: "true" },
      });
      const waiting = commits.filter((c) => c.fixup);
      const after = commits.filter((c) => !c.fixup).reverse();
      body.replaceChildren(
        el("p", { class: "hint", text: "Fixup and Amend take what is staged." }),
        target,
        button("Fixup", "Make a fixup commit", () => void commit("fixup", target.value)),
        button("Amend into", "Amend the staged changes into the commit", () => void commit("amend", target.value)),
        text,
        button("Reword", "Give the commit this message", () => {
          if (!text.value.trim()) return text.focus();
          void commit("reword", target.value, text.value);
        }),
        button("Absorb…", "Preview where each staged hunk would go", () => {
          void run(async () => {
            preview(await sidecar.call("graft.absorb.plan", { root }));
            return "";
          }, false);
        }),
        ...(waiting.length === 0
          ? []
          : [
              el("p", { class: "hint", text: `Squashing ${waiting.length} fixups leaves, oldest first:` }),
              el(
                "ol",
                { attrs: { "aria-label": "After squashing" } },
                after.map((c) => el("li", { text: c.subject })),
              ),
              button("Squash fixups", "Squash the fixup commits into their targets", () => {
                void run(async () => told(await sidecar.call("graft.fixup.squash", { root }), "Squashed."));
              }),
            ]),
      );
    }

    slot.replaceChildren(el("h2", { text: "Fixup and absorb" }), body, status, problem, button("Close", "Close", done));
    void run(async () => {
      await read();
      return "";
    }, false);
  };
}
