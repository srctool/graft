// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * **Clone** and **New repository**: one dialog for both, since a folder that is not a repository, a view with no
 * project and a command all ask the same things.
 */

import type { CloneDefaults } from "@srctool/graft-protocol";
import { button, el } from "./dom.ts";
import type { ViewHost } from "./host.ts";
import { repoPicker } from "./repo-picker.ts";
import type { Sidecar } from "./sidecar.ts";

export interface SetupOptions {
  host: ViewHost;
  sidecar: Sidecar;
  /** New repository in this folder (a `croft://` root), which is then not asked for. */
  folder?: string;
  /** The repository is made. */
  done?(): void;
}

/** The `file://` address of a folder on this machine, as Croft's `projects.open` takes it. */
export function folderUri(path: string): string {
  const forward = path.replaceAll("\\", "/");
  const parts = forward
    .split("/")
    .map((part, i) => (i === 0 && /^[A-Za-z]:$/.test(part) ? part : encodeURIComponent(part)));
  const joined = parts.join("/");
  return joined.startsWith("/") ? `file://${joined}` : `file:///${joined}`;
}

/** The folder name git would give a clone of `url`. */
export function repositoryName(url: string): string {
  const last =
    url
      .trim()
      .replace(/[/\\]+$/, "")
      .split(/[/\\:]/)
      .pop() ?? "";
  const name = last.replace(/\.git$/, "");
  return name === "." || name === ".." ? "" : name;
}

const field = (label: string, input: HTMLElement) =>
  el("label", { class: "setup-field" }, [el("span", { text: label }), input]);
const text = (value = "") => {
  const input = el("input", { attrs: { type: "text", spellcheck: "false", autocomplete: "off" } });
  input.value = value;
  return input;
};
const box = (label: string, checked = false) => {
  const input = el("input", { attrs: { type: "checkbox" } });
  input.checked = checked;
  return { input, row: el("label", { class: "setup-check" }, [input, el("span", { text: label })]) };
};

