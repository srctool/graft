// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Sidecar } from "@srctool/graft-shared";
import { WorkStore } from "./store.ts";

const note = (id: string, reason: string) => ({ id, reason, title: id, repo: "a/b", url: "", updatedAt: "1" });

test("only a new notification with a chosen reason is announced", async () => {
  let inbox = [note("1", "mention")];
  const sidecar = {
    call: async (method: string) => (method === "graft.work.notifications" ? { items: inbox } : {}),
  } as unknown as Sidecar;
  const announced: string[] = [];
  const store = new WorkStore(
    sidecar,
    () => null,
    (n) => announced.push(n.id),
  );
  await store.refresh();
  inbox = [note("3", "subscribed"), note("2", "review_requested"), ...inbox];
  await store.refresh();
  await store.refresh();
  assert.deepEqual(announced, ["2"]);
});
