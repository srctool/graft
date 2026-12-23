// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { type Transport, ViewHost } from "./host.ts";
import { type ProjectChange, ProjectContext, projectOf, projectRoot } from "./project.ts";

type Sent = Record<string, unknown>;

/** A host that answers `projects.active` from a queue the test controls, and can push events. */
function setup() {
  const sent: Sent[] = [];
  const listeners: Array<(message: unknown) => void> = [];
  const transport: Transport = {
    send: (message) => sent.push(message as Sent),
    onMessage: (listener) => {
      listeners.push(listener);
    },
  };
  const push = (message: unknown) => {
    for (const listener of listeners) listener(message);
  };
  const host = new ViewHost(transport);
  const asked = () => sent.filter((m) => m.method === "projects.active");
  /** Answers the nth `projects.active` request. */
  const answer = (n: number, project: unknown) => push({ jsonrpc: "2.0", id: asked()[n]?.id, result: { project } });
  const fail = (n: number) => push({ jsonrpc: "2.0", id: asked()[n]?.id, error: { code: -32603, message: "no" } });
  const event = (topic: string, payload: unknown) =>
    push({ jsonrpc: "2.0", method: "events.event", params: { topic, payload } });
  const context = new ProjectContext(host);
  const changes: ProjectChange[] = [];
  context.subscribe((change) => changes.push(change));
  return { context, changes, answer, fail, event, asked };
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

test("start finds the active project without announcing it as a change", async () => {
  const { context, changes, answer } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  const project = await started;
  assert.deepEqual(project, { id: "p1", name: "One", root: "croft://local/p1/" });
  assert.deepEqual(context.current, project);
  assert.equal(changes.length, 0);
});

test("no open project is null, and the first project to open is a change", async () => {
  const { context, changes, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, null);
  assert.equal(await started, null);
  event("project.activated", { id: "p1", name: "One" });
  await tick();
  assert.equal(context.current?.id, "p1");
  assert.equal(changes.length, 1);
  assert.equal(changes[0]?.project?.root, "croft://local/p1/");
});

test("a switch tells the subscribers, and the same project again does not", async () => {
  const { context, changes, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.activated", { id: "p2", name: "Two" });
  event("project.activated", { id: "p2", name: "Two" });
  event("project.activated", { id: "p1", name: "One" });
  await tick();
  assert.deepEqual(
    changes.map((c) => c.project?.id),
    ["p2", "p1"],
  );
  assert.deepEqual(
    changes.map((c) => c.generation),
    [2, 3],
  );
});

test("a token taken for one project says no after a switch, and again after a quick second switch", async () => {
  const { context, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  const forOne = context.token();
  assert.equal(forOne.isCurrent(), true);
  event("project.activated", { id: "p2", name: "Two" });
  await tick();
  const forTwo = context.token();
  event("project.activated", { id: "p3", name: "Three" });
  await tick();
  assert.equal(forOne.isCurrent(), false);
  assert.equal(forTwo.isCurrent(), false);
  assert.equal(context.token().isCurrent(), true);
});

test("a switch that arrives while start is asking wins over the older answer", async () => {
  const { context, changes, answer, event } = setup();
  const started = context.start();
  await tick();
  event("project.activated", { id: "p2", name: "Two" });
  await tick();
  answer(0, { id: "p1", name: "One" });
  const project = await started;
  assert.equal(project?.id, "p2");
  assert.equal(context.current?.id, "p2");
  assert.deepEqual(
    changes.map((c) => c.project?.id),
    ["p2"],
  );
});

test("closing the active project asks the host what is active now", async () => {
  const { context, changes, answer, event, asked } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.closed", { id: "p1", name: "One" });
  await tick();
  assert.equal(asked().length, 2);
  answer(1, { id: "p2", name: "Two" });
  await tick();
  assert.equal(context.current?.id, "p2");
  assert.equal(changes.length, 1);
});

test("closing the last project leaves none", async () => {
  const { context, changes, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.closed", { id: "p1", name: "One" });
  await tick();
  answer(1, null);
  await tick();
  assert.equal(context.current, null);
  assert.deepEqual(
    changes.map((c) => c.project),
    [null],
  );
});

test("closing another project changes nothing and asks nothing", async () => {
  const { context, changes, answer, event, asked } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.closed", { id: "p9", name: "Nine" });
  await tick();
  assert.equal(asked().length, 1);
  assert.equal(context.current?.id, "p1");
  assert.equal(changes.length, 0);
});

test("a close answered after a switch does not undo the switch", async () => {
  const { context, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.closed", { id: "p1", name: "One" });
  await tick();
  event("project.activated", { id: "p3", name: "Three" });
  await tick();
  answer(1, { id: "p2", name: "Two" });
  await tick();
  assert.equal(context.current?.id, "p3");
});

test("a payload that is not a project is ignored", async () => {
  const { context, changes, answer, event } = setup();
  const started = context.start();
  await tick();
  answer(0, { id: "p1", name: "One" });
  await started;
  event("project.activated", null);
  event("project.activated", { name: "No id" });
  event("project.activated", { id: "" });
  event("project.activated", { id: 7 });
  await tick();
  assert.equal(context.current?.id, "p1");
  assert.equal(changes.length, 0);
});

test("a host that refuses projects.active leaves the view without a project, and a later event still works", async () => {
  const { context, changes, fail, event } = setup();
  const started = context.start();
  await tick();
  fail(0);
  assert.equal(await started, null);
  event("project.activated", { id: "p2", name: "Two" });
  await tick();
  assert.equal(context.current?.id, "p2");
  assert.equal(changes.length, 1);
});

test("start twice asks once", async () => {
  const { context, answer, asked } = setup();
  const a = context.start();
  const b = context.start();
  await tick();
  assert.equal(asked().length, 1);
  answer(0, null);
  assert.equal(await a, await b);
});

test("the root of a project is croft://local/<id>/, with the id encoded", () => {
  assert.equal(projectRoot("p1"), "croft://local/p1/");
  assert.equal(projectRoot("a b/c"), "croft://local/a%20b%2Fc/");
  assert.equal(projectOf({ id: "p1" })?.name, null);
});
