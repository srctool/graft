// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * My Work: what needs the user across all repositories, and the unread notifications. It is read every two
 * minutes while it is drawn and visible; desktop notifications come only while it is open.
 */

import type { WorkItem } from "@srctool/graft-protocol";
import {
  actionButton,
  el,
  isGithubUrl,
  onHostEvent,
  opening,
  relativeTime,
  type Sidecar,
  type ViewHost,
} from "@srctool/graft-shared";
import { type State, WorkStore } from "./store.ts";

const POLL_MS = 120_000;

function row(item: WorkItem, openBrowser: (url: string) => void): HTMLElement {
  const facts = [
    `${item.repo}#${item.number}`,
    item.author ?? "",
    item.draft ? "Draft" : "",
    item.review === "CHANGES_REQUESTED" ? "Changes requested" : item.review === "APPROVED" ? "Approved" : "",
    item.checks === "FAILURE" || item.checks === "ERROR" ? "Checks failed" : "",
    relativeTime(item.updatedAt),
  ];
  return el("li", {}, [
    actionButton(item.title, `Open ${item.repo}#${item.number}`, () => openBrowser(item.url)),
    el("span", { class: "facts", text: facts.filter(Boolean).join(" · ") }),
  ]);
}

function section(title: string, rows: HTMLElement[], empty: string): HTMLElement {
  return el("section", { attrs: { "aria-label": title } }, [
    el("h2", { text: `${title} (${rows.length})` }),
    rows.length ? el("ul", {}, rows) : el("p", { class: "none", text: empty }),
  ]);
}

function draw(app: HTMLElement, s: State, store: WorkStore, openBrowser: (url: string) => void): void {
  const refresh = actionButton("Refresh", "Read My Work again", () => void store.refresh());
  const problem = s.problem
    ? [el("p", { text: `${s.problem.message} (${s.problem.code})`, attrs: { role: "alert" } })]
    : [];
  if (!s.work) {
    const reading = el("p", { text: "Reading your work…", attrs: { role: "status" } });
    app.replaceChildren(...(s.phase === "failed" ? [...problem, refresh] : [reading]));
    return;
  }
  const inbox = s.notifications.map((n) =>
    el("li", {}, [
      actionButton(n.title, `Open ${n.title}`, () => openBrowser(n.url)),
      el("span", {
        class: "facts",
        text: `${n.repo} · ${n.reason.replaceAll("_", " ")} · ${relativeTime(n.updatedAt)}`,
      }),
      actionButton("Mark read", `Mark ${n.title} read`, () => void store.markRead(n.id).catch(() => {})),
    ]),
  );
  const notifications = section("Notifications", inbox, "Nothing unread.");
  if (s.inboxProblem) {
    const why = `The inbox could not be read (${s.inboxProblem.code}). A classic token with "notifications" can.`;
    notifications.append(el("p", { text: why }));
  }
  app.replaceChildren(
    refresh,
    ...problem,
    section(
      "Review requested",
      s.work.review.map((i) => row(i, openBrowser)),
      "Nothing waits for your review.",
    ),
    section(
      "My pull requests",
      s.work.mine.map((i) => row(i, openBrowser)),
      "You have no open pull requests.",
    ),
    section(
      "Assigned issues",
      s.work.assigned.map((i) => row(i, openBrowser)),
      "No issues are assigned to you.",
    ),
    section(
      "Mentions",
      s.work.mentioned.map((i) => row(i, openBrowser)),
      "No open mentions.",
    ),
    notifications,
  );
}

export class WorkPanel {
  readonly store: WorkStore;
  readonly #host: ViewHost;
  #stop: Array<() => void> = [];

  /** `root` says which project's account reads; `null` for the Default one. */
  constructor(host: ViewHost, sidecar: Sidecar, root: () => string | null) {
    this.#host = host;
    this.store = new WorkStore(
      {
        call: (method, params) => {
          const at = root();
          return (at ? opening(sidecar, at) : sidecar).call(method, params);
        },
      },
      root,
      (n) => {
        host.request("ui.notify", { level: "info", title: n.repo, message: n.title }).catch(() => {});
      },
    );
  }

  attach(app: HTMLElement): void {
    this.detach();
    const openBrowser = (url: string) => {
      if (isGithubUrl(url)) this.#host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
    };
    // The same answer again must not redraw: it would take the focus away.
    let drawn = "";
    const render = (s: State) => {
      const signature = JSON.stringify(s);
      if (signature === drawn) return;
      drawn = signature;
      draw(app, s, this.store, openBrowser);
    };
    render(this.store.state);
    this.#stop.push(this.store.subscribe(render));
    this.#stop.push(onHostEvent(this.#host, "srctool.graft.hostingChanged", () => void this.store.refresh()));
    const timer = setInterval(() => this.look(), POLL_MS);
    this.#stop.push(() => clearInterval(timer));
    void this.store.refresh();
  }

  detach(): void {
    for (const stop of this.#stop.splice(0).reverse()) stop();
  }

  look(): void {
    if (this.#stop.length > 0 && document.visibilityState === "visible") void this.store.refresh();
  }
}
