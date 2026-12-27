// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * My Work: what needs the user across all repositories, and the unread notifications. It is read every two
 * minutes while it is on screen; desktop notifications come only while the view is open.
 */

import type { WorkItem } from "@srctool/graft-protocol";
import {
  actionButton,
  el,
  hostSidecar,
  isGithubUrl,
  onHostEvent,
  opening,
  ProjectContext,
  parseListUri,
  relativeTime,
  ViewHost,
} from "@srctool/graft-shared";
import { type State, WorkStore } from "./store.ts";
import "@srctool/graft-shared/hosting.css";
import "@srctool/graft-shared/list.css";
import "./styles.css";

const POLL_MS = 120_000;

const host = new ViewHost();
const app = document.getElementById("app");
if (!app) throw new Error("index.html has no #app");

const context = new ProjectContext(host);
const root = () => context.current?.root ?? null;
const bridge = hostSidecar(host);
const store = new WorkStore(
  {
    call: (method, params) => {
      const at = root();
      return (at ? opening(bridge, at) : bridge).call(method, params);
    },
  },
  root,
  (n) => {
    host.request("ui.notify", { level: "info", title: n.repo, message: n.title }).catch(() => {});
  },
);

const openBrowser = (url: string) => {
  if (isGithubUrl(url)) host.request("openers.open", { uri: url, target: "system" }).catch(() => {});
};

function row(item: WorkItem): HTMLElement {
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

function draw(s: State): void {
  if (!app) return;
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
    section("Review requested", s.work.review.map(row), "Nothing waits for your review."),
    section("My pull requests", s.work.mine.map(row), "You have no open pull requests."),
    section("Assigned issues", s.work.assigned.map(row), "No issues are assigned to you."),
    section("Mentions", s.work.mentioned.map(row), "No open mentions."),
    notifications,
  );
}

// The same answer again must not redraw: it would take the focus away.
let drawn = "";
store.subscribe((s) => {
  const signature = JSON.stringify(s);
  if (signature === drawn) return;
  drawn = signature;
  draw(s);
});

host.handle("openers.handle", (params) => ({
  handled: ((params as { uris?: string[] }).uris ?? []).some((uri) => parseListUri(uri) === "work"),
}));
host.handle("lifecycle.shown", () => void store.refresh());
onHostEvent(host, "srctool.graft.hostingChanged", () => void store.refresh());
setInterval(() => {
  if (document.visibilityState === "visible") void store.refresh();
}, POLL_MS);

draw(store.state);
void context.start().then(() => store.refresh());
