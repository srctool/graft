// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The reflog view's DOM: the timeline and the lost commits on one side, the picked commit on the other. */

import type { LostCommit, ReflogEntry } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { type ReflogStore, type State, shortRef } from "./store.ts";

const when = (time: number) =>
  new Date(time * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "medium" });

const short = (hash: string) => hash.slice(0, 7);

export function mountReflog(host: HTMLElement, store: ReflogStore): () => void {
  const filter = el("select", { attrs: { "aria-label": "Ref" } });
  filter.addEventListener("change", () => void store.show(filter.value));
  const find = button("Find lost commits", "Find lost commits", () => void store.findLost());
  const bar = el("div", { class: "bar" }, [el("h1", { class: "title", text: "Reflog" }), filter, find]);
  const problem = el("div", { class: "problem-slot" });
  const lost = el("section", { class: "lost", attrs: { "aria-label": "Lost commits" } });
  const list = el("ul", { class: "list moves", attrs: { "aria-label": "Moves" } });
  const more = button("Load more", "Load more", () => void store.more());
  const side = el("div", { class: "timeline" }, [lost, list, more]);
  const detail = el("section", { class: "detail", attrs: { "aria-label": "Commit" } });
  const status = el("div", { class: "foot", attrs: { role: "status", "aria-live": "polite" } });
  host.replaceChildren(bar, problem, el("div", { class: "columns" }, [side, detail]), status);
  /** What the detail asks about before it is done: a restore, or a new branch's name. */
  let asking: "restore" | "branch" | null = null;
  let name = "";

  function row(hash: string, branch: string | null, title: string, meta: string, current: boolean): HTMLElement {
    const pick = el("button", { class: "row", attrs: { type: "button", "aria-current": String(current) } }, [
      el("span", { class: "name", text: title }),
      el("span", { class: "meta", text: meta }),
    ]);
    pick.addEventListener("click", () => {
      asking = null;
      name = "";
      void store.pick({ hash, branch });
    });
    return el("li", {}, [pick]);
  }

  const moveRow = (e: ReflogEntry, state: State) => {
    const branch = e.ref === "HEAD" ? null : shortRef(e.ref);
    const move = e.old ? `${short(e.old)} → ${short(e.new)}` : short(e.new);
    const current = state.picked?.hash === e.new && state.picked.branch === branch;
    return row(e.new, branch, e.message || "(no message)", `${branch ?? "HEAD"} · ${move} · ${when(e.time)}`, current);
  };

  const lostRow = (c: LostCommit, state: State) =>
    row(
      c.hash,
      null,
      c.subject || "(no message)",
      `${short(c.hash)} · ${c.author} · ${when(c.time)}`,
      state.picked?.hash === c.hash,
    );

  function actions(state: State, hash: string, branch: string | null): Node[] {
    if (asking === "restore" && branch) {
      return [
        el("span", {
          text: `Put ${branch} back on ${short(hash)}? Commits it has now stay in the reflog, so it can be undone.`,
        }),
        button("Restore", `Restore ${branch}`, () => {
          asking = null;
          void store.restore(branch, hash);
        }),
        button("Cancel", "Cancel", () => {
          asking = null;
          render(store.state);
        }),
      ];
    }
    if (asking === "branch") {
      const input = el("input", { attrs: { type: "text", "aria-label": "Branch name", placeholder: "Branch name" } });
      input.value = name;
      input.addEventListener("input", () => {
        name = input.value;
      });
      const form = el("form", {}, [input, el("button", { text: "Create", attrs: { type: "submit" } })]);
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        if (!name.trim()) return;
        asking = null;
        void store.createBranch(name, hash);
      });
      return [
        form,
        button("Cancel", "Cancel", () => {
          asking = null;
          render(store.state);
        }),
      ];
    }
    const ask = (what: "restore" | "branch") => {
      asking = what;
      render(store.state);
      detail.querySelector("input")?.focus();
    };
    const all = [
      button("Checkout", "Check out this commit", () => void store.checkout(hash)),
      button("Create branch here", "Create branch here", () => ask("branch")),
      ...(branch ? [button(`Restore ${branch} to here`, `Restore ${branch} to here`, () => ask("restore"))] : []),
    ];
    for (const node of all) node.disabled = state.busy;
    return all;
  }

  function detailNodes(state: State): Node[] {
    if (!state.picked) return [el("p", { class: "empty", text: "Pick an entry to see the commit." })];
    const { hash, branch } = state.picked;
    const bar = el("div", { class: "actions" }, actions(state, hash, branch));
    const details = state.details;
    if (!details) return [bar, el("p", { class: "empty", text: "Reading…" })];
    return [
      bar,
      el("h2", { text: details.subject }),
      el("p", { class: "meta", text: `${short(details.id)} · ${details.author.name}` }),
      el("pre", { class: "message", text: details.message }),
      el(
        "ul",
        { class: "files", attrs: { "aria-label": "Changed files" } },
        details.files.map((f) => el("li", { text: f.path })),
      ),
    ];
  }

  const drawn = new Map<HTMLElement, string>();
  /** Whether `part` has something else to show than it last drew. */
  function changed(part: HTMLElement, from: unknown[]): boolean {
    const key = JSON.stringify(from);
    if (drawn.get(part) === key) return false;
    drawn.set(part, key);
    return true;
  }

  function render(state: State): void {
    find.disabled = state.searching;
    status.textContent = state.notice ?? (state.searching ? "Looking for lost commits…" : "");
    problem.replaceChildren(
      ...(state.problem ? [el("p", { class: "problem", text: state.problem, attrs: { role: "alert" } })] : []),
    );
    const options = ["", ...state.refs];
    if (filter.options.length !== options.length || options.some((v, i) => filter.options[i]?.value !== v)) {
      filter.replaceChildren(
        ...options.map((v) => el("option", { text: v === "" ? "All refs" : shortRef(v), attrs: { value: v } })),
      );
    }
    filter.value = state.filter;
    lost.hidden = state.lost === null;
    // Each part is drawn again only when what it shows changed, so a click on its way to another part is not lost.
    if (state.lost && changed(lost, [state.lost, state.picked])) {
      lost.replaceChildren(
        el("h2", { text: "Lost commits" }),
        state.lost.length === 0
          ? el("p", { class: "empty", text: "Every commit is still reached by a branch, a tag or the reflog." })
          : el(
              "ul",
              { class: "list" },
              state.lost.map((c) => lostRow(c, state)),
            ),
      );
    }
    if (changed(list, [state.phase, state.entries, state.total, state.picked])) {
      if (state.phase === "loading") list.replaceChildren(el("li", { class: "empty", text: "Reading…" }));
      else if (state.phase === "ready" && state.total === 0 && state.entries.length === 0)
        list.replaceChildren(el("li", { class: "empty", text: "The reflog is empty." }));
      else list.replaceChildren(...state.entries.map((e) => moveRow(e, state)));
    }
    more.hidden = state.entries.length >= state.total;
    if (changed(detail, [state.picked, state.details, state.busy, asking]))
      detail.replaceChildren(...detailNodes(state));
  }

  render(store.state);
  return store.subscribe(render);
}
