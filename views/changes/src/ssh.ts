// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The SSH keys dialog (SSH): the keys of `~/.ssh`, a new one, the agent, and a test of a host with its key to
 * trust. A passphrase goes straight to the sidecar and its field is emptied.
 */

import type { SshKey, SshTestResult } from "@srctool/graft-protocol";
import { button, el, problemOf, type Sidecar } from "@srctool/graft-shared";

const alert = (text: string) => el("p", { class: "problem", text, attrs: { role: "alert" } });

function input(label: string, type = "text", value = ""): HTMLInputElement {
  const box = el("input", { attrs: { type, "aria-label": label, placeholder: label, spellcheck: "false" } });
  box.value = value;
  return box;
}

/** A passphrase, read once. */
function take(box: HTMLInputElement): string {
  const value = box.value;
  box.value = "";
  return value;
}

export function describeTest(host: string, { result, login, detail }: SshTestResult): string {
  if (result === "authenticated") return login ? `Authenticated to ${host} as ${login}.` : `${host} let you in.`;
  if (result === "unknownHost") return `${host} is not a trusted host yet.`;
  if (result === "denied") return `${host} refused: it does not know this key, or the key needs to be in the agent.`;
  return detail ?? `Could not reach ${host}.`;
}

export function sshDialog(sidecar: Sidecar): (slot: HTMLElement, done: () => void) => void {
  return (slot, done) => {
    let keys: SshKey[] = [];
    let busy = false;
    const list = el("div", { class: "fields", attrs: { role: "group", "aria-label": "Keys" } });
    const form = el("div", { class: "fields" });
    const host = input("Host", "text", "github.com");
    const trust = el("div", { class: "fields" });
    const status = el("div", { class: "preview", attrs: { role: "status", "aria-live": "polite" } });
    const problem = el("div", {});

    const run = async (work: () => Promise<string>) => {
      if (busy) return;
      busy = true;
      problem.replaceChildren();
      status.textContent = "Working…";
      try {
        status.textContent = await work();
      } catch (error) {
        status.textContent = "";
        const { message, code } = problemOf(error);
        problem.replaceChildren(alert(`${message} (${code})`));
      } finally {
        busy = false;
      }
    };

    const test = (key?: SshKey) => {
      const name = host.value.trim();
      void run(async () => {
        trust.replaceChildren();
        const tested = await sidecar.call("graft.ssh.test", { host: name, ...(key ? { key: key.path } : {}) });
        if (tested.result === "unknownHost") {
          trust.replaceChildren(button("Show host key", `Show the host key of ${name}`, () => show(name)));
        }
        return describeTest(name, tested);
      });
    };

    const show = (name: string) => {
      void run(async () => {
        const key = await sidecar.call("graft.ssh.scan", { host: name });
        const said =
          key.verified === true
            ? `Verified: this is the key ${name} publishes.`
            : key.verified === false
              ? `Mismatch: this is NOT the key ${name} publishes. Do not trust it.`
              : "Graft knows no published key for this host: compare the fingerprint yourself.";
        trust.replaceChildren(
          el("p", { class: key.verified === false ? "problem" : "hint", text: `${key.fingerprint}. ${said}` }),
          ...(key.verified === false
            ? []
            : [
                button("Trust this host", `Trust ${name}`, () => {
                  void run(async () => {
                    await sidecar.call("graft.ssh.trust", { host: name, line: key.line });
                    trust.replaceChildren();
                    return `${name} is trusted. Test again.`;
                  });
                }),
              ]),
        );
        return "";
      });
    };

    const file = (key: SshKey) => key.path.split(/[\\/]/).pop() ?? key.path;

    const row = (key: SshKey) =>
      el("div", { class: "actions" }, [
        el("span", {
          text: `${file(key)} (${key.kind}${key.inAgent ? ", in the agent" : ""}) ${key.comment} ${key.fingerprint}`,
        }),
        button("Test", `Test ${file(key)}`, () => test(key)),
        button("Add to agent", `Add ${file(key)} to the agent`, () => {
          const passphrase = input("Passphrase", "password");
          form.replaceChildren(
            passphrase,
            button("Add", "Add the key", () => {
              void run(async () => {
                draw((await sidecar.call("graft.ssh.add", { path: key.path, passphrase: take(passphrase) })).keys);
                return "Added.";
              });
            }),
          );
          passphrase.focus();
        }),
        button("Public key", `Show the public key of ${file(key)}`, () => {
          const text = el("textarea", { attrs: { "aria-label": "Public key", rows: "3", readonly: "true" } });
          text.value = key.public;
          form.replaceChildren(
            el("p", { class: "hint", text: "Copy this to github.com/settings/keys (New SSH key)." }),
            text,
          );
          text.select();
        }),
      ]);

    const draw = (next: SshKey[]) => {
      keys = next;
      form.replaceChildren();
      list.replaceChildren(
        ...(keys.length === 0 ? [el("p", { class: "hint", text: "No keys in ~/.ssh yet." })] : []),
        ...keys.map(row),
        button("New key", "New key", create),
      );
    };

    const create = () => {
      const name = input("Key name");
      const comment = input("Comment (your email)");
      const passphrase = input("Passphrase (recommended)", "password");
      const again = input("Passphrase again", "password");
      form.replaceChildren(
        name,
        comment,
        passphrase,
        again,
        button("Create key", "Create the key", () => {
          if (passphrase.value !== again.value) {
            problem.replaceChildren(alert("The two passphrases differ."));
            return;
          }
          take(again);
          void run(async () => {
            const made = await sidecar.call("graft.ssh.generate", {
              name: name.value.trim(),
              comment: comment.value.trim(),
              passphrase: take(passphrase),
            });
            draw(made.keys);
            return "Created.";
          });
        }),
      );
      name.focus();
    };

    slot.replaceChildren(
      el("div", { class: "dialog", attrs: { role: "dialog", "aria-label": "SSH keys" } }, [
        list,
        form,
        el("div", { class: "actions" }, [host, button("Test host", "Test the host", () => test())]),
        trust,
        status,
        problem,
        button("Close", "Close", done),
      ]),
    );
    void run(async () => {
      draw((await sidecar.call("graft.ssh.keys", {})).keys);
      return "";
    });
  };
}
