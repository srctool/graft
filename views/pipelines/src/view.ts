// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The CI page's DOM: the filters, the runs, and the picked run's jobs, annotations and actions. */

import type { Pipeline, PipelineActParams, PipelineDetail, PipelineState } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { type Filter, isLive, type PipelinesStore, type Starting, type State } from "./store.ts";

export const STATE_WORDS: Record<PipelineState, string> = {
  queued: "queued",
  running: "running",
  awaiting: "awaiting approval",
  success: "passed",
  failure: "failed",
  cancelled: "cancelled",
  skipped: "skipped",
};

export interface PipelinesHooks {
  openExternal(url: string): void;
  signIn(): void;
}

const took = (seconds: number | null) =>
  seconds === null ? "" : seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;

const mark = (state: PipelineState) => el("span", { class: `state ${state}`, text: STATE_WORDS[state] });

const select = (label: string, options: ReadonlyArray<[string, string]>) =>
  el(
    "select",
    { attrs: { "aria-label": label } },
    options.map(([value, text]) => el("option", { text, attrs: { value } })),
  );

export function mountPipelines(host: HTMLElement, store: PipelinesStore, hooks: PipelinesHooks): () => void {
  const workflow = select("Workflow", []);
  const status = select("Status", [
    ["", "Any status"],
    ["success", "Passed"],
    ["failure", "Failed"],
    ["in_progress", "Running"],
    ["queued", "Queued"],
    ["waiting", "Awaiting approval"],
  ]);
  const field = (label: string) =>
    el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  const branch = field("Branch");
  const actor = field("Actor");
  const event = field("Event");
  const controls: Array<[HTMLInputElement | HTMLSelectElement, keyof Filter]> = [
    [workflow, "workflow"],
    [status, "status"],
    [branch, "branch"],
    [actor, "actor"],
    [event, "event"],
  ];
  for (const [control, key] of controls) {
    control.addEventListener("change", () => void store.filterBy({ [key]: control.value.trim() }));
  }
  const run = button("Run workflow", "Run the selected workflow", () => {
    const picked = store.state.workflows.find((w) => `${w.id}` === workflow.value);
    if (picked) void store.start(picked);
    else store.filterBy({}).then(() => workflow.focus());
  });
  const bar = el("div", { class: "bar" }, [
    el("h1", { class: "title", text: "CI" }),
    workflow,
    status,
    branch,
    actor,
    event,
    run,
  ]);
  const note = el("p", { class: "note", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  const signIn = button("Sign in to GitHub", "Sign in to GitHub", () => hooks.signIn());
  const list = el("ul", { class: "runs", attrs: { "aria-label": "Runs" } });
  const detail = el("section", { class: "detail", attrs: { "aria-label": "Run" } });
  const form = el("div", { class: "start", attrs: { role: "form", "aria-label": "Run workflow" } });
  host.replaceChildren(
    bar,
    note,
    problem,
    signIn,
    el("div", { class: "columns" }, [list, el("div", { class: "picked" }, [form, detail])]),
  );

  const drawn = { list: "", detail: "", form: "", workflows: "" };
  const changed = (part: keyof typeof drawn, value: unknown) => {
    const key = JSON.stringify(value);
    if (drawn[part] === key) return false;
    drawn[part] = key;
    return true;
  };

  function row(pipeline: Pipeline, picked: boolean): HTMLElement {
    const node = el("button", { attrs: { type: "button", "aria-pressed": String(picked) } }, [
      mark(pipeline.state),
      el("span", { class: "name", text: `${pipeline.title} · ${pipeline.name} #${pipeline.number}` }),
      el("span", {
        class: "about",
        text: [pipeline.branch, pipeline.event, pipeline.actor, pipeline.sha.slice(0, 7)].filter(Boolean).join(" · "),
      }),
    ]);
    node.addEventListener("click", () => void store.pick(pipeline.id));
    return el("li", {}, [node]);
  }

  function details(data: PipelineDetail): HTMLElement[] {
    const { pipeline, jobs, annotations, deployments } = data;
    const act = (text: string, action: PipelineActParams["action"]) => button(text, text, () => void store.act(action));
    const actions = isLive(pipeline.state)
      ? [act("Cancel", "cancel")]
      : [
          ...(pipeline.state === "awaiting" && deployments.length === 0 ? [act("Approve run", "approve")] : []),
          act("Re-run all jobs", "rerun"),
          ...(pipeline.state === "failure" ? [act("Re-run failed jobs", "rerunFailed")] : []),
          act("Re-run with debug logging", "rerunDebug"),
        ];
    return [
      el("h2", { text: `${pipeline.title} #${pipeline.number}` }),
      el("p", {}, [mark(pipeline.state), document.createTextNode(` ${pipeline.name} · ${pipeline.branch ?? ""}`)]),
      el("div", { class: "actions" }, [
        ...actions,
        button("Open on GitHub", "Open the run on GitHub", () => hooks.openExternal(pipeline.url)),
      ]),
      ...deployments.map((d) =>
        el("div", { class: "deployment" }, [
          el("span", { text: `Waiting to deploy to ${d.environment}.` }),
          ...(d.canApprove
            ? [
                button("Approve", `Approve deployment to ${d.environment}`, () => {
                  void store.act("approveDeployment", d.environmentId);
                }),
              ]
            : []),
        ]),
      ),
      ...(annotations.length > 0
        ? [
            el("h3", { text: "Annotations" }),
            el(
              "ul",
              { class: "annotations" },
              annotations.map((a) => el("li", { text: `${a.path}:${a.line}: ${a.message} (${a.level}, ${a.job})` })),
            ),
          ]
        : []),
      el("h3", { text: "Jobs" }),
      ...jobs.map((job) => {
        const node = el("details", {}, [
          el("summary", {}, [
            mark(job.state),
            el("span", { class: "name", text: job.name }),
            el("span", { class: "about", text: took(job.seconds) }),
          ]),
          el(
            "ul",
            {},
            job.steps.map((s) =>
              el("li", {}, [
                mark(s.state),
                el("span", { class: "name", text: s.name }),
                el("span", { class: "about", text: took(s.seconds) }),
              ]),
            ),
          ),
          button("Full log", `Full log of ${job.name} on GitHub`, () => hooks.openExternal(job.url)),
        ]);
        node.open = job.state === "failure";
        return node;
      }),
    ];
  }

  function startForm(starting: Starting): HTMLElement[] {
    const ref = field("Branch or tag to run on");
    ref.value = starting.ref;
    ref.addEventListener("change", () => void store.start(starting.workflow, ref.value.trim()));
    const fields = (starting.inputs ?? []).map((input) => {
      const control =
        input.kind === "choice"
          ? select(
              input.name,
              input.options.map((o) => [o, o]),
            )
          : input.kind === "boolean"
            ? select(input.name, [
                ["false", "false"],
                ["true", "true"],
              ])
            : field(input.name);
      control.value = input.default || control.value;
      const label = el("label", {}, [
        el("span", { text: `${input.name}${input.required ? " (required)" : ""}` }),
        control,
        ...(input.description ? [el("span", { class: "about", text: input.description })] : []),
      ]);
      return { input, control, label };
    });
    return [
      el("h2", { text: `Run ${starting.workflow.name}` }),
      el("label", {}, [el("span", { text: "Branch or tag" }), ref]),
      ...fields.map((f) => f.label),
      ...(starting.inputs === null
        ? []
        : [
            button("Start", "Start the workflow", () => {
              const missing = fields.find((f) => f.input.required && !f.control.value.trim());
              if (missing) return missing.control.focus();
              const values = fields.filter((f) => f.control.value !== "");
              const inputs = Object.fromEntries(values.map((f) => [f.input.name, f.control.value]));
              void store.dispatch(ref.value.trim(), inputs);
            }),
          ]),
    ];
  }

  function render(state: State): void {
    const empty = state.phase === "ready" && state.pipelines.length === 0;
    note.textContent =
      state.phase === "loading"
        ? "Reading…"
        : state.phase === "noRemote"
          ? "This project has no GitHub remote."
          : (state.notice ?? (empty ? "No runs match." : ""));
    note.hidden = note.textContent === "";
    problem.textContent = state.problem ?? "";
    problem.hidden = problem.textContent === "";
    signIn.hidden = state.phase !== "signedOut";
    if (changed("workflows", state.workflows)) {
      workflow.replaceChildren(
        el("option", { text: "Every workflow", attrs: { value: "" } }),
        ...state.workflows.map((w) => el("option", { text: w.name, attrs: { value: `${w.id}` } })),
      );
    }
    workflow.value = state.filter.workflow;
    if (changed("list", [state.pipelines, state.picked])) {
      list.replaceChildren(...state.pipelines.map((p) => row(p, p.id === state.picked)));
    }
    // The form is drawn again only when it is another one, so what is typed stays.
    if (changed("form", state.starting)) {
      form.replaceChildren(...(state.starting ? startForm(state.starting) : []));
    }
    form.hidden = !state.starting;
    if (changed("detail", state.detail)) {
      detail.replaceChildren(...(state.detail ? details(state.detail) : []));
    }
  }

  render(store.state);
  return store.subscribe(render);
}
