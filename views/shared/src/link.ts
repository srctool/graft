// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * How Graft's views talk to each other (S2b): Croft gives two views of one sprout no other way than
 * `events.publish` and `events.subscribe`, on topics that start with the sprout's id. Every payload names its `root`,
 * and no view ever unsubscribes, since Croft counts that for the sprout, not for the view.
 */

import { onHostEvent } from "./events.ts";
import type { ViewHost } from "./host.ts";

/** The left panel asks the history to show a ref's commit. */
export const REVEAL = "srctool.graft.reveal";

export interface Reveal {
  root: string;
  ref: string;
  hash: string;
}

export function revealOf(payload: unknown): Reveal | null {
  const p = payload as Partial<Record<keyof Reveal, unknown>> | null;
  if (typeof p?.root !== "string" || typeof p.ref !== "string" || typeof p.hash !== "string") return null;
  return { root: p.root, ref: p.ref, hash: p.hash };
}

export function publishReveal(host: ViewHost, reveal: Reveal): void {
  void host.request("events.publish", { topic: REVEAL, payload: reveal }).catch(() => {});
}

export function onReveal(host: ViewHost, listener: (reveal: Reveal) => void): () => void {
  return onHostEvent(host, REVEAL, (payload) => {
    const reveal = revealOf(payload);
    if (reveal) listener(reveal);
  });
}
