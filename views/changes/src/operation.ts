// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The banner of a merge, rebase, cherry-pick or revert that stopped: where it is, with Continue, Skip and Abort. */

import type { OperationProgress } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";
import type { ToolbarStore } from "./toolbar.ts";

const NAMES: Record<OperationProgress["operation"], string> = {
  merge: "Merge",
  rebase: "Rebase",
  cherryPick: "Cherry-pick",
  revert: "Revert",
  am: "Apply patches",
  bisect: "Bisect",
};

export function describe(progress: OperationProgress): string {
  const { operation, step, steps, conflicts } = progress;
  const at = step !== null && steps !== null ? ` ${step}/${steps}` : "";
  const state =
    conflicts === 0
      ? "ready to continue"
      : `${conflicts} ${conflicts === 1 ? "file" : "files"} in conflict: fix and stage ${conflicts === 1 ? "it" : "them"}`;
  return `${NAMES[operation]}${at} in progress, ${state}.`;
}

export function mountOperation(
  host: HTMLElement,
  sidecar: Sidecar,
  root: string,
  toolbar: ToolbarStore,
  changed: () => void,
): () => void {
  let seen: unknown = null;
  let asked = 0;

  const show = async () => {
    const mine = ++asked;
    const { progress } = await sidecar.call("graft.operation.status", { root });
    if (mine !== asked) return;
    if (!progress || progress.operation === "bisect") {
      host.replaceChildren();
      return;
    }
    const problem = el("p", { class: "problem", attrs: { role: "alert" } });
    problem.hidden = true;
    const act = (label: string, action: "continue" | "skip" | "abort") => {
      const b = button(label, `${label} the ${NAMES[progress.operation].toLowerCase()}`, () => {
        b.disabled = true;
        sidecar
          .call("graft.operation.resume", { root, action })
          .then(
            () => Promise.all([toolbar.refresh(), show()]).then(changed),
            (error) => {
              problem.hidden = false;
              problem.textContent = error instanceof Error ? error.message : String(error);
            },
          )
          .finally(() => {
            b.disabled = false;
          });
      });
      return b;
    };
    host.replaceChildren(
      el("div", { class: "operation", attrs: { role: "region", "aria-label": "Operation in progress" } }, [
        el("p", { text: describe(progress) }),
        el("div", { class: "actions" }, [
          act("Continue", "continue"),
          ...(progress.operation === "merge" ? [] : [act("Skip", "skip")]),
          act("Abort", "abort"),
        ]),
        problem,
      ]),
    );
  };

  const look = () => {
    const snapshot = toolbar.state.snapshot;
    if (snapshot === seen) return;
    seen = snapshot;
    if (snapshot?.operation) void show().catch(() => {});
    else {
      asked += 1;
      host.replaceChildren();
    }
  };
  const stop = toolbar.subscribe(look);
  look();
  return stop;
}
