// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { folderUri, repositoryName } from "./setup.ts";

test("a folder's address is encoded, on Windows too", () => {
  assert.equal(folderUri("/home/a b/#1"), "file:///home/a%20b/%231");
  assert.equal(folderUri("C:\\work\\x"), "file:///C:/work/x");
});

test("a clone's folder is named as git names it", () => {
  assert.equal(repositoryName("https://host.invalid/o/repo.git/"), "repo");
  assert.equal(repositoryName("git@host.invalid:o/repo"), "repo");
  assert.equal(repositoryName("https://host.invalid/.."), "");
});
