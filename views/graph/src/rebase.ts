// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The editor of an interactive rebase: the commits oldest first, each with what to do with it. */

import type { IntegrateResult, RebasePlanResult, Root } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";
import { ACTIONS, choose, move, problemOf, type Row, rowsOf, stepsOf } from "./rebase-plan.ts";

export function rebaseEditor(
  sidecar: Sidecar,
  root: Root,
  from: string,
  plan: RebasePlanResult,
  run: (work: () => Promise<IntegrateResult["result"]>) => void,
  close: () => void,
): HTMLElement {
  let rows: Row[] = rowsOf(plan.commits);
  let dragged: number | null = null;
  const list = el("ol", { class: "rebase-list", attrs: { "aria-label": "Commits to replay, oldest first" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  const start = button("Start rebase", "Start rebase", () =>
    run(async () => {
      const { result } = await sidecar.call("graft.rebase.interactive", {
        root,
        from,
        head: plan.head,
        steps: stepsOf(rows),
      });
      close();
      return result;
    }),
  );

  const check = () => {
    const found = problemOf(rows);
    problem.textContent = found ?? "";
    problem.hidden = found === null;
    start.disabled = found !== null;
  };

  const draw = (focus?: string) => {
    list.replaceChildren(
      ...rows.map((row, i) => {
        const action = el(
          "select",
          { attrs: { "aria-label": `What to do with ${row.subject}` } },
          ACTIONS.map(([value, text]) => el("option", { text, attrs: { value } })),
        );
        action.value = row.action;
        action.addEventListener("change", () => {
          rows = choose(rows, i, action.value as Row["action"]);
          draw(`What to do with ${row.subject}`);
        });
        const shift = (to: number, label: string) => {
          rows = move(rows, i, to);
          draw(label);
        };
        const up = button("↑", `Move ${row.subject} up`, () => shift(i - 1, `Move ${row.subject} up`));
        up.disabled = i === 0;
        const down = button("↓", `Move ${row.subject} down`, () => shift(i + 1, `Move ${row.subject} down`));
        down.disabled = i === rows.length - 1;
        const li = el("li", { attrs: { draggable: "true" } }, [
          el("span", { class: "subject", text: row.subject }),
          action,
          up,
          down,
        ]);
        li.addEventListener("dragstart", () => {
          dragged = i;
        });
        li.addEventListener("dragover", (event) => event.preventDefault());
        li.addEventListener("drop", (event) => {
          event.preventDefault();
          if (dragged === null) return;
          rows = move(rows, dragged, i);
          dragged = null;
          draw();
        });
        if (row.action === "reword" || row.action === "squash") {
          const text = el("textarea", { attrs: { "aria-label": `Message for ${row.subject}`, rows: "3" } });
          text.value = row.text;
          text.addEventListener("input", () => {
            row.text = text.value;
          });
          li.append(text);
        }
        return li;
      }),
    );
    check();
    // Drawing again drops the focus: give it back to the control that was used.
    if (focus) list.querySelector<HTMLElement>(`[aria-label="${CSS.escape(focus)}"]:not(:disabled)`)?.focus();
  };
  draw();

  return el("div", { class: "rebase", attrs: { role: "group", "aria-label": "Interactive rebase" } }, [
    ...(plan.pushed ? [el("p", { class: "hint", text: "Some are pushed already: you will need a force push." })] : []),
    list,
    problem,
    start,
    button("Cancel", "Cancel the rebase", close),
  ]);
}
