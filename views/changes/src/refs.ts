// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The dialog of branch and tag actions (Branches and Tags). It draws into the slot the Changes view asks its
 * questions in. Pick a branch or a tag, then what to do with it; anything that removes something asks first.
 */

import type { BranchesResult, TagsResult } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";
import { actionsFor, type Picked, pickable, remoteOf } from "./ref-actions.ts";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function input(label: string, value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

function select(label: string, options: [string, string][]): HTMLSelectElement {
  return el(
    "select",
    { attrs: { "aria-label": label } },
    options.map(([value, text]) => el("option", { text, attrs: { value } })),
  );
}

function check(label: string): [HTMLInputElement, HTMLElement] {
  const box = el("input", { attrs: { type: "checkbox" } });
  return [box, el("label", {}, [box, el("span", { text: label })])];
}

export function refsDialog(sidecar: Sidecar, root: string): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let branches: BranchesResult = { recent: [], local: [], remote: [] };
    let tags: TagsResult = { tags: [], remotes: [] };
    let picked: Picked[] = [];
    const which = el("select", { attrs: { "aria-label": "Branch or tag" } });
    const actions = el("div", { class: "actions", attrs: { role: "group", "aria-label": "Actions" } });
    const form = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});
    let busy = false;

    const current = () => picked[Number(which.value)];

    /** Runs one call; `after` says what happened. The lists are read again and the form is put away. */
    const run = async (work: () => Promise<string | null>) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        const said = await work();
        if (said === null) {
          status.textContent = "";
          return;
        }
        await read();
        status.textContent = said;
      } catch (error) {
        status.textContent = "";
        problem.replaceChildren(alert(message(error)));
      } finally {
        busy = false;
      }
    };

    /** The inputs of one action, with the button that does it. */
    const ask = (go: string, work: () => Promise<string | null>, fields: Node[] = [], note = "") => {
      problem.replaceChildren();
      status.textContent = "";
      form.replaceChildren(
        ...(note ? [el("p", { class: "hint", text: note })] : []),
        ...fields,
        button(go, go, () => void run(work)),
      );
      form.querySelector<HTMLElement>("input, select, button")?.focus();
    };

    const remoteSelect = () =>
      select(
        "Remote",
        tags.remotes.map((r) => [r, r]),
      );

    const outcome = (result: string, done: string) =>
      result === "conflicts"
        ? "Stopped on conflicts. Close this and fix them."
        : result === "upToDate"
          ? "Already up to date."
          : result === "stopped"
            ? "Stopped where asked. Close this and continue from there."
            : result === "staged"
              ? "The changes are staged. Commit them to finish."
              : done;

    /** Commits by their short id and subject. */
    const listed = (commits: { id: string; subject: string }[]) =>
      el(
        "ul",
        { class: "lost" },
        commits.map((c) => el("li", { text: `${c.id} ${c.subject}` })),
      );

    const forms: Record<string, (ref: Picked) => void> = {
      merge(ref) {
        const [noFf, noFfRow] = check("Always make a merge commit");
        const [squash, squashRow] = check("Squash into staged changes");
        void run(async () => {
          const found = await sidecar.call("graft.compare", { root, base: "HEAD", target: ref.ref });
          const clash = found.conflicts?.length
            ? ` It would conflict in ${found.conflicts.map((f) => f.path).join(", ")}.`
            : "";
          ask(
            "Merge",
            async () => {
              const { result } = await sidecar.call("graft.merge", {
                root,
                ref: ref.ref,
                noFf: noFf.checked,
                squash: squash.checked,
              });
              return outcome(result, `Merged ${ref.name}.`);
            },
            [noFfRow, squashRow],
            `Merge ${ref.name}: ${found.ahead} commits, ${found.files.length} files.${clash}`,
          );
          return null;
        });
      },
      rebase(ref) {
        void run(async () => {
          const found = await sidecar.call("graft.reset.preview", { root, target: ref.ref });
          const warn = found.pushed ? " Some are pushed already: you will need a force push." : "";
          ask(
            "Rebase",
            async () => {
              const { result } = await sidecar.call("graft.rebase", { root, onto: ref.ref });
              return outcome(result, `Rebased onto ${ref.name}.`);
            },
            [listed(found.commits)],
            `Rebase onto ${ref.name}: ${found.total} commits are replayed.${warn}`,
          );
          return null;
        });
      },
      reset(ref) {
        const mode = select("Reset mode", [
          ["mixed", "Mixed: keep the changes, unstaged"],
          ["soft", "Soft: keep the changes, staged"],
          ["hard", "Hard: discard the changes"],
        ]);
        void run(async () => {
          const found = await sidecar.call("graft.reset.preview", { root, target: ref.ref });
          const files = found.changed
            ? ` A hard reset overwrites ${found.changed} changed files (a copy goes to Local history).`
            : "";
          ask(
            "Reset",
            async () => {
              await sidecar.call("graft.reset", { root, target: ref.ref, mode: mode.value as "soft" });
              return `Reset to ${ref.name}.`;
            },
            [listed(found.commits), mode],
            `Reset the current branch to ${ref.name}: ${found.total} commits leave it.${files}`,
          );
          return null;
        });
      },
      newBranch(ref) {
        const name = input("New branch name");
        ask("Create branch", async () => {
          await sidecar.call("graft.branch.create", { root, name: name.value, start: ref.ref });
          return `Created ${name.value}.`;
        }, [name]);
      },
      newTag(ref) {
        const name = input("Tag name");
        const text = input("Message (empty for a lightweight tag)");
        const [sign, signRow] = check("Sign it");
        ask("Create tag", async () => {
          await sidecar.call("graft.tag.create", {
            root,
            name: name.value,
            target: ref.ref,
            message: text.value,
            sign: sign.checked,
          });
          return `Tagged ${name.value}.`;
        }, [name, text, signRow]);
      },
      rename(ref) {
        const to = input("New name", ref.name);
        const remote = remoteOf(ref, tags.remotes);
        const [also, alsoRow] = check(`Also rename it on ${remote}`);
        ask(
          "Rename branch",
          async () => {
            await sidecar.call("graft.branch.rename", { root, name: ref.name, to: to.value, onRemote: also.checked });
            return `Renamed to ${to.value}.`;
          },
          remote ? [to, alsoRow] : [to],
        );
      },
      upstream(ref) {
        const to = select("Upstream", [
          ["", "No upstream"],
          ...branches.remote.map((b): [string, string] => [b.name, b.name]),
        ]);
        to.value = ref.upstream ?? "";
        ask("Set upstream", async () => {
          await sidecar.call("graft.branch.upstream", {
            root,
            name: ref.name,
            ...(to.value ? { upstream: to.value } : {}),
          });
          return to.value ? `${ref.name} follows ${to.value}.` : `${ref.name} follows nothing.`;
        }, [to]);
      },
      delete(ref) {
        const remove = async (force: boolean): Promise<string | null> => {
          const found = await sidecar.call("graft.branch.delete", { root, name: ref.name, force });
          if (found.deleted) return `Deleted ${ref.name}.`;
          ask(
            "Delete anyway",
            () => remove(true),
            [listed(found.unmerged)],
            `${ref.name} has commits that are not on the current branch:`,
          );
          // `ask` cleared the line `run` had put up; nothing else is to be said.
          return null;
        };
        ask("Delete branch", () => remove(false), [], `Delete the local branch ${ref.name}?`);
      },
      deleteRemote(ref) {
        const remote = remoteOf(ref, tags.remotes);
        const name = ref.name.slice(remote.length + 1);
        ask(
          "Delete on remote",
          async () => {
            await sidecar.call("graft.branch.deleteRemote", { root, remote, name, expected: ref.id });
            return `Deleted ${name} on ${remote}.`;
          },
          [],
          `Delete ${name} on ${remote}? Others who use the remote lose it too.`,
        );
      },
      checkoutTag(ref) {
        ask(
          "Check out tag",
          async () => {
            await sidecar.call("graft.tag.checkout", { root, name: ref.name });
            return `Checked out ${ref.name}. HEAD is detached.`;
          },
          [],
          `Check out ${ref.name}? HEAD will be detached: it is on no branch.`,
        );
      },
      deleteTag(ref) {
        ask(
          "Delete tag",
          async () => {
            await sidecar.call("graft.tag.delete", { root, name: ref.name });
            return `Deleted the tag ${ref.name}.`;
          },
          [],
          `Delete the local tag ${ref.name}?`,
        );
      },
      pushTag(ref) {
        const remote = remoteSelect();
        const [all, allRow] = check("Push every tag");
        ask("Push tag", async () => {
          await sidecar.call("graft.tag.push", {
            root,
            remote: remote.value,
            ...(all.checked ? {} : { name: ref.name }),
          });
          return all.checked ? `Pushed every tag to ${remote.value}.` : `Pushed ${ref.name} to ${remote.value}.`;
        }, [remote, allRow]);
      },
      deleteRemoteTag(ref) {
        const remote = remoteSelect();
        ask(
          "Delete tag on remote",
          async () => {
            await sidecar.call("graft.tag.deleteRemote", { root, remote: remote.value, name: ref.name });
            return `Deleted ${ref.name} on ${remote.value}.`;
          },
          [remote],
          `Delete ${ref.name} on the remote? Others who use the remote lose it too.`,
        );
      },
    };

    const offer = () => {
      const ref = current();
      form.replaceChildren();
      problem.replaceChildren();
      status.textContent = ref?.worktree && !ref.current ? `Checked out in ${ref.worktree}.` : "";
      actions.replaceChildren(
        ...(ref
          ? actionsFor(ref, tags.remotes).map(([id, label]) => button(label, label, () => forms[id]?.(ref)))
          : []),
      );
    };

    /** Reads both lists, keeping the pick when it still exists. */
    const read = async () => {
      const before = current()?.ref;
      [branches, tags] = await Promise.all([
        sidecar.call("graft.branches", { root }),
        sidecar.call("graft.tags", { root }),
      ]);
      picked = pickable(branches, tags);
      const groups = (["local", "remote", "tag"] as const).map((kind) =>
        el(
          "optgroup",
          { attrs: { label: { local: "Branches", remote: "Remote branches", tag: "Tags" }[kind] } },
          picked.flatMap((p, i) =>
            p.kind === kind ? [el("option", { text: p.label, attrs: { value: String(i) } })] : [],
          ),
        ),
      );
      which.replaceChildren(...groups.filter((g) => g.childElementCount > 0));
      const at = picked.findIndex((p) => p.ref === before);
      const head = picked.findIndex((p) => p.current);
      which.value = String(at >= 0 ? at : Math.max(head, 0));
      offer();
    };

    which.addEventListener("change", offer);
    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Branches and tags" } }, [
        which,
        actions,
        form,
        status,
        problem,
        el("div", { class: "actions" }, [button("Close", "Close", done)]),
      ]),
    );
    void read().catch((error) => problem.replaceChildren(alert(message(error))));
  };
}
