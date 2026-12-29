// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The profiles dialog (Profiles): who commits in this repository, the profiles of this machine, and the change to
 * `~/.gitconfig` their rules need. It draws into the slot the Changes view asks its questions in.
 */

import type { Profile, ProfileRule, ProfileState, SigningFormat } from "@srctool/graft-protocol";
import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function input(label: string, value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

/** One rule per line: a folder starts with `~`, `/` or a drive letter; anything else is a remote. */
export function parseRules(text: string): ProfileRule[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "")
    .map((pattern) => ({ kind: /^(~|\/|[A-Za-z]:)/.test(pattern) ? "path" : "remote", pattern }));
}

/** The lines a change takes out and puts in: everything between what the two texts share at both ends. */
export function changedLines(before: string, after: string): string {
  const old = before.split("\n");
  const next = after.split("\n");
  let start = 0;
  while (start < old.length && start < next.length && old[start] === next[start]) start += 1;
  let end = 0;
  while (end < old.length - start && end < next.length - start && old.at(-1 - end) === next.at(-1 - end)) end += 1;
  return [
    ...old.slice(start, old.length - end).map((line) => `- ${line}`),
    ...next.slice(start, next.length - end).map((line) => `+ ${line}`),
  ].join("\n");
}

export function profileDialog(sidecar: Sidecar, root: string): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let state: ProfileState | null = null;
    let busy = false;
    const who = el("div", { class: "fields", attrs: { role: "group", "aria-label": "This repository" } });
    const change = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Git config" } });
    const list = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Profiles" } });
    const form = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    const run = async (call: () => Promise<ProfileState>, said = "") => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        state = await call();
        form.replaceChildren();
        draw(state);
        status.textContent = said;
      } catch (error) {
        status.textContent = "";
        const { message, code } = problemOf(error);
        problem.replaceChildren(alert(`${message} (${code})`));
      } finally {
        busy = false;
      }
    };

    const edit = (profile?: Profile) => {
      const name = input("Profile name", profile?.name);
      const userName = input("Name on commits", profile?.userName);
      const email = input("Email on commits", profile?.userEmail);
      const signing = el(
        "select",
        { attrs: { "aria-label": "Signing" } },
        [
          ["none", "Do not sign"],
          ["ssh", "Sign with an SSH key"],
          ["gpg", "Sign with GPG"],
        ].map(([value = "", text = ""]) => el("option", { text, attrs: { value } })),
      );
      signing.value = profile?.signing ?? "none";
      const signingKey = input("Signing key", profile?.signingKey);
      const sshKey = input("SSH private key file (optional)", profile?.sshKey);
      const cloneFolder = input("Folder for clones (optional)", profile?.cloneFolder);
      const rules = el("textarea", { attrs: { "aria-label": "Rules", rows: "3", spellcheck: "false" } });
      rules.value = (profile?.rules ?? []).map((r) => r.pattern).join("\n");
      form.replaceChildren(
        name,
        userName,
        email,
        signing,
        signingKey,
        sshKey,
        el("p", { class: "hint", text: "One rule per line: a folder (~/work/**) or a remote (github.com/acme/*)." }),
        rules,
        button("Save profile", "Save the profile", () => {
          void run(
            () =>
              sidecar.call("graft.profile.save", {
                root,
                profile: {
                  ...(profile ? { id: profile.id } : {}),
                  name: name.value.trim(),
                  userName: userName.value.trim(),
                  userEmail: email.value.trim(),
                  signing: signing.value as SigningFormat,
                  signingKey: signingKey.value.trim(),
                  sshKey: sshKey.value.trim(),
                  cloneFolder: cloneFolder.value.trim(),
                  rules: parseRules(rules.value),
                },
              }),
            "Saved.",
          );
        }),
      );
      name.focus();
    };

    const row = (profile: Profile, pinned: boolean) => {
      const remove = button("Delete", `Delete ${profile.name}`, () => {
        // The first press asks; the second does it.
        if (remove.textContent === "Delete") {
          remove.textContent = "Delete this profile";
          return;
        }
        void run(() => sidecar.call("graft.profile.delete", { root, id: profile.id }), "Deleted.");
      });
      const use = pinned
        ? button("Stop using here", `Stop using ${profile.name} here`, () => {
            void run(() => sidecar.call("graft.profile.pin", { root }), "This repository follows the rules again.");
          })
        : button("Use here", `Use ${profile.name} here`, () => {
            void run(() => sidecar.call("graft.profile.pin", { root, id: profile.id }), "Pinned.");
          });
      return el("div", { class: "actions" }, [
        el("span", { text: `${profile.name} <${profile.userEmail}>` }),
        use,
        button("Edit", `Edit ${profile.name}`, () => edit(profile)),
        remove,
      ]);
    };

    const draw = ({ profiles, identity, pending }: ProfileState) => {
      const profile = profiles.find((p) => p.id === identity.profile);
      const person = identity.userEmail
        ? `Commits here as ${identity.userName ?? ""} <${identity.userEmail}>`
        : "No name and email are set for commits here";
      const from = profile
        ? `${profile.name}${identity.pinned === profile.id ? ", pinned" : ""}`
        : "your own git config";
      who.replaceChildren(el("p", { text: `${person} (${from}).` }));
      if (identity.overridden) {
        who.append(
          el("p", { class: "hint", text: "This repository's own name or email beat the profile's." }),
          button("Use the profile's", "Remove the repository's name and email", () => {
            void run(() => sidecar.call("graft.profile.dropLocal", { root }), "Removed.");
          }),
        );
      }
      change.replaceChildren();
      if (pending) {
        change.append(
          el("p", { class: "hint", text: "The rules work once this is written to ~/.gitconfig:" }),
          el("pre", { class: "gitconfig", text: changedLines(pending.before, pending.after) }),
          button("Write ~/.gitconfig", "Write the change to ~/.gitconfig", () => {
            void run(() => sidecar.call("graft.profile.apply", { root, before: pending.before }), "Written.");
          }),
        );
      }
      list.replaceChildren(
        ...(profiles.length === 0 ? [el("p", { class: "hint", text: "No profiles yet." })] : []),
        ...profiles.map((p) => row(p, identity.pinned === p.id)),
        button("New profile", "New profile", () => edit()),
      );
    };

    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "Profiles" } }, [
        who,
        change,
        list,
        form,
        status,
        problem,
        button("Close", "Close", done),
      ]),
    );
    void run(() => sidecar.call("graft.profile.list", { root }));
  };
}
