// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Host events a view listens to: `events.subscribe(topic)` once per topic, then the host's `events.event
 * { topic, payload }` notifications (Croft's `events` API). The sidecar publishes `srctool.graft.statusChanged` and
 * `srctool.graft.snapshotChanged` (`events.publish`: a sprout may only publish topics that start with its id); the
 * host's own topics, such as `fs.changed`, come the same way.
 */

import type { ViewHost } from "./host.ts";

/** The sidecar's topics, as `protocol/methods.ts` lists them (`EVENTS`). */
export const STATUS_CHANGED = "srctool.graft.statusChanged";
export const SNAPSHOT_CHANGED = "srctool.graft.snapshotChanged";

/** Croft's own topic: the selected tab belongs to another project. The payload is the `Project`, `{ id, name }`. */
export const PROJECT_ACTIVATED = "project.activated";

/** The project root, `croft://local/<id>/`, that a `project.activated` payload names; `null` for anything else. */
export function activatedRoot(payload: unknown): string | null {
  const id = (payload as { id?: unknown } | null)?.id;
  return typeof id === "string" && id !== "" ? `croft://local/${encodeURIComponent(id)}/` : null;
}

type Listener = (payload: unknown) => void;

const listening = new WeakMap<ViewHost, Map<string, Set<Listener>>>();

/**
 * Calls `listener` with the payload of each event on `topic`. A host that refuses the subscription leaves the view
 * to its other triggers (the view coming back, the window getting focus), so a refusal is not an error.
 * Returns a function that stops listening.
 */
export function onHostEvent(host: ViewHost, topic: string, listener: Listener): () => void {
  let topics = listening.get(host);
  if (!topics) {
    const table = new Map<string, Set<Listener>>();
    topics = table;
    listening.set(host, table);
    host.handle("events.event", (params) => {
      const event = params as { topic?: unknown; payload?: unknown } | null;
      if (typeof event?.topic !== "string") return null;
      for (const each of table.get(event.topic) ?? []) each(event.payload);
      return null;
    });
  }
  let listeners = topics.get(topic);
  if (!listeners) {
    listeners = new Set();
    topics.set(topic, listeners);
    host.request("events.subscribe", { topic }).catch(() => {});
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The `root` a payload names, or null. */
export function rootOf(payload: unknown): string | null {
  const root = (payload as { root?: unknown } | null)?.root;
  return typeof root === "string" ? root : null;
}
