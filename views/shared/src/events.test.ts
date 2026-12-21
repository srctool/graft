// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { activatedRoot, onHostEvent, rootOf } from "./events.ts";
import { type Transport, ViewHost } from "./host.ts";

function channel() {
  const sent: Record<string, unknown>[] = [];
  const listeners: Array<(message: unknown) => void> = [];
  const transport: Transport = {
    send: (message) => sent.push(message as Record<string, unknown>),
    onMessage: (listener) => {
      listeners.push(listener);
    },
  };
  const push = (message: unknown) => {
    for (const listener of listeners) listener(message);
  };
  return { transport, sent, push };
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
const event = (topic: string, payload: unknown) => ({
  jsonrpc: "2.0",
  method: "events.event",
  params: { topic, payload },
});

test("a view subscribes once per topic and gets that topic's payloads", async () => {
  const { transport, sent, push } = channel();
  const host = new ViewHost(transport);
  const seen: unknown[] = [];
  const other: unknown[] = [];
  onHostEvent(host, "srctool.graft.statusChanged", (p) => seen.push(p));
  onHostEvent(host, "srctool.graft.statusChanged", (p) => other.push(p));
  onHostEvent(host, "srctool.graft.snapshotChanged", () => {});
  const subscribes = sent
    .filter((m) => m.method === "events.subscribe")
    .map((m) => (m.params as { topic: string }).topic);
  assert.deepEqual(subscribes, ["srctool.graft.statusChanged", "srctool.graft.snapshotChanged"]);

  push(event("srctool.graft.statusChanged", { root: "croft://local/p/", statusVersion: 2 }));
  push(event("srctool.graft.snapshotChanged", { root: "croft://local/p/" }));
  push(event("something.else", {}));
  await tick();
  assert.deepEqual(seen, [{ root: "croft://local/p/", statusVersion: 2 }]);
  assert.equal(other.length, 1, "every listener of the topic hears it");
});

test("stopping a listener stops its calls", async () => {
  const { transport, push } = channel();
  const host = new ViewHost(transport);
  const seen: unknown[] = [];
  const stop = onHostEvent(host, "t", (p) => seen.push(p));
  push(event("t", 1));
  await tick();
  stop();
  push(event("t", 2));
  await tick();
  assert.deepEqual(seen, [1]);
});

test("a host that refuses the subscription is not an error", async () => {
  const { transport, sent, push } = channel();
  const host = new ViewHost(transport);
  onHostEvent(host, "t", () => {});
  const id = sent.find((m) => m.method === "events.subscribe")?.id;
  push({ jsonrpc: "2.0", id, error: { code: -32601, message: "no" } });
  await tick();
});

test("rootOf reads the root of a payload", () => {
  assert.equal(rootOf({ root: "r" }), "r");
  assert.equal(rootOf({}), null);
  assert.equal(rootOf(null), null);
});

test("a project.activated payload names the project's root", () => {
  assert.equal(activatedRoot({ id: "p1", name: "demo" }), "croft://local/p1/");
  assert.equal(activatedRoot({ id: "a b" }), "croft://local/a%20b/");
  assert.equal(activatedRoot({ id: "" }), null);
  assert.equal(activatedRoot({ name: "x" }), null);
  assert.equal(activatedRoot(null), null);
});
