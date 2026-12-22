// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The pull request's page, laid out like github.com's in Graft's style: header, the tabs Conversation, Commits,
 * Checks and Files changed, and a sidebar. Read only: nothing here writes to GitHub. Every GitHub string is set as
 * `textContent`; Markdown goes through the shared renderer, which makes no markup from text and loads no image.
 */

import type { Commit, Person, PullDetailResult, TimelineItem } from "@srctool/graft-protocol";
import {
  button,
  checksLabel,
  checksTone,
  el,
  type LinkKind,
  mountMarkdown,
  relativeTime,
  resetText,
  safeColor,
  signInForm,
  stateLabel,
} from "@srctool/graft-shared";
import { fileRow, filesPanel } from "./files.ts";
import { eventText, headline, isGithubUrl, mergeText, plural, reviewVerdict } from "./format.ts";
import type { PageState, PullStore, State, Tab } from "./store.ts";

export interface PullHooks {
  /** Opens a web link in the system browser. The view has already asked the user for a link from a description. */
  openExternal(url: string): void;
}

const TABS: ReadonlyArray<readonly [Tab, string]> = [
  ["conversation", "Conversation"],
  ["commits", "Commits"],
  ["checks", "Checks"],
  ["files", "Files changed"],
];

function action(text: string, label: string, run: () => void): HTMLButtonElement {
  const b = button(text, `${text}: ${label}`, run);
  b.classList.add("action");
  return b;
}

