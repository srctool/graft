// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** git's refusal of a folder another user owns: show the command that allows it. Graft never runs it. */

import { button, el } from "./dom.ts";
import type { ViewHost } from "./host.ts";

// Each command once: a view asks again on focus, and a closed dialog must stay closed. The message in the view
// still holds the command.
const shown = new Set<string>();

export function showTrust(host: ViewHost, command: string): void {
  if (typeof document === "undefined" || shown.has(command)) return;
  shown.add(command);
  const status = el("p", { class: "setup-status", attrs: { role: "status" } });
  const copy = button("Copy command", "Copy command", () => {
    host.request("clipboard.write", { text: command }).then(
      () => {
        status.textContent = "Copied. Run it in a terminal, then refresh.";
      },
      () => {
        status.textContent = "Couldn't copy. Select the command and copy it.";
      },
    );
  });
  const dialog = el("dialog", { class: "setup", attrs: { "aria-label": "Folder owned by another user" } }, [
    el("h2", { text: "Folder owned by another user" }),
    el("p", {
      text: "Git won't open it, because its settings could run programs as you. If you trust the folder, run this in a terminal:",
    }),
    el("pre", { class: "setup-command", text: command }),
    status,
    el("div", { class: "setup-actions" }, [button("Close", "Close", () => dialog.close()), copy]),
  ]);
  dialog.addEventListener("close", () => dialog.remove());
  document.body.append(dialog);
  dialog.showModal();
}
