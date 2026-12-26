// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * `MarkdownView`: draws a {@link MarkdownDocument} (see `markdown.ts`) into the page.
 *
 * Every element is made with `createElement` and every string is set as `textContent` or a plain attribute, never
 * as HTML, so nothing in the source can become markup. What a click on a link does, and whether an image may be
 * loaded, are the caller's decisions, because they differ by place: a pull request's body, a file of a commit.
 */

import { el } from "./dom.ts";
import {
  type Block,
  exceedsLimit,
  type Inline,
  type LinkKind,
  type MarkdownDocument,
  parseMarkdown,
} from "./markdown.ts";
import { markChanges } from "./markdown-changes.ts";

export interface MarkdownHooks {
  /**
   * A link was activated. `external` ones need the user's yes before anything opens (the caller asks once);
   * `relative` ones name another file of the repository; `anchor` ones are handled here and also reported.
   */
  onLink?(link: { href: string; kind: Exclude<LinkKind, "blocked"> }): void;
  /**
   * A URL the browser may load for an image of the document (a `blob:` or `data:` URL the caller made from the
   * repository's file), or null. With no hook, or null, the image shows its description and path instead: no
   * network request is ever made from here (Markdown Preview: "no network unless remote images are on").
   */
  image?(src: string): string | null;
  /** The document was drawn into `host` (at once, or after **Render anyway**). */
  rendered?(host: HTMLElement): void;
}

function inlineNodes(nodes: Inline[], hooks: MarkdownHooks): Node[] {
  return nodes.map((n) => inlineNode(n, hooks));
}

function inlineNode(n: Inline, hooks: MarkdownHooks): Node {
  switch (n.t) {
    case "text":
      return document.createTextNode(n.text);
    case "code":
      return el("code", { text: n.text });
    case "em":
      return el("em", {}, inlineNodes(n.c, hooks));
    case "strong":
      return el("strong", {}, inlineNodes(n.c, hooks));
    case "del":
      return el("del", {}, inlineNodes(n.c, hooks));
    case "ins":
      return el("ins", {}, inlineNodes(n.c, hooks));
    case "cut":
      return el("del", { class: "md-cut", text: n.text });
    case "softbreak":
      return document.createTextNode("\n");
    case "break":
      return document.createElement("br");
    case "image": {
      const url = hooks.image?.(n.src) ?? null;
      if (url) return el("img", { attrs: { src: url, alt: n.alt, title: n.title || n.src } });
      // Not loaded: say what it is and where it points, so a reader can see what the author meant.
      const label = n.alt === "" ? "image" : n.alt;
      return el("span", {
        class: "md-image",
        text: `[${label}]`,
        attrs: { role: "img", "aria-label": `${label} (not shown)`, title: n.src },
      });
    }
    case "link": {
      // The real target is on the link (its tooltip), so a label can't hide where it goes (Threat Model T5).
      const a = el(
        "a",
        { class: `md-link md-${n.kind}`, attrs: { href: n.href, title: n.title ? `${n.title}\n${n.href}` : n.href } },
        inlineNodes(n.c, hooks),
      );
      a.addEventListener("click", (event) => {
        // The frame is sandboxed and a click must not navigate it: the caller decides, after asking where it needs to.
        event.preventDefault();
        if (n.kind === "anchor") {
          findAnchor(a, n.href.slice(1))?.scrollIntoView({ block: "start" });
        }
        hooks.onLink?.({ href: n.href, kind: n.kind });
      });
      return a;
    }
  }
}

/** The heading a `#fragment` names, inside the same rendered document. */
function findAnchor(from: HTMLElement, id: string): HTMLElement | null {
  const root = from.closest(".markdown");
  if (!root) return null;
  for (const heading of root.querySelectorAll<HTMLElement>("[data-anchor]")) {
    if (heading.dataset.anchor === decodeURIComponent(id)) return heading;
  }
  return null;
}

