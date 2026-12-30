// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("removing a path is previewed with the secret warning, and nothing is changed", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const before = repo.git("rev-parse", "HEAD");
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Rewrite history", exact: true }).click();
    await expect(view.getByRole("list", { name: "Backups" })).toContainText("No backups.");
    await view.getByRole("combobox", { name: "What to do" }).selectOption("removePath");
    await expect(view.getByText("rotate it first")).toBeVisible();
    await view.getByRole("textbox", { name: "Path in the repository" }).fill("a.txt");
    await view.getByRole("button", { name: "Preview the rewrite" }).click();
    await expect(view.getByText("1 commits are touched first.")).toBeVisible();
    expect(repo.git("rev-parse", "HEAD")).toBe(before);
  } finally {
    await host.close();
  }
});