export function mountPull(app: HTMLElement, store: PullStore, hooks: PullHooks): () => void {
  const header = el("header", { class: "header" });
  const tabList = el("div", { class: "pull-tabs", attrs: { role: "tablist", "aria-label": "Pull request" } });
  const notice = el("div", { class: "notice", attrs: { role: "status" } });
  const linkAsk = el("div", { class: "link-ask" });
  const panel = el("div", { class: "panel", attrs: { role: "tabpanel", tabindex: "0" } });
  const side = el("aside", { class: "sidebar", attrs: { "aria-label": "Details" } });
  const columns = el("div", { class: "columns" }, [panel, side]);
  const body = el("div", { class: "body" }, [columns]);
  const state = el("div", { class: "body state-body" });
  app.replaceChildren(header, tabList, notice, linkAsk, body, state);

  const tabs = new Map<Tab, HTMLButtonElement>();
  for (const [id, text] of TABS) {
    const tab = el("button", { class: "tab", text, attrs: { type: "button", role: "tab", id: `tab-${id}` } });
    tab.addEventListener("click", () => void store.setTab(id));
    tab.addEventListener("keydown", (event) => {
      const at = TABS.findIndex(([other]) => other === id);
      const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
      if (step === 0) return;
      event.preventDefault();
      const next = TABS[(at + step + TABS.length) % TABS.length]?.[0];
      if (!next) return;
      void store.setTab(next);
      tabs.get(next)?.focus();
    });
    tabs.set(id, tab);
    tabList.append(tab);
  }

  const openLink = (link: { href: string; kind: Exclude<LinkKind, "blocked"> }) => {
    const close = () => linkAsk.replaceChildren();
    if (link.kind === "external") {
      linkAsk.replaceChildren(
        el("div", { class: "ask", attrs: { role: "alertdialog", "aria-label": "Open link" } }, [
          el("span", { text: `Open ${link.href} in your browser?` }),
          action("Open", "Open the link", () => {
            close();
            hooks.openExternal(link.href);
          }),
          action("Cancel", "Do not open the link", close),
        ]),
      );
    } else if (link.kind === "relative") {
      linkAsk.replaceChildren(
        el("div", { class: "ask", attrs: { role: "status" } }, [
          el("span", { text: "Links to files of the repository are not followed yet." }),
          action("Close", "Close this message", close),
        ]),
      );
    }
  };

  const openButton = (text: string, url: string) => {
    const b = action(text, "Open on github.com", () => hooks.openExternal(url));
    b.hidden = !isGithubUrl(url);
    return b;
  };

  const person = (p: Person | null) => el("span", { class: "person", text: p?.login ?? "Someone" });

  function markdown(source: string, empty: string): HTMLElement {
    if (source.trim() === "") return el("p", { class: "none", text: empty });
    const host = el("div", { class: "md" });
    mountMarkdown(host, source, { onLink: openLink });
    return host;
  }

  function card(who: Person | null, what: string, when: string, bodyText: string | null, empty = ""): HTMLElement {
    const head = el("div", { class: "card-head" }, [
      person(who),
      el("span", { text: ` ${what} ${relativeTime(when)}`, attrs: { title: when } }),
    ]);
    const article = el("article", { class: "card" }, [head]);
    if (bodyText !== null) article.append(el("div", { class: "card-body" }, [markdown(bodyText, empty)]));
    return article;
  }

  function timelineItem(item: TimelineItem): HTMLElement {
    if (item.kind === "comment") return card(item.author, "commented", item.createdAt, item.body, "An empty comment.");
    if (item.kind === "review") {
      const node = card(item.author, reviewVerdict(item.verdict), item.createdAt, item.body || null);
      node.classList.add("review-card", item.verdict);
      return node;
    }
    return el("p", { class: "event", text: `${eventText(item)} ${relativeTime(item.createdAt)}` });
  }

  function statusBox(s: State, detail: PullDetailResult): HTMLElement {
    const box = el("section", { class: "status-box", attrs: { "aria-label": "Status" } });
    const checks = s.checks;
    const summary = checks?.summary?.state ?? detail.request.checks?.state ?? null;
    const failing = checks?.checks.filter((c) => c.state === "failure" || c.state === "actionRequired").length ?? 0;
    const passing = checks?.checks.filter((c) => c.state === "success").length ?? 0;
    const counts =
      checks && checks.checks.length > 0
        ? ` (${passing} passed, ${failing} failed, ${plural(checks.checks.length, "check")})`
        : "";
    const line = el("p", { class: "status-line" }, [
      el("span", { class: `dot ${checksTone(summary)}`, attrs: { "aria-hidden": "true" } }),
      el("span", {
        text:
          s.checksProblem && !checks
            ? `The checks could not be read (${s.checksProblem.code}).`
            : `${checksLabel(summary)}${counts}`,
      }),
    ]);
    box.append(line, el("p", { class: "status-line merge", text: mergeText(detail) }));
    return box;
  }

  function conversation(s: State, detail: PullDetailResult): Node[] {
    const out: Node[] = [
      card(detail.request.author, "opened this", detail.request.createdAt, detail.body, "No description provided."),
      ...detail.timeline.map(timelineItem),
    ];
    if (detail.timelineTruncated) {
      out.push(el("p", { class: "none", text: "Only the first 100 entries of the conversation are shown." }));
    }
    out.push(statusBox(s, detail));
    return out;
  }

  function paged<T>(page: PageState<T>, what: string, key: "commits" | "files", row: (item: T) => HTMLElement): Node[] {
    if (page.phase === "loading" || page.phase === "idle") {
      return [el("p", { class: "empty", text: `Reading the ${what}…`, attrs: { role: "status" } })];
    }
    if (page.phase === "failed") {
      return [
        el("div", { class: "empty", attrs: { role: "alert" } }, [
          el("h2", { text: `The ${what} could not be read` }),
          el("p", { text: page.problem?.message ?? "Something went wrong." }),
          el("p", { class: "code", text: page.problem?.code ?? "" }),
          action("Retry", `Read the ${what} again`, () => void store.retryTab()),
        ]),
      ];
    }
    const count = page.total !== null ? `${page.items.length} of ${page.total}` : String(page.items.length);
    const out: Node[] = [el("p", { class: "count", text: `${count} ${what}` })];
    out.push(el("ul", { class: `rows ${key}` }, page.items.map(row)));
    if (page.next) {
      const more = action(page.loadingMore ? "Loading…" : "Load more", `Load more ${what}`, () => void store.more(key));
      more.disabled = page.loadingMore;
      out.push(more);
    }
    if (page.problem) out.push(el("p", { class: "error", text: `${page.problem.message} (${page.problem.code})` }));
    return out;
  }

  const commitRow = (commit: Commit) =>
    el("li", {}, [
      el("span", { class: "name", text: commit.headline }),
      el("span", {
        class: "meta",
        text: `${commit.author?.login ?? "Unknown"}${commit.authoredAt ? ` · ${relativeTime(commit.authoredAt)}` : ""}`,
      }),
      el("code", { class: "sha", text: commit.sha.slice(0, 7), attrs: { title: commit.sha } }),
    ]);

  function checksPanel(s: State): Node[] {
    if (!s.checks) {
      if (s.checksProblem) {
        return [
          el("div", { class: "empty", attrs: { role: "alert" } }, [
            el("h2", { text: "The checks could not be read" }),
            el("p", { text: s.checksProblem.message }),
            el("p", { class: "code", text: s.checksProblem.code }),
            action("Retry", "Read the pull request again", () => void store.refresh()),
          ]),
        ];
      }
      return [el("p", { class: "empty", text: "Reading the checks…", attrs: { role: "status" } })];
    }
    if (s.checks.checks.length === 0)
      return [el("p", { class: "empty", text: "No checks ran for this pull request." })];
    return [
      el(
        "ul",
        { class: "rows checks" },
        s.checks.checks.map((check) =>
          el("li", {}, [
            el("span", { class: `dot ${checksTone(check.state)}`, attrs: { "aria-hidden": "true" } }),
            el("span", { class: "name", text: check.name }),
            el("span", { class: "meta", text: check.summary ?? "" }),
            el("span", { class: "check-state", text: checksLabel(check.state).replace("Checks ", "") }),
          ]),
        ),
      ),
    ];
  }

  function sideSection(title: string, content: Node[], empty: string): HTMLElement {
    return el("section", {}, [
      el("h2", { text: title }),
      ...(content.length > 0 ? content : [el("p", { class: "none", text: empty })]),
    ]);
  }

  function sidebar(detail: PullDetailResult): Node[] {
    const { request } = detail;
    const people = (list: Person[]) => list.map((p) => el("p", {}, [person(p)]));
    return [
      sideSection("Reviewers", people(detail.reviewers), "No reviewers"),
      sideSection("Assignees", people(detail.assignees), "No one assigned"),
      sideSection(
        "Labels",
        request.labels.map((l) =>
          el("span", { class: "label", text: l.name, attrs: { style: `--label: #${safeColor(l.color)}` } }),
        ),
        "None yet",
      ),
      sideSection("Milestone", detail.milestone ? [el("p", { text: detail.milestone })] : [], "No milestone"),
      sideSection(
        "Linked issues",
        detail.closingIssues.map((i) => el("p", {}, [el("span", { text: `#${i.number} ${i.title}` })])),
        "None",
      ),
    ];
  }

  function headerNodes(detail: PullDetailResult): Node[] {
    const { request } = detail;
    const kind = request.draft && request.state === "open" ? "draft" : request.state;
    return [
      el("h1", { class: "title" }, [
        el("span", { text: request.title }),
        el("span", { class: "number", text: ` #${request.number}` }),
      ]),
      el("div", { class: "sub" }, [
        el("span", { class: `chip state ${kind}`, text: stateLabel(request) }),
        el("span", { class: "who", text: headline(detail) }),
        el("span", {
          class: "lines",
          text: `+${detail.additions} −${detail.deletions} in ${plural(detail.changedFiles, "file")}`,
        }),
        action("Refresh", "Read the pull request again", () => void store.refresh()),
        openButton("Open on GitHub", request.url),
      ]),
    ];
  }

  function problemNodes(s: State): Node {
    switch (s.phase) {
      case "signedOut":
        return signInForm({
          ghAvailable: s.ghAvailable,
          signingIn: s.signingIn,
          problem: s.signInProblem,
          onToken: (token) => void store.signIn(token),
          onGh: () => void store.signInWithGh(),
        });
      case "noRemote":
        return el("div", { class: "empty" }, [
          el("h2", { text: "No GitHub repository" }),
          el("p", { text: "This project has no remote on github.com, so there is no pull request to show." }),
        ]);
      case "failed": {
        const problem = s.problem;
        const limited = problem?.code === "GRAFT-S-HOSTING-RATELIMIT";
        return el("div", { class: "empty", attrs: { role: "alert" } }, [
          el("h2", { text: limited ? "GitHub's request limit is used up" : "The pull request could not be read" }),
          el("p", { text: limited ? resetText(problem.resetsAt) : (problem?.message ?? "Something went wrong.") }),
          el("p", { class: "code", text: problem?.code ?? "" }),
          action("Retry", "Read the pull request again", () => void store.load()),
        ]);
      }
      default:
        return el("p", { class: "empty", text: "Reading the pull request…", attrs: { role: "status" } });
    }
  }

  // A refresh every 20 s must not redraw what did not change: that would lose the focus and the reader's place.
  let drawn = "";
  function draw(s: State): void {
    const signature = JSON.stringify([s, new Date().getMinutes()], (key, value) =>
      key === "rateLimit" || key === "refreshing" ? undefined : value,
    );
    const refreshing = header.querySelector<HTMLButtonElement>("button");
    if (refreshing) refreshing.disabled = s.refreshing;
    if (signature === drawn) return;
    drawn = signature;

    const ready = s.phase === "ready" && s.detail !== null;
    header.hidden = tabList.hidden = body.hidden = !ready;
    state.hidden = ready;
    notice.hidden = !(ready && s.problem);
    notice.textContent =
      ready && s.problem ? `It could not be refreshed (${s.problem.code}). It may be out of date.` : "";

    for (const [id, tab] of tabs) {
      tab.setAttribute("aria-selected", String(s.tab === id));
      tab.tabIndex = s.tab === id ? 0 : -1;
    }
    panel.setAttribute("aria-labelledby", `tab-${s.tab}`);

    if (!ready || !s.detail) {
      state.replaceChildren(problemNodes(s));
      return;
    }
    const detail = s.detail;
    // The panel is drawn anew, so the control that had the focus (a file, a toggle) is found again and given it back.
    const focused = panel.contains(document.activeElement) ? document.activeElement : null;
    const key = focused?.getAttribute("data-path")
      ? `[data-path="${CSS.escape(focused.getAttribute("data-path") ?? "")}"]`
      : focused?.getAttribute("aria-label")
        ? `[aria-label="${CSS.escape(focused.getAttribute("aria-label") ?? "")}"]`
        : null;
    header.replaceChildren(...headerNodes(detail));
    switch (s.tab) {
      case "conversation":
        panel.replaceChildren(...conversation(s, detail));
        break;
      case "commits":
        panel.replaceChildren(...paged(s.commits, "commits", "commits", commitRow));
        break;
      case "checks":
        panel.replaceChildren(...checksPanel(s));
        break;
      case "files":
        panel.replaceChildren(
          ...filesPanel(s, {
            store,
            onLink: openLink,
            list: () => paged(s.files, "files", "files", fileRow(s, store)),
          }),
        );
        break;
    }
    if (key) panel.querySelector<HTMLElement>(key)?.focus();
    side.hidden = s.tab !== "conversation";
    columns.classList.toggle("wide", s.tab !== "conversation");
    side.replaceChildren(...sidebar(detail));
  }

  draw(store.state);
  return store.subscribe(draw);
}
