// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What the GitHub views share: why a read failed, and the sign-in form. */

import { el } from "./dom.ts";
import { RpcFailure } from "./host.ts";

export interface Problem {
  message: string;
  code: string;
  /** When the allowance renews (seconds since 1970), for a rate limit. */
  resetsAt: number | null;
}

export function problemOf(error: unknown): Problem {
  if (error instanceof RpcFailure) {
    const at = error.data?.resetsAt;
    return { message: error.message, code: error.code, resetsAt: typeof at === "number" ? at : null };
  }
  return {
    message: error instanceof Error ? error.message : String(error),
    code: "GRAFT-V-HOSTING-UNKNOWN",
    resetsAt: null,
  };
}

export interface SignInOptions {
  ghAvailable: boolean;
  signingIn: boolean;
  /** Why the last sign-in did not work. */
  problem: Problem | null;
  onToken(token: string): void;
  onGh(): void;
}

/** A personal access token typed once. The field is cleared at submit; nothing here keeps the token. */
export function signInForm(options: SignInOptions): HTMLElement {
  const form = el("form", { class: "empty signin" });
  form.append(
    el("h2", { text: "Sign in to GitHub" }),
    el("p", {
      text: "Graft reads pull requests, issues and checks with a personal access token. It is kept in the system keychain and never written to a file.",
    }),
  );
  const input = el("input", {
    attrs: {
      type: "password",
      autocomplete: "off",
      spellcheck: "false",
      "aria-label": "Personal access token",
      placeholder: "Personal access token",
    },
  });
  const submit = el("button", { class: "action", text: "Sign in", attrs: { type: "submit" } });
  submit.disabled = options.signingIn;
  form.append(el("div", { class: "signin-row" }, [input, submit]));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const token = input.value.trim();
    input.value = "";
    if (token) options.onToken(token);
  });
  if (options.ghAvailable) {
    const gh = el("button", { class: "action", text: "Use the GitHub CLI", attrs: { type: "button" } });
    gh.disabled = options.signingIn;
    gh.addEventListener("click", () => options.onGh());
    form.append(gh);
  }
  if (options.problem) {
    form.append(
      el("p", { class: "error", text: options.problem.message, attrs: { role: "alert" } }),
      el("p", { class: "code", text: options.problem.code }),
    );
  }
  return form;
}

/** Six hex digits, or a neutral gray: a label color goes into a style, so it is checked first. */
export function safeColor(color: string): string {
  return /^[0-9a-fA-F]{6}$/.test(color) ? color : "888888";
}
