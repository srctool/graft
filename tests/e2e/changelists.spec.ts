// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("changelists group the changes, and one list commits on its own", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n", "b.txt": "two\n" });
  repo.write("a.txt", "one changed\n");
  repo.write("b.txt", "two changed\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const option = (name: RegExp) => view.getByRole("option", { name });

    await view.getByRole("button", { name: "More actions" }).click();

    await view.getByRole("button", { name: "Changelists", exact: true }).click();
    await expect(view.getByRole("group", { name: /^Default 2/ })).toBeVisible();

    await view.getByRole("button", { name: "New changelist", exact: true }).click();
    await view.getByRole("textbox", { name: "Changelist name" }).fill("Keys");
    await view.getByRole("textbox", { name: "Changelist name" }).press("Enter");
    await expect(view.getByRole("group", { name: /^Keys 0/ })).toBeVisible();

    // M asks where the file goes; Default is where it is, so the only other list is picked already.
    await option(/^b\.txt/).click();
    await page.keyboard.press("m");
    await view.getByRole("button", { name: "Move b.txt", exact: true }).click();
    await expect(view.getByRole("group", { name: /^Keys 1/ })).toBeVisible();

    await view.getByRole("textbox", { name: "Commit summary" }).fill("change a");
    await view.getByRole("button", { name: /^Commit 1 file/ }).click();
    await expect.poll(() => repo.git("show", "--name-only", "--format=%s", "HEAD")).toBe("change a\n\na.txt\n");
    await expect(view.getByRole("group", { name: /^Default 0/ })).toBeVisible();
    await expect(view.getByRole("group", { name: /^Keys 1/ })).toBeVisible();

    await view.getByRole("button", { name: "Discard the changes in Keys", exact: true }).click();
    await view.getByRole("button", { name: "Discard them", exact: true }).click();
    await expect.poll(() => repo.git("status", "--porcelain")).toBe("");

    await view.getByRole("button", { name: "More actions" }).click();

    await view.getByRole("button", { name: "Changelists", exact: true }).click();
    await view.getByRole("button", { name: "Leave unstaged", exact: true }).click();
    await expect(view.getByRole("button", { name: "New changelist", exact: true })).toBeHidden();
  } finally {
    await host.close();
  }
});
