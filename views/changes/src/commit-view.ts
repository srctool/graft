// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The commit box's DOM: the message fields, the guard findings and the Commit button. */

import type { Finding } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { blockedReason, type CommitState, type CommitStore, SUMMARY_GOOD, summaryHint } from "./commit.ts";

/** What a finding is called on screen: the rule names the check (`github-token`), the line says where. */
function where(f: Finding): string {
  return f.line === null ? f.path : `${f.path}:${f.line}`;
}

function findingNode(f: Finding, store: CommitStore, allowed: boolean): HTMLElement {
  const blocks = f.severity === "block";
  const head = el("div", { class: "finding-head" }, [
    el("span", {
      class: `badge ${blocks ? "block" : "warn"}`,
      text: allowed ? "Allowed once" : blocks ? "Blocks" : "Warning",
    }),
    el("code", { class: "rule", text: f.rule }),
    el("span", { class: "where", text: where(f) }),
  ]);
  const children: Node[] = [head, el("p", { class: "message", text: f.message })];
  // `masked` is all the sidecar ever sends of a secret; the raw text is never in the view.
  if (f.masked) children.push(el("code", { class: "masked", text: f.masked }));
  if (blocks && !allowed) {
    children.push(
      el("div", { class: "actions" }, [
        ...(store.state.list ? [] : [button("Unstage file", `Unstage ${f.path}`, () => void store.unstage(f))]),
        button("Allow once", `Allow ${f.rule} in ${where(f)} once`, () => void store.allowOnce(f.fingerprint)),
      ]),
    );
  }
  return el("li", { class: "finding", attrs: { "data-rule": f.rule } }, children);
}

/** Draws the commit box into `host` and keeps drawing as it changes. Returns a function that stops it. */
export function mountCommitBox(host: HTMLElement, store: CommitStore, push?: () => Promise<void>): () => void {
  const summary = el("input", {
    class: "summary",
    attrs: {
      type: "text",
      "aria-label": "Commit summary",
      placeholder: "Summary",
      autocomplete: "off",
      spellcheck: "true",
    },
  });
  const hint = el("div", { class: "hint", attrs: { id: "summary-hint", "aria-live": "polite" } });
  summary.setAttribute("aria-describedby", "summary-hint");
  const description = el("textarea", {
    class: "description",
    attrs: { "aria-label": "Commit description", placeholder: "Description (optional)", rows: "3", spellcheck: "true" },
  });
  const amend = el("input", { attrs: { type: "checkbox" } });
  const signoff = el("input", { attrs: { type: "checkbox" } });
  const options = el("div", { class: "options" }, [
    el("label", {}, [amend, document.createTextNode(" Amend last commit")]),
    el("label", {}, [signoff, document.createTextNode(" Sign off")]),
  ]);
  const findings = el("ul", { class: "findings", attrs: { "aria-label": "Commit guard findings" } });
  const allowedLine = el("div", { class: "allowed" });
  const guard = el("section", { class: "guard", attrs: { "aria-label": "Commit guards" } }, [findings, allowedLine]);
  const commit = el("button", { class: "commit", attrs: { type: "button" } });
  const commitPush = el("button", { class: "commit-push", text: "Commit and Push", attrs: { type: "button" } });
  commitPush.hidden = !push;
  const why = el("span", { class: "why", attrs: { id: "commit-why" } });
  commit.setAttribute("aria-describedby", "commit-why");
  const problem = el("div", { class: "problem-slot" });
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  const list = el("select", { attrs: { "aria-label": "Changelist to commit" } });
  const listRow = el("label", { class: "list-pick" }, [document.createTextNode("Changelist "), list]);
  listRow.hidden = true;
  list.addEventListener("change", () => void store.pickList(Number(list.value)));
  summary.addEventListener("change", () => void store.saveDraft());
  description.addEventListener("change", () => void store.saveDraft());
  host.replaceChildren(
    el("div", { class: "fields" }, [listRow, summary, hint, description, options]),
    guard,
    el("div", { class: "commit-row" }, [commit, commitPush, why]),
    problem,
    status,
  );

  summary.addEventListener("input", () => store.setSummary(summary.value));
  description.addEventListener("input", () => store.setDescription(description.value));
  signoff.addEventListener("change", () => store.setSignoff(signoff.checked));
  amend.addEventListener("change", () => void store.setAmend(amend.checked));
  commit.addEventListener("click", () => void store.commit());
  commitPush.addEventListener("click", () => {
    // A push that fails says so in the toolbar; the commit stays.
    void store.commit().then((done) => (done ? push?.() : undefined));
  });
  host.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      void store.commit();
    }
  });

  let findingsDrawn: unknown = null;
  let allowedDrawn: unknown = null;
  let errorDrawn: unknown = null;
  let listDrawn: unknown = null;

  function render(s: CommitState): void {
    // Typing is the user's: only write a field when the store changed it (a commit cleared it, or amend filled it).
    if (summary.value !== s.summary) summary.value = s.summary;
    if (description.value !== s.description) description.value = s.description;
    if (amend.checked !== s.amend) amend.checked = s.amend;
    if (signoff.checked !== s.signoff) signoff.checked = s.signoff;
    const long = summaryHint(s.summary);
    hint.textContent = long ?? "";
    hint.className = `hint${long ? " long" : ""}`;
    summary.classList.toggle("long", [...s.summary].length > SUMMARY_GOOD);

    if (findingsDrawn !== s.findings || allowedDrawn !== s.allowed) {
      findingsDrawn = s.findings;
      allowedDrawn = s.allowed;
      findings.replaceChildren(...s.findings.map((f) => findingNode(f, store, s.allowed.has(f.fingerprint))));
      allowedLine.replaceChildren();
      if (s.allowed.size > 0) {
        allowedLine.append(
          document.createTextNode(
            `${s.allowed.size} ${s.allowed.size === 1 ? "finding is" : "findings are"} allowed for this commit. `,
          ),
          button("Clear", "Stop allowing findings", () => void store.clearAllowed()),
        );
      }
      guard.hidden = s.findings.length === 0 && s.allowed.size === 0;
    }

    if (listDrawn !== s.list) {
      listDrawn = s.list;
      listRow.hidden = !s.list;
      list.replaceChildren(
        ...(s.list?.choices.map((c) => el("option", { text: c.name, attrs: { value: String(c.id) } })) ?? []),
      );
      if (s.list) list.value = String(s.list.id);
    }
    const count = s.list ? s.list.files : s.staged;
    const reason = blockedReason(s);
    commit.disabled = reason !== null;
    commitPush.disabled = reason !== null;
    commit.textContent = s.amend
      ? "Amend commit"
      : count > 0
        ? `Commit ${count} ${count === 1 ? "file" : "files"}`
        : "Commit";
    why.textContent = reason ?? "";
    if (errorDrawn !== s.error) {
      errorDrawn = s.error;
      problem.replaceChildren(
        ...(s.error
          ? [
              el("div", { class: "problem", attrs: { role: "alert" } }, [
                el("p", { text: s.error.message }),
                el("p", { class: "code", text: s.error.code }),
              ]),
            ]
          : []),
      );
    }
    status.textContent = s.notice ?? "";
  }

  render(store.state);
  return store.subscribe(render);
}
