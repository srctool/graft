// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The open pull request of the branch that is checked out, for the toolbar. No DOM here. It is an extra: signed
 * out, without a github.com remote or when GitHub can't be read, there is simply nothing to show.
 *
 * The protocol has no "the pull request of this branch", so it is looked for in the first page of the open list
 * (the most recently updated ones).
 */

import type { ChangeRequest, HostedRepo, Snapshot } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";

/** How long an answer stands while the branch and HEAD stay the same (the Provider Model's rate for a list). */
export const STANDS_MS = 60_000;

const same = (a: HostedRepo, b: HostedRepo | null) =>
  b !== null && a.owner.toLowerCase() === b.owner.toLowerCase() && a.name.toLowerCase() === b.name.toLowerCase();

/**
 * The pull request whose head is this branch. A branch of the same name in someone else's fork is not it, unless it
 * is at the very commit that is checked out.
 */
export function pullOfBranch(
  items: ChangeRequest[],
  branch: string,
  head: string | null,
  remote: HostedRepo | null,
): ChangeRequest | null {
  const named = items.filter((p) => p.headRef === branch);
  return (
    named.find((p) => head !== null && p.headSha === head) ??
    named.find((p) => p.headRepo === null || same(p.headRepo, remote)) ??
    null
  );
}

export class BranchPullStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #now: () => number;
  readonly #listeners = new Set<(pull: ChangeRequest | null) => void>();
  #pull: ChangeRequest | null = null;
  #key = "";
  #readAt = 0;
  #generation = 0;

  constructor(sidecar: Sidecar, root: string, now: () => number = Date.now) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#now = now;
  }

  get pull(): ChangeRequest | null {
    return this.#pull;
  }

  subscribe(listener: (pull: ChangeRequest | null) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(pull: ChangeRequest | null): void {
    this.#pull = pull;
    for (const listener of this.#listeners) listener(pull);
  }

  /** The account changed: what was read no longer stands. */
  forget(): void {
    this.#key = "";
    this.#generation++;
    this.#set(null);
  }

  /** Reads again when the branch or HEAD moved, or the last answer is a minute old. */
  async update(snapshot: Snapshot | null): Promise<void> {
    if (!snapshot) return;
    const { branch, head } = snapshot;
    const key = `${branch}@${head}`;
    if (key === this.#key && this.#now() - this.#readAt < STANDS_MS) return;
    // Another branch's pull request is not left standing while this one's is looked for.
    if (this.#pull && this.#pull.headRef !== branch) this.#set(null);
    this.#key = key;
    this.#readAt = this.#now();
    const generation = ++this.#generation;
    const found = branch ? await this.#find(branch, head).catch(() => null) : null;
    if (generation === this.#generation) this.#set(found);
  }

  async #find(branch: string, head: string | null): Promise<ChangeRequest | null> {
    const account = await this.#sidecar.call("graft.hosting.account", { root: this.#root });
    if (!account.signedIn) return null;
    const where = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
    // The default branch is where pull requests go, not what they come from.
    if (!where.target || branch === where.defaultBranch) return null;
    const page = await this.#sidecar.call("graft.pulls.list", { repo: where.target, listing: "open" });
    return pullOfBranch(page.items, branch, head, where.remote);
  }
}
