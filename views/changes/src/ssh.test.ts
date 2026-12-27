// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { describeTest } from "./ssh.ts";

test("a test of a host is said in words", () => {
  const say = (result: "authenticated" | "denied", login: string | null = null) =>
    describeTest("github.com", { result, login, detail: null });
  assert.equal(say("authenticated", "ada"), "Authenticated to github.com as ada.");
  assert.equal(say("authenticated"), "github.com let you in.");
  assert.match(say("denied"), /refused/);
});
