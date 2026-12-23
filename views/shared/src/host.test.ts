// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { RpcFailure, type Transport, ViewHost } from "./host.ts";

/** Both ends of a channel: what `host` sends, the test reads; what the test pushes, `host` receives. */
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

test("a request resolves with the host's result", async () => {
  const { transport, sent, push } = channel();
  const host = new ViewHost(transport);
  const answer = host.request("projects.active");
  assert.deepEqual(sent[0], { jsonrpc: "2.0", id: 1, method: "projects.active" });
  push({ jsonrpc: "2.0", id: 1, result: { project: { id: "p" } } });
  assert.deepEqual(await answer, { project: { id: "p" } });
});

test("an error answer rejects with the code the sidecar put in data", async () => {
  const { transport, push } = channel();
  const host = new ViewHost(transport);
  const answer = host.request("sidecar.call", { method: "graft.status", params: {} });
  push({
    jsonrpc: "2.0",
    id: 1,
    error: { code: -32019, message: "Git failed.", data: { code: "GIT-X-RUN-FAIL", detail: "exit 128" } },
  });
  await assert.rejects(answer, (error: unknown) => {
    assert.ok(error instanceof RpcFailure);
    assert.equal(error.code, "GIT-X-RUN-FAIL");
    assert.equal(error.rpcCode, -32019);
    assert.equal(error.data?.detail, "exit 128");
    return true;
  });
});

test("an error without Graft's code shows the JSON-RPC one", () => {
  assert.equal(new RpcFailure(-32601, "No such method").code, "RPC-32601");
});

test("the host's initialize and shutdown are answered", async () => {
  const { transport, sent, push } = channel();
  new ViewHost(transport);
  push({ jsonrpc: "2.0", id: 7, method: "initialize", params: {} });
  push({ jsonrpc: "2.0", id: 8, method: "shutdown" });
  await tick();
  assert.deepEqual(
    sent.map((m) => m.id),
    [7, 8],
  );
  assert.deepEqual(sent[0]?.result, { capabilities: {} });
});

test("a notification reaches its handler and gets no answer; an unknown request gets -32601", async () => {
  const { transport, sent, push } = channel();
  const host = new ViewHost(transport);
  let shown = 0;
  host.handle("lifecycle.shown", () => {
    shown += 1;
  });
  push({ jsonrpc: "2.0", method: "lifecycle.shown" });
  push({ jsonrpc: "2.0", id: 3, method: "nope" });
  await tick();
  assert.equal(shown, 1);
  assert.equal(sent.length, 1);
  assert.equal((sent[0]?.error as { code: number } | undefined)?.code, -32601);
});
