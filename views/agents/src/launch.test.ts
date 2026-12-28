// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { branchFor, folderUri, launchCommand, quote } from "./launch.ts";

test("a shell reads a quoted prompt as one word, whatever is in it", { skip: process.platform === "win32" }, () => {
  const prompt = `it's $(touch nope) \`x\` "q"; & | \\ end`;
  const out = execFileSync("/bin/sh", ["-c", `printf %s ${quote(prompt, "posix")}`], { encoding: "utf8" });
  assert.equal(out, prompt);
});

test("the launch commands", () => {
  assert.equal(launchCommand("claude", "/a b", " fix it ", "posix"), "cd '/a b' && claude 'fix it'");
  assert.equal(launchCommand("claude", "/a", "", "posix"), "cd '/a' && claude");
  assert.equal(launchCommand("cursor", "/a", "ignored", "posix"), "cursor '/a'");
  assert.equal(
    launchCommand("claude", "C:\\w", "it's", "powershell"),
    "Set-Location -LiteralPath 'C:\\w'; claude 'it''s'",
  );
});

test("the branch name and the folder address", () => {
  assert.equal(branchFor("Fix the login bug, please, today!"), "agent/fix-the-login-bug-please");
  assert.equal(branchFor("  ¿? "), "");
  assert.equal(folderUri("/Users/x/my repo"), "file:///Users/x/my%20repo");
  assert.equal(folderUri("C:\\w\\a"), "file:///C%3A/w/a");
});
