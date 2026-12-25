// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The merge editor: base, ours and theirs side by side over the result that will be staged. */

import type { ConflictResult, ConflictVersion } from "@srctool/graft-protocol";
import { button, el, pathRef, problemOf, type Sidecar, type Target } from "@srctool/graft-shared";
import { blocksOf, type Choice, take } from "./merge-text.ts";

const SIDES = { base: "Base", ours: "Ours", theirs: "Theirs" } as const;

const textOf = (version: ConflictVersion) => (version.state === "text" ? version.text : "");

function pane(name: string, version: ConflictVersion): HTMLElement {
  const note = version.state === "absent" ? "No file on this side." : "Not text: it can't be shown.";
  return el("section", { class: "side", attrs: { "aria-label": name } }, [
    el("h2", { text: name }),
    version.state === "text" ? el("pre", { text: version.text, attrs: { tabindex: "0" } }) : el("p", { text: note }),
  ]);
}

export function mountMerge(host: HTMLElement, sidecar: Sidecar): (target: Target) => Promise<void> {
  let target: Target;
  let opened: ConflictResult;
  let armed = false;

  const notice = el("p", { class: "notice", attrs: { role: "status" } });
  const body = el("div", { class: "merge-body" });
  const editor = el("textarea", { attrs: { "aria-label": "Result", spellcheck: "false" } });
  const count = el("span", { class: "count" });

  const say = (text: string) => {
    notice.textContent = text;
  };
  const params = () => ({ root: target.root, file: pathRef(target) });
  const run = async (work: () => Promise<unknown>, done: string) => {
    try {
      await work();
      body.replaceChildren();
      tools.hidden = true;
      say(done);
    } catch (error) {
      const { message, code } = problemOf(error);
      say(`${message} (${code})`);
    }
  };

  const refresh = () => {
    armed = false;
    const left = blocksOf(editor.value).length;
    count.textContent = `${left} ${left === 1 ? "conflict" : "conflicts"} left`;
    for (const b of picks) b.disabled = left === 0;
  };
  const pick = (choice: Choice) => {
    const [first] = blocksOf(editor.value);
    if (!first) return;
    editor.value = take(editor.value, first, choice);
    refresh();
    editor.setSelectionRange(first.start, first.start);
    editor.focus();
  };
  const resolve = () => {
    // A file may really hold marker lines, so it can be said twice; it is not taken on the first go.
    if (!armed && blocksOf(editor.value).length > 0) {
      armed = true;
      say("Conflict markers are still in the result. Press Mark resolved again to keep them.");
      return;
    }
    void run(
      () =>
        sidecar.call("graft.conflict.resolve", {
          ...params(),
          content: editor.value,
          before: textOf(opened.result),
        }),
      "Resolved and staged.",
    );
  };
  const whole = (side: "ours" | "theirs") =>
    void run(() => sidecar.call("graft.conflict.take", { ...params(), side }), `Took ${side} and staged it.`);

  const picks = [
    button("Use ours", "Use ours for the next conflict", () => pick("ours")),
    button("Use theirs", "Use theirs for the next conflict", () => pick("theirs")),
    button("Use both", "Use both for the next conflict", () => pick("both")),
  ];
  const mark = button("Mark resolved", "Mark resolved (Mod+Enter)", resolve);
  const external = button("Merge tool", "Open the configured merge tool", () => {
    say(`Waiting for ${opened.tool}…`);
    void run(() => sidecar.call("graft.conflict.mergetool", params()), "The merge tool finished.");
  });
  const tools = el("div", { class: "diffbar", attrs: { role: "toolbar", "aria-label": "Merge" } }, [
    count,
    ...picks,
    button("All ours", "Take the whole file from ours", () => whole("ours")),
    button("All theirs", "Take the whole file from theirs", () => whole("theirs")),
    external,
    mark,
  ]);
  const title = el("h1");
  host.replaceChildren(title, tools, notice, body);

  editor.addEventListener("input", refresh);
  host.addEventListener("keydown", (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && !tools.hidden && !mark.disabled) {
      event.preventDefault();
      resolve();
    }
  });

  return async (next) => {
    // The same file asked for again keeps what was typed.
    if (target?.root === next.root && target.path === next.path && !tools.hidden) return;
    target = next;
    title.textContent = `${next.path}: conflict`;
    body.replaceChildren();
    tools.hidden = true;
    say("Reading the file…");
    try {
      // The view can be the first one to speak to the sidecar.
      await sidecar.call("graft.open", { root: next.root });
      opened = await sidecar.call("graft.conflict.read", params());
    } catch (error) {
      const { message, code } = problemOf(error);
      say(`${message} (${code})`);
      return;
    }
    say("");
    tools.hidden = false;
    external.hidden = opened.tool === null;
    const writable = opened.result.state !== "binary";
    editor.value = textOf(opened.result);
    mark.disabled = !writable;
    for (const b of picks) b.hidden = !writable;
    count.hidden = !writable;
    body.replaceChildren(
      el(
        "div",
        { class: "sides" },
        (["base", "ours", "theirs"] as const).map((key) => pane(SIDES[key], opened[key])),
      ),
      writable ? editor : el("p", { text: "The result is not text: take one side, or use a merge tool." }),
    );
    refresh();
  };
}
