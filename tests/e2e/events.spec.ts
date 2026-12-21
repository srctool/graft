// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return host;
}

test("the sidecar asks Croft for the project's folder, and watches it", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "two\n");
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await expect(changes.getByRole("option", { name: /^a\.txt/ })).toBeVisible();
    expect(host.hostCalls[0]).toBe("fs.localPath");
    expect(host.hostCalls).toContain("fs.watch");
  } finally {
    await host.close();
  }
});

test("a new file shows up in the list when Croft reports it, with no Refresh", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await expect(changes.getByText("No changes in the working tree.")).toBeVisible();
    repo.write("late.txt", "x\n");
    host.fsChanged(["late.txt"]);
    await expect(changes.getByRole("option", { name: /^late\.txt/ })).toBeVisible();
    expect(host.hostCalls).toContain("events.publish");
  } finally {
    await host.close();
  }
});

test("a commit made in a terminal empties the list when Croft reports the change", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "two\n");
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await expect(changes.getByRole("option", { name: /^a\.txt/ })).toBeVisible();
    repo.git("commit", "-q", "-am", "from a terminal");
    host.fsChanged([".git/refs/heads/main", "a.txt"]);
    await expect(changes.getByText("No changes in the working tree.")).toBeVisible();
  } finally {
    await host.close();
  }
});

test("an open diff follows the file when it changes on disk", async ({ page }) => {
  const repo = makeRepo({ "f.txt": "a\nb\nc\n" });
  repo.write("f.txt", "a\nB\nc\n");
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    const diff = page.frameLocator("iframe[title=diff]");
    await changes.getByRole("option", { name: /^f\.txt/ }).click();
    await page.keyboard.press("Enter");
    await expect(diff.getByRole("option", { name: "Added line 2: B" })).toBeVisible();
    repo.write("f.txt", "a\nBB\nc\n");
    host.fsChanged(["f.txt"]);
    await expect(diff.getByRole("option", { name: "Added line 2: BB" })).toBeVisible();
  } finally {
    await host.close();
  }
});
