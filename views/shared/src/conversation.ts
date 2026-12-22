// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * What a pull request's page and an issue's page share: the description and comments as cards, reviews and events,
 * the sidebar's sections, and the question asked before a link opens. Every GitHub string is set as `textContent`;
 * Markdown goes through the shared renderer, which makes no markup from text and loads no image. Styled by
 * `conversation.css`.
 */

import type { Label, Person, TimelineItem } from "@srctool/graft-protocol";
import { button, el } from "./dom.ts";
import { safeColor } from "./hosting.ts";
import { relativeTime } from "./hosting-format.ts";
import type { LinkKind } from "./markdown.ts";
import { mountMarkdown } from "./markdown-view.ts";

export type FollowedLink = { href: string; kind: Exclude<LinkKind, "blocked"> };

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

const who = (person: { login: string } | null) => person?.login ?? "Someone";

/** Only a github.com page may be opened from a URL that came with the data. */
export function isGithubUrl(url: string): boolean {
  return url.startsWith("https://github.com/");
}

export function reviewVerdict(verdict: Extract<TimelineItem, { kind: "review" }>["verdict"]): string {
  switch (verdict) {
    case "approved":
      return "approved these changes";
    case "changesRequested":
      return "requested changes";
    case "dismissed":
      return "had their review dismissed";
    case "pending":
      return "has a review pending";
    default:
      return "reviewed";
  }
}

export function eventText(item: Extract<TimelineItem, { kind: "event" }>): string {
  const actor = who(item.actor);
  switch (item.event) {
    case "closed":
      return `${actor} closed this`;
    case "merged":
      return `${actor} merged this`;
    case "reopened":
      return `${actor} reopened this`;
    case "readyForReview":
      return `${actor} marked this ready for review`;
    case "convertedToDraft":
      return `${actor} converted this to a draft`;
    case "labeled":
      return `${actor} added the label ${item.detail ?? ""}`.trim();
    case "unlabeled":
      return `${actor} removed the label ${item.detail ?? ""}`.trim();
  }
}

/** A button whose name a screen reader says starts with its visible text. */
export function actionButton(text: string, label: string, run: () => void): HTMLButtonElement {
  const b = button(text, `${text}: ${label}`, run);
  b.classList.add("action");
  return b;
}

/**
 * The handler for a link in a description or comment: a web link is asked about in `slot` before the system browser
 * opens it; a link to a file of the repository is not followed yet.
 */
export function linkAsker(slot: HTMLElement, openExternal: (url: string) => void): (link: FollowedLink) => void {
  const close = () => slot.replaceChildren();
  return (link) => {
    if (link.kind === "external") {
      slot.replaceChildren(
        el("div", { class: "ask", attrs: { role: "alertdialog", "aria-label": "Open link" } }, [
          el("span", { text: `Open ${link.href} in your browser?` }),
          actionButton("Open", "Open the link", () => {
            close();
            openExternal(link.href);
          }),
          actionButton("Cancel", "Do not open the link", close),
        ]),
      );
    } else if (link.kind === "relative") {
      slot.replaceChildren(
        el("div", { class: "ask", attrs: { role: "status" } }, [
          el("span", { text: "Links to files of the repository are not followed yet." }),
          actionButton("Close", "Close this message", close),
        ]),
      );
    }
  };
}

export const personName = (person: Person | null): HTMLElement => el("span", { class: "person", text: who(person) });

export function markdownBody(source: string, empty: string, onLink: (link: FollowedLink) => void): HTMLElement {
  if (source.trim() === "") return el("p", { class: "none", text: empty });
  const host = el("div", { class: "md" });
  mountMarkdown(host, source, { onLink });
  return host;
}

/** A description, comment or review: who did what and when, and its text when it has one. */
export function card(
  author: Person | null,
  what: string,
  when: string,
  body: string | null,
  onLink: (link: FollowedLink) => void,
  empty = "",
): HTMLElement {
  const head = el("div", { class: "card-head" }, [
    personName(author),
    el("span", { text: ` ${what} ${relativeTime(when)}`, attrs: { title: when } }),
  ]);
  const article = el("article", { class: "card" }, [head]);
  if (body !== null) article.append(el("div", { class: "card-body" }, [markdownBody(body, empty, onLink)]));
  return article;
}

export function timelineItem(item: TimelineItem, onLink: (link: FollowedLink) => void): HTMLElement {
  if (item.kind === "comment") {
    return card(item.author, "commented", item.createdAt, item.body, onLink, "An empty comment.");
  }
  if (item.kind === "review") {
    const node = card(item.author, reviewVerdict(item.verdict), item.createdAt, item.body || null, onLink);
    node.classList.add("review-card", item.verdict);
    return node;
  }
  return el("p", { class: "event", text: `${eventText(item)} ${relativeTime(item.createdAt)}` });
}

export function sideSection(title: string, content: Node[], empty: string): HTMLElement {
  return el("section", {}, [
    el("h2", { text: title }),
    ...(content.length > 0 ? content : [el("p", { class: "none", text: empty })]),
  ]);
}

export const peopleLines = (people: Person[]): HTMLElement[] => people.map((p) => el("p", {}, [personName(p)]));

export const labelChips = (labels: Label[]): HTMLElement[] =>
  labels.map((l) => el("span", { class: "label", text: l.name, attrs: { style: `--label: #${safeColor(l.color)}` } }));
