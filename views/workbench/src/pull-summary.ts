// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A pull request at a glance, in the right panel (S2b-5): title, state, head → base, review and checks, and "Open"
 * for its page. Everything from GitHub is put in with `textContent`.
 */

import type { ChangeRequest, Check } from "@srctool/graft-protocol";
import {
  button,
  checksLabel,
  checksTone,
  el,
  type Problem,
  problemOf,
  reviewLabel,
  type Sidecar,
  stateLabel,
} from "@srctool/graft-shared";

export interface SummaryHooks {
  open(root: string, number: number): void;
  close(): void;
}

interface Read {
  request: ChangeRequest;
  checks: Check[];
}

export class PullSummary {
  readonly #element: HTMLElement;
  readonly #sidecar: Sidecar;
  readonly #hooks: SummaryHooks;
  #current: { root: string; number: number } | null = null;
  #generation = 0;
  /** What is on screen: the same again is not drawn, so that a click keeps its button. */
  #drawn = "";

  constructor(element: HTMLElement, sidecar: Sidecar, hooks: SummaryHooks) {
    this.#element = element;
    this.#sidecar = sidecar;
    this.#hooks = hooks;
  }

  async show(root: string, number: number): Promise<void> {
    this.#current = { root, number };
    this.#drawn = "";
    this.#element.replaceChildren(el("p", { text: `Reading #${number}…`, attrs: { role: "status" } }));
    await this.#read();
  }

  /** Read again; the old summary stays until the new one is there. */
  look(): void {
    if (this.#current) void this.#read();
  }

  async #read(): Promise<void> {
    const current = this.#current;
    if (!current) return;
    const generation = ++this.#generation;
    const { root, number } = current;
    try {
      const { target: repo } = await this.#sidecar.call("graft.hosting.repo", { root });
      if (!repo) throw new Error("This project has no remote on github.com.");
      const [detail, checks] = await Promise.all([
        this.#sidecar.call("graft.pulls.get", { repo, number }),
        this.#sidecar.call("graft.pulls.checks", { repo, number }),
      ]);
      if (generation === this.#generation) this.#draw({ request: detail.request, checks: checks.checks });
    } catch (error) {
      // A summary that is there stays when reading it again fails.
      if (generation === this.#generation && this.#drawn === "") this.#fail(problemOf(error));
    }
  }

  #close(): HTMLButtonElement {
    return button("Close", "Close the summary", () => {
      this.#current = null;
      this.#hooks.close();
    });
  }

  #fail(problem: Problem): void {
    this.#element.replaceChildren(
      el("p", { text: problem.message, attrs: { role: "alert" } }),
      el("p", { class: "code", text: problem.code }),
      button("Retry", "Retry", () => this.look()),
      this.#close(),
    );
  }

  #draw(read: Read): void {
    const current = this.#current;
    const key = JSON.stringify(read);
    if (!current || key === this.#drawn) return;
    this.#drawn = key;
    const pull = read.request;
    const review = reviewLabel(pull.review);
    const checks = el("ul", { attrs: { "aria-label": "Checks" } });
    for (const check of read.checks) {
      checks.append(
        el("li", {}, [
          el("span", { class: `dot ${checksTone(check.state)}`, attrs: { "aria-hidden": "true" } }),
          el("span", { text: `${check.name}: ${checksLabel(check.state).replace(/^Checks /, "")}` }),
        ]),
      );
    }
    this.#element.replaceChildren(
      el("h2", { text: `#${pull.number} ${pull.title}` }),
      el("p", { text: stateLabel(pull) }),
      el("p", { text: `${pull.headRef} → ${pull.baseRef}` }),
      el("p", { text: review ?? "No review yet" }),
      read.checks.length === 0 ? el("p", { text: "No checks" }) : checks,
      button("Open", `Open #${pull.number}`, () => this.#hooks.open(current.root, current.number)),
      this.#close(),
    );
  }
}
