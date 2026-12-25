// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A rendered Markdown file and what can be done in it: a web link asks first, a link to another Markdown file of
 * the repository opens it at the same revision with a way back, and images of the repository are read from that
 * revision. Nothing here reaches the network.
 */

import { button, el } from "./dom.ts";
import { isMarkdownPath } from "./markdown.ts";
import { resolveRelative } from "./markdown-links.ts";
import { type MarkdownHooks, mountMarkdown } from "./markdown-view.ts";
import type { Sidecar } from "./sidecar.ts";
import type { Side } from "./target.ts";

export interface PaneReads {
  /** The text of another file, on the side the shown file is read from. */
  read(path: string): Promise<string>;
  /** A `data:` URL of an image on that side, or null when there is none to show. */
  image(path: string): Promise<string | null>;
  /** Opens a web link. The pane has already asked. */
  openExternal?(url: string): Promise<void>;
}

/** The reads of one side of a repository, for the pane. */
export function repoReads(sidecar: Sidecar, at: () => { root: string; side: Side }): Pick<PaneReads, "read" | "image"> {
  return {
    read: async (path) => (await sidecar.call("graft.file", { ...at(), path })).text,
    image: async (path) => {
      const image = await sidecar.call("graft.file.image", { ...at(), path });
      return `data:${image.mime};base64,${image.base64}`;
    },
  };
}

export interface Shown {
  /** Whose images and links these are; a different key drops the pages followed from the last one. */
  key: string;
  path: string;
  text: string;
  /** The old version, to mark what changed. */
  old?: string | undefined;
  note?: string | null | undefined;
}

export interface MarkdownPane {
  readonly element: HTMLElement;
  show(shown: Shown): void;
}

export function createMarkdownPane(reads: PaneReads): MarkdownPane {
  const ask = el("div", { class: "problem-slot" });
  const bar = el("div", { class: "md-bar" });
  const body = el("div", { class: "preview-page" });
  const element = el("div", { class: "md-pane" }, [ask, bar, body]);
  let root: Shown | null = null;
  /** The pages followed from `root`, newest last. */
  let followed: { path: string; text: string }[] = [];
  /** Why the last link could not be followed. */
  let problem: string | null = null;
  let images = new Map<string, Promise<string | null>>();

  const current = () => followed.at(-1)?.path ?? root?.path ?? "";

  async function loadImages(host: HTMLElement, from: string): Promise<void> {
    for (const span of host.querySelectorAll<HTMLElement>("span.md-image")) {
      const target = resolveRelative(from, span.title);
      if (!target) continue;
      let url = images.get(target.path);
      if (!url) {
        url = reads.image(target.path).catch(() => null);
        images.set(target.path, url);
      }
      void url.then((data) => {
        const alt = span.getAttribute("aria-label")?.replace(/ \(not shown\)$/, "") ?? "image";
        if (data) span.replaceWith(el("img", { attrs: { src: data, alt, title: target.path } }));
        else span.append(document.createTextNode(` ${target.path}`));
      });
    }
  }

  function draw(fragment = ""): void {
    if (!root) return;
    ask.replaceChildren();
    const page = followed.at(-1);
    const from = current();
    const items: Node[] = [];
    if (page) {
      items.push(
        button("Back", "Back to the file before", () => {
          followed.pop();
          problem = null;
          draw();
        }),
        el("span", { class: "md-path", text: page.path }),
      );
    }
    const note = problem ?? (page ? null : (root.note ?? null));
    if (note) items.push(el("p", { class: "preview-note", text: note, attrs: { role: "status" } }));
    bar.replaceChildren(...items);
    const hooks: MarkdownHooks = { onLink, rendered: (host) => void loadImages(host, from) };
    mountMarkdown(body, page?.text ?? root.text, hooks, page ? undefined : root.old);
    if (fragment) {
      for (const heading of body.querySelectorAll<HTMLElement>("[data-anchor]")) {
        if (heading.dataset.anchor === fragment) heading.scrollIntoView({ block: "start" });
      }
    }
  }

  async function follow(href: string): Promise<void> {
    const target = resolveRelative(current(), href);
    const shownFor = root;
    let why: string | null = null;
    if (!target) why = "That link leads out of the repository.";
    else if (!isMarkdownPath(target.path)) why = `${target.path} is not a Markdown file, so it is not opened here.`;
    else {
      try {
        const text = await reads.read(target.path);
        if (shownFor !== root) return;
        followed.push({ path: target.path, text });
        problem = null;
        draw(target.fragment);
        return;
      } catch (error) {
        why = `${target.path}: ${error instanceof Error ? error.message : String(error)}`;
      }
    }
    if (shownFor !== root) return;
    problem = why;
    draw();
  }

  function onLink(link: { href: string; kind: "anchor" | "external" | "relative" }): void {
    if (link.kind === "relative") void follow(link.href);
    if (link.kind !== "external") return;
    const url = link.href;
    const close = () => ask.replaceChildren();
    ask.replaceChildren(
      el("div", { class: "problem", attrs: { role: "alertdialog", "aria-label": "Open link" } }, [
        el("p", { text: `Open ${url} in your browser?` }),
        el("div", { class: "actions" }, [
          button("Open", "Open the link", () => {
            close();
            void reads.openExternal?.(url);
          }),
          button("Cancel", "Cancel", close),
        ]),
      ]),
    );
  }

  return {
    element,
    show(shown) {
      const same = root?.key === shown.key && root.path === shown.path;
      if (same && root?.text === shown.text && root.old === shown.old && root.note === shown.note) return;
      if (!same) followed = [];
      // The files may have changed with the text: the images are read again.
      images = new Map();
      problem = null;
      root = shown;
      if (!same || followed.length === 0) draw();
    },
  };
}
