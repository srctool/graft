// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The agents page's DOM: the list, the new task form, and the picked agent with what can be done with it. */

import type { AgentWorktree } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { branchFor, LAUNCHERS, type Launcher, launchCommand, type Shell } from "./launch.ts";
import type { ReviewStore } from "./review.ts";
import { mountReview } from "./review-view.ts";
import type { AgentsStore, State } from "./store.ts";
import { agentName, isActive, overlapping, workOf } from "./summary.ts";

export interface AgentsHooks {
  /** The worktree as a project of its own. */
  open(path: string): Promise<void>;
  copy(text: string): Promise<void>;
  shell: Shell;
}

export function mountAgents(
  host: HTMLElement,
  store: AgentsStore,
  review: ReviewStore,
  hooks: AgentsHooks,
): () => void {
  const add = button("New agent task", "New agent task", () => store.add(!store.state.adding));
  const bar = el("div", { class: "bar" }, [el("h1", { class: "title", text: "Agents" }), add]);
  const note = el("p", { class: "note", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });

  const task = el("textarea", { attrs: { "aria-label": "Task for the agent", rows: "3" } });
  const branch = el("input", { attrs: { type: "text", "aria-label": "Branch", spellcheck: "false" } });
  const base = el("input", {
    attrs: { type: "text", "aria-label": "Base branch", list: "agent-bases", spellcheck: "false" },
  });
  const bases = el("datalist", { attrs: { id: "agent-bases" } });
  // The branch follows the task until it is typed over.
  let named = false;
  task.addEventListener("input", () => {
    if (!named) branch.value = branchFor(task.value);
  });
  branch.addEventListener("input", () => {
    named = branch.value !== "";
  });
  // Not a `<form>`: the host's frame is sandboxed, and a sandbox without `allow-forms` submits none.
  const create = () => {
    if (!branch.value.trim()) return branch.focus();
    // An empty base is what is checked out here.
    const from = base.value.trim() || store.state.current || "HEAD";
    void store.create(from, branch.value.trim(), task.value).then((made) => {
      if (!made) return;
      for (const field of [task, branch, base]) field.value = "";
      named = false;
    });
  };
  const form = el("div", { class: "new", attrs: { role: "form", "aria-label": "New agent task" } }, [
    el("label", {}, [el("span", { text: "Task" }), task]),
    el("label", {}, [el("span", { text: "Branch" }), branch]),
    el("label", {}, [el("span", { text: "Base" }), base]),
    bases,
    button("Create worktree", "Create worktree", create),
  ]);
  for (const field of [branch, base]) {
    field.addEventListener("keydown", (event) => {
      if ((event as KeyboardEvent).key !== "Enter") return;
      event.preventDefault();
      create();
    });
  }

  const list = el("ul", { class: "agents", attrs: { "aria-label": "Agent worktrees" } });
  const detail = el("section", { class: "detail", attrs: { "aria-label": "Agent" } });
  const reviewed = el("section", { class: "review", attrs: { "aria-label": "Review" } });
  host.replaceChildren(
    bar,
    note,
    problem,
    form,
    el("div", { class: "columns" }, [list, el("div", { class: "picked" }, [detail, reviewed])]),
  );
  const stopReview = mountReview(reviewed, review, hooks);

  let drawnList = "";
  let drawnDetail = "";

  const badges = (agent: AgentWorktree) => [
    ...(isActive(agent, Date.now()) ? [el("span", { class: "badge active", text: "active" })] : []),
    ...(overlapping(agent) > 0 ? [el("span", { class: "badge overlap", text: "overlap" })] : []),
  ];

  function row(agent: AgentWorktree, picked: boolean): HTMLElement {
    const node = el("button", { attrs: { type: "button", "aria-pressed": String(picked), title: agent.path } }, [
      el("span", { class: "name", text: agentName(agent) }),
      ...badges(agent),
      el("span", { class: "work", text: `from ${agent.base} · ${workOf(agent)}` }),
    ]);
    node.addEventListener("click", () => store.pick(agent.path));
    return el("li", {}, [node]);
  }

  function details(agent: AgentWorktree): HTMLElement[] {
    const prompt = el("textarea", { attrs: { "aria-label": "Task", rows: "2" } });
    prompt.value = store.state.prompts.get(agent.path) ?? "";
    const launcher = el(
      "select",
      { attrs: { "aria-label": "Launcher" } },
      LAUNCHERS.map(([value, text]) => el("option", { text, attrs: { value } })),
    );
    const command = el("code", { class: "command" });
    const show = () => {
      store.setPrompt(agent.path, prompt.value);
      command.textContent = launchCommand(launcher.value as Launcher, agent.path, prompt.value, hooks.shell);
    };
    prompt.addEventListener("input", show);
    launcher.addEventListener("change", show);
    show();
    const confirm = el("div", { class: "confirm" });
    const discard = button("Discard…", `Discard ${agentName(agent)}`, () => {
      const go = button("Discard", "Discard the worktree", () => void store.discard(agent.path));
      confirm.replaceChildren(
        el("p", { text: "Remove this worktree? Uncommitted work is stashed first, and the branch stays." }),
        go,
        button("Keep", "Keep the worktree", () => confirm.replaceChildren()),
      );
      go.focus();
    });
    const files = agent.files.map((file) =>
      el("li", {}, [
        button(file.path, `Review ${file.path}`, () => void review.open(file.path)),
        ...(file.overlaps ? [el("span", { class: "badge overlap", text: "also changed elsewhere" })] : []),
        el("span", {
          class: "lines",
          text: file.additions === null ? "binary" : `+${file.additions} −${file.deletions ?? 0}`,
        }),
      ]),
    );
    return [
      el("h2", { text: agentName(agent) }),
      el("p", { class: "path", text: agent.path }),
      el("label", {}, [el("span", { text: "Task" }), prompt]),
      el("div", { class: "launch" }, [
        launcher,
        command,
        button("Copy", "Copy the launch command", () => {
          show();
          void hooks.copy(command.textContent ?? "").then(
            () => store.tell("Copied. Paste it into a terminal."),
            () => store.tell(null, "The command could not be copied. Select it and copy it by hand."),
          );
        }),
      ]),
      el("div", { class: "actions" }, [
        button("Open as project", "Open as project", () => {
          void hooks.open(agent.path).catch((error) => store.tell(null, `${error.message ?? error}`));
        }),
        discard,
      ]),
      confirm,
      el("h3", { text: "Changed files" }),
      agent.files.length > 0 ? el("ul", { class: "files" }, files) : el("p", { text: "Nothing changed yet." }),
    ];
  }

  function render(state: State): void {
    note.textContent = state.phase === "loading" ? "Reading…" : (state.notice ?? "");
    note.hidden = note.textContent === "";
    problem.textContent = state.problem ?? "";
    problem.hidden = problem.textContent === "";
    const opening = state.adding && form.hidden;
    form.hidden = !state.adding;
    add.setAttribute("aria-expanded", String(state.adding));
    bases.replaceChildren(...state.bases.map((name) => el("option", { attrs: { value: name } })));
    base.placeholder = state.current;
    if (opening) task.focus();
    // Drawn again only when it differs, so what is being typed and a click are not lost.
    const listKey = JSON.stringify([
      state.phase,
      state.agents,
      state.picked,
      state.agents.map((a) => badges(a).length),
    ]);
    if (listKey !== drawnList) {
      drawnList = listKey;
      list.replaceChildren(
        ...(state.agents.length > 0
          ? state.agents.map((a) => row(a, a.path === state.picked))
          : state.phase === "ready"
            ? [el("li", { class: "none", text: "No agent worktrees yet." })]
            : []),
      );
    }
    const agent = store.agent(state.picked);
    // Read again when the agent's work moved, not on every draw.
    if (JSON.stringify(agent) !== JSON.stringify(review.state.agent)) void review.show(agent);
    const detailKey = JSON.stringify(agent);
    if (detailKey !== drawnDetail) {
      drawnDetail = detailKey;
      detail.replaceChildren(...(agent ? details(agent) : []));
    }
  }

  render(store.state);
  const stop = store.subscribe(render);
  return () => {
    stop();
    stopReview();
  };
}
