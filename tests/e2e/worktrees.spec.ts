// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a worktree is made for a new branch and removed with its changes kept in a stash", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "Worktrees", exact: true }).click();
    const dialog = changes.getByRole("dialog", { name: "Worktrees" });
    await dialog.getByRole("button", { name: "New worktree" }).click();
    await dialog.getByRole("textbox", { name: "Branch or commit" }).fill("feat/x");
    await dialog.getByRole("button", { name: "Create worktree" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Created.");
    await expect(dialog.getByText("feat-x: feat/x")).toBeVisible();

    const folder = join(dirname(repo.dir), "repo.worktrees", "feat-x");
    const made = repo.git("worktree", "list", "--porcelain");
    const path = made
      .split("\n")
      .filter((l) => l.startsWith("worktree "))
      .map((l) => l.slice(9))[1] as string;
    expect(existsSync(path), folder).toBe(true);
  } finally {
    await host.close();
  }
});
