// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("a setting is added, changed and removed, with its scope shown", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Edit the git configuration" }).click();
    await view.getByRole("textbox", { name: "Key", exact: true }).fill("pull.rebase");
    await view.getByRole("textbox", { name: "Value", exact: true }).fill("true");
    await view.getByRole("button", { name: "Add the setting" }).click();
    const row = view.getByRole("listitem", { name: "pull.rebase (local)" });
    await expect(row).toContainText("Rebase instead of merging");
    expect(repo.git("config", "--local", "pull.rebase").trim()).toBe("true");

    await row.getByRole("textbox").fill("merges");
    await row.getByRole("button", { name: "Set pull.rebase in local" }).click();
    await expect.poll(() => repo.git("config", "--local", "pull.rebase").trim()).toBe("merges");
    // The row is redrawn when the save ends: the old one still names the old value.
    await expect(view.getByText("Saved.")).toBeVisible();
    await view.getByRole("button", { name: "Remove pull.rebase from local" }).click();
    await expect(row).toBeHidden();
  } finally {
    await host.close();
  }
});
