// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The Clone dialog's list of the signed-in account's repositories. A pick fills the address. */

import type { RepoChoice } from "@srctool/graft-protocol";
import { button, el } from "./dom.ts";
import type { Sidecar } from "./sidecar.ts";

export function repoPicker(sidecar: Sidecar, pick: (url: string) => void): HTMLElement {
  const search = el("input", {
    attrs: { type: "text", "aria-label": "Search your repositories", placeholder: "Name", spellcheck: "false" },
  });
  const ssh = el("input", { attrs: { type: "checkbox" } });
  const status = el("p", { class: "setup-status", attrs: { role: "status" } });
  const list = el("ul", { class: "setup-repos", attrs: { "aria-label": "Your repositories" } });
  let next: number | null = null;
  // Only the answer to the last question is shown.
  let asked = 0;
  const more = button("More", "More repositories", () => void load(next ?? 1));
  more.hidden = true;

  const row = (repo: RepoChoice) => {
    const name = repo.private ? `${repo.fullName} (private)` : repo.fullName;
    const chosen = button(name, repo.fullName, () => pick(ssh.checked ? repo.sshUrl : repo.cloneUrl));
    if (repo.description) chosen.title = repo.description;
    return el("li", {}, [chosen]);
  };

  async function load(page: number): Promise<void> {
    const query = search.value.trim();
    const mine = ++asked;
    status.textContent = "Reading your repositories…";
    more.hidden = true;
    try {
      const found = await sidecar.call("graft.hosting.repos", query ? { query } : { page });
      if (mine !== asked) return;
      if (page === 1) list.replaceChildren();
      list.append(...found.items.map(row));
      next = found.next;
      more.hidden = next === null;
      if (found.truncated) status.textContent = "Only your 1,000 most recently pushed repositories were searched.";
      else status.textContent = list.childElementCount ? "" : "No repository matches.";
    } catch (error) {
      if (mine !== asked) return;
      list.replaceChildren();
      status.textContent = error instanceof Error ? error.message : String(error);
    }
  }

  // Enter searches; it must not start the clone.
  search.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    event.stopPropagation();
    void load(1);
  });

  const panel = el("div", { class: "setup-picker" }, [
    el("div", { class: "setup-search" }, [search, button("Search", "Search", () => void load(1))]),
    el("label", { class: "setup-check" }, [ssh, el("span", { text: "Use SSH addresses" })]),
    list,
    status,
    more,
  ]);
  panel.hidden = true;
  const open = button("Choose from GitHub…", "Choose from GitHub", () => {
    panel.hidden = !panel.hidden;
    if (!panel.hidden && asked === 0) void load(1);
  });
  return el("div", { class: "setup-github" }, [open, panel]);
}