function blockNode(b: Block, hooks: MarkdownHooks): Node {
  switch (b.t) {
    case "heading": {
      const tag = `h${Math.min(Math.max(b.level, 1), 6)}` as "h1";
      const h = el(tag, {}, inlineNodes(b.c, hooks));
      h.dataset.anchor = b.id;
      return h;
    }
    case "paragraph":
      return el("p", { class: b.tight ? "tight" : "" }, inlineNodes(b.c, hooks));
    case "code": {
      const code = el("code", { text: b.text });
      if (b.lang !== "") code.dataset.lang = b.lang;
      return el("pre", {}, [code]);
    }
    case "quote":
      return el(
        "blockquote",
        {},
        b.c.map((x) => blockNode(x, hooks)),
      );
    case "hr":
      return document.createElement("hr");
    case "added":
      return el(
        "div",
        { class: "md-added", attrs: { role: "group", "aria-label": "Added" } },
        b.c.map((x) => blockNode(x, hooks)),
      );
    case "removed":
      // Collapsed: the new version reads on without it.
      return el("details", { class: "md-removed" }, [
        el("summary", { text: "Removed" }),
        ...b.c.map((x) => blockNode(x, hooks)),
      ]);
    case "list": {
      const list = el(b.ordered ? "ol" : "ul", { class: b.tight ? "tight" : "" });
      if (b.ordered && b.start !== 1) list.setAttribute("start", String(b.start));
      for (const item of b.items) {
        const li = el(
          "li",
          { class: item.task ? "task" : "" },
          item.c.map((x) => blockNode(x, hooks)),
        );
        if (item.task) {
          // Shown, not clickable: Graft reads Markdown, it doesn't edit it.
          const box = el("input", {
            attrs: { type: "checkbox", disabled: "", "aria-label": item.task === "done" ? "Done" : "Not done" },
          });
          box.checked = item.task === "done";
          li.prepend(box);
        }
        if (item.mark) {
          li.classList.add(`md-${item.mark}`);
          li.setAttribute("aria-label", item.mark === "added" ? "Added" : "Removed");
        }
        list.append(li);
      }
      return list;
    }
    case "table": {
      const cell = (tag: "th" | "td", c: { align: string | null; c: Inline[] }) => {
        const node = el(tag, {}, inlineNodes(c.c, hooks));
        if (tag === "th") node.setAttribute("scope", "col");
        if (c.align) node.style.textAlign = c.align;
        return node;
      };
      const head = el("thead", {}, [
        el(
          "tr",
          {},
          b.head.map((c) => cell("th", c)),
        ),
      ]);
      const body = el(
        "tbody",
        {},
        b.rows.map((row, k) => {
          const mark = b.marks?.[k];
          return el(
            "tr",
            mark ? { class: `md-${mark}`, attrs: { "aria-label": mark === "added" ? "Added" : "Removed" } } : {},
            row.map((c) => cell("td", c)),
          );
        }),
      );
      return el("table", {}, [head, body]);
    }
    case "frontmatter": {
      // The note: shown as a collapsed key-value block, not as text.
      const rows = b.entries.map((e) =>
        el("div", { class: "md-front-row" }, [
          el("span", { class: "md-front-key", text: e.key ?? "" }),
          el("span", { class: "md-front-value", text: e.value }),
        ]),
      );
      return el("details", { class: "md-front" }, [el("summary", { text: "Front matter" }), ...rows]);
    }
  }
}

/** The document as DOM nodes. */
export function renderMarkdown(doc: MarkdownDocument, hooks: MarkdownHooks = {}): HTMLElement {
  return el(
    "div",
    { class: "markdown" },
    doc.blocks.map((b) => blockNode(b, hooks)),
  );
}

/**
 * Parses `source` and draws it into `host`. Over the size limit it shows a notice with **Render anyway**, so a huge
 * file never freezes the view by surprise; **Diff** (the caller's other mode) is always there.
 */
export function mountMarkdown(host: HTMLElement, source: string, hooks: MarkdownHooks = {}, old?: string): void {
  const read = () => (old === undefined ? parseMarkdown(source) : markChanges(old, source));
  const draw = () => {
    host.replaceChildren(renderMarkdown(read(), hooks));
    hooks.rendered?.(host);
  };
  if (exceedsLimit(source)) {
    const render = el("button", { text: "Render anyway", attrs: { type: "button" } });
    render.addEventListener("click", draw);
    host.replaceChildren(
      el("div", { class: "md-large", attrs: { role: "status" } }, [
        el("p", { text: "This file is large (over 1 MB), so the preview was not drawn." }),
        render,
      ]),
    );
    return;
  }
  draw();
}
