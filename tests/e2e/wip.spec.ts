// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("the right panel follows the selection, and the WIP row goes with the changes", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "one changed\n");
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    const changes = view.getByRole("complementary", { name: "Changes" });
    const details = view.getByRole("complementary", { name: "Commit details" });
    const wip = view.getByRole("button", { name: "Uncommitted changes (1 file)" });
    const commits = view.getByRole("listbox", { name: "Commits" });

    // A project opens with the working tree selected.
    await expect(wip).toHaveAttribute("aria-pressed", "true");
    await expect(changes.getByRole("option", { name: /^a\.txt/ })).toBeVisible();
    await expect(details).toBeHidden();

    await commits.getByRole("option").first().click();
    await expect(details.getByRole("heading", { name: "initial" })).toBeVisible();
    await expect(changes).toBeHidden();

    // A file of the commit opens in the centre; its details stay.
    await details.getByRole("button", { name: "Open a.txt" }).click();
    await expect(view.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
    await expect(details).toBeVisible();
    await view.getByRole("button", { name: "History ›" }).click();

    // The keyboard: up from the first commit is the WIP row, down again the commit.
    await commits.focus();
    await page.keyboard.press("ArrowUp");
    await expect(wip).toBeFocused();
    await expect(changes).toBeVisible();
    await page.keyboard.press("ArrowDown");
    await expect(details).toBeVisible();
    await wip.click();

    // Committed from the panel: the row goes, the panel stays on an empty list.
    await changes
      .getByRole("option", { name: /^a\.txt/ })
      .locator(".include")
      .click();
    await changes.getByRole("textbox", { name: "Commit summary" }).fill("change a");
    await changes.getByRole("button", { name: "Commit", exact: true }).click();
    await expect(wip).toHaveCount(0);
    await expect(changes).toBeVisible();
    await expect(details).toBeHidden();

    // The divider moves with the arrows.
    const divider = view.getByRole("separator", { name: "Resize the right panel" });
    await divider.focus();
    await page.keyboard.press("ArrowLeft");
    await expect(divider).toHaveAttribute("aria-valuenow", "336");

    await page.setViewportSize({ width: 600, height: 700 });
    await expect(changes).toBeHidden();
    await view.getByRole("button", { name: "Show or hide the right panel" }).click();
    await expect(changes).toBeVisible();
  } finally {
    await host.close();
  }
});