export function openSetup(kind: "clone" | "init", options: SetupOptions): void {
  const { host, sidecar } = options;
  // One at a time: the command may be chosen again while it is up.
  if (document.querySelector("dialog.setup")) return;
  const title = kind === "clone" ? "Clone a repository" : "New repository";
  const status = el("p", { class: "setup-status", attrs: { role: "status" } });
  const problem = el("p", { class: "setup-problem", attrs: { role: "alert" } });
  const profile = el("select");
  profile.append(new Option("By the folder's rules", ""));
  let defaults: CloneDefaults = { profiles: [], gitignores: [] };
  let running: string | null = null;

  const url = text();
  const folder = text(options.folder ? "" : "~/");
  let typed = false;
  folder.addEventListener("input", () => {
    typed = true;
  });
  const suggest = () => {
    if (typed || kind !== "clone") return;
    const chosen = defaults.profiles.find((p) => p.id === profile.value)?.cloneFolder;
    folder.value = `${(chosen || "~").replace(/[/\\]+$/, "")}/${repositoryName(url.value)}`;
  };
  url.addEventListener("input", suggest);
  profile.addEventListener("change", suggest);

  const shallow = box("Only the latest commit (shallow)");
  const single = box("Only the default branch");
  const submodules = box("Submodules too");
  const blobless = box("Download file contents when needed");
  const branch = text("main");
  const gitignore = el("select");
  gitignore.append(new Option("None", ""));
  const readme = box("Add a README");
  const commit = box("Make the first commit", true);

  const fields =
    kind === "clone"
      ? [
          field("Repository address", url),
          repoPicker(sidecar, (address) => {
            url.value = address;
            suggest();
          }),
          field("Folder", folder),
          field("Profile", profile),
          shallow.row,
          single.row,
          submodules.row,
          blobless.row,
        ]
      : [
          ...(options.folder ? [] : [field("Folder", folder)]),
          field("First branch", branch),
          field(".gitignore", gitignore),
          readme.row,
          commit.row,
          field("Profile", profile),
        ];
  const form = el("fieldset", {}, fields);
  const run = button(kind === "clone" ? "Clone" : "Create", kind === "clone" ? "Clone" : "Create", () => void start());
  const close = button("Cancel", "Cancel", () => {
    if (!running) return dialog.close();
    status.textContent = "Stopping…";
    void sidecar.call("graft.clone.cancel", { operation: running }).catch(() => {});
  });
  const dialog = el("dialog", { class: "setup", attrs: { "aria-label": title } }, [
    el("h2", { text: title }),
    form,
    status,
    problem,
    el("div", { class: "setup-actions" }, [close, run]),
  ]);
  // Escape must not hide a clone that goes on.
  dialog.addEventListener("cancel", (event) => {
    if (running) event.preventDefault();
  });
  dialog.addEventListener("close", () => dialog.remove());
  form.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && event.target instanceof HTMLInputElement) void start();
  });

  async function start(): Promise<void> {
    if (running !== null || run.disabled) return;
    problem.textContent = "";
    const where = options.folder ?? folder.value.trim();
    if (!where || (kind === "clone" && !url.value.trim())) {
      problem.textContent = kind === "clone" ? "Give the address and the folder." : "Give the folder.";
      return;
    }
    const chosen = profile.value ? { profile: profile.value } : {};
    form.disabled = true;
    run.disabled = true;
    status.textContent = kind === "clone" ? "Cloning… Croft's job list shows how far it is." : "Creating…";
    try {
      let made: string;
      if (kind === "clone") {
        running = `${Date.now()}-${Math.random().toString(36).slice(2)}`;
        const result = await sidecar.call("graft.clone", {
          url: url.value.trim(),
          folder: where,
          operation: running,
          ...chosen,
          options: {
            ...(shallow.input.checked ? { depth: 1 } : {}),
            singleBranch: single.input.checked,
            submodules: submodules.input.checked,
            blobless: blobless.input.checked,
          },
        });
        made = result.folder;
      } else {
        const result = await sidecar.call("graft.init", {
          folder: where,
          ...chosen,
          options: {
            branch: branch.value.trim(),
            gitignore: gitignore.value,
            readme: readme.input.checked,
            firstCommit: commit.input.checked,
          },
        });
        made = result.folder;
      }
      running = null;
      options.done?.();
      if (!options.folder) {
        // Croft asks before it opens a folder it has not seen.
        const opened = await host.request("projects.open", { uri: folderUri(made) }).then(
          () => true,
          () => false,
        );
        if (!opened) {
          status.textContent = `The repository is in ${made}. Open that folder in Croft to work on it.`;
          close.textContent = "Close";
          run.hidden = true;
          return;
        }
      }
      dialog.close();
    } catch (error) {
      running = null;
      status.textContent = "";
      problem.textContent = error instanceof Error ? error.message : String(error);
      form.disabled = false;
      run.disabled = false;
    }
  }

  document.body.append(dialog);
  dialog.showModal();
  (kind === "clone" ? url : options.folder ? branch : folder).focus();
  sidecar.call("graft.clone.defaults", {}).then(
    (found) => {
      defaults = found;
      for (const p of found.profiles) profile.append(new Option(p.name, p.id));
      for (const name of found.gitignores) gitignore.append(new Option(name, name));
      suggest();
    },
    () => {},
  );
}

/** What a command opens: the dialog's kind, or `null` when the command is another one. */
export function setupCommand(id: string): "clone" | "init" | null {
  if (id === "srctool.graft.clone") return "clone";
  return id === "srctool.graft.newRepository" ? "init" : null;
}

/** The two ways to a repository, for a screen that has none. */
export function setupButtons(options: SetupOptions): HTMLElement {
  return el("div", { class: "setup-start" }, [
    button("Clone…", "Clone a repository", () => openSetup("clone", options)),
    button("New repository…", "New repository", () => openSetup("init", options)),
  ]);
}
