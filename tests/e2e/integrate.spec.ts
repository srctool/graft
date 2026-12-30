// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a merge that conflicts shows the banner and is aborted", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("switch", "--quiet", "-c", "topic");
  repo.write("a.txt", "theirs\n");
  repo.git("commit", "--quiet", "-am", "theirs");
  repo.git("switch", "--quiet", "main");
  repo.write("a.txt", "ours\n");
  repo.git("commit", "--quiet", "-am", "ours");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  const view = page.frameLocator("iframe[title=changes]");
  try {
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Branches and tags" }).click();
    const dialog = view.getByRole("dialog", { name: "Branches and tags" });
    await dialog.getByRole("combobox", { name: "Branch or tag" }).selectOption({ label: "topic" });
    await dialog.getByRole("button", { name: "Merge into current…" }).click();
    await expect(dialog.getByText(/would conflict in a\.txt/)).toBeVisible();
    await dialog.getByRole("button", { name: "Merge", exact: true }).click();
    await expect(dialog.getByRole("status")).toContainText("Stopped on conflicts");

    const banner = view.getByRole("region", { name: "Operation in progress" });
    await expect(banner).toContainText("Merge in progress, 1 file in conflict");
    await banner.getByRole("button", { name: "Abort the merge" }).click();
    await expect(banner).toHaveCount(0);
    expect(repo.git("status", "--porcelain").trim()).toBe("");
  } finally {
    await host.close();
  }
});
