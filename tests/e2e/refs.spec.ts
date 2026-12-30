// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a branch is made, renamed and deleted after its commits are shown, and a tag is made", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  const view = page.frameLocator("iframe[title=changes]");
  try {
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Branches and tags" }).click();
    const dialog = view.getByRole("dialog", { name: "Branches and tags" });
    const which = dialog.getByRole("combobox", { name: "Branch or tag" });
    const status = dialog.getByRole("status");

    await dialog.getByRole("button", { name: "New branch here…" }).click();
    await dialog.getByRole("textbox", { name: "New branch name" }).fill("topic");
    await dialog.getByRole("button", { name: "Create branch" }).click();
    await expect(status).toHaveText("Created topic.");

    await which.selectOption({ label: "topic" });
    await dialog.getByRole("button", { name: "Rename…" }).click();
    await dialog.getByRole("textbox", { name: "New name" }).fill("feature");
    await dialog.getByRole("button", { name: "Rename branch" }).click();
    await expect(status).toHaveText("Renamed to feature.");

    repo.git("switch", "--quiet", "feature");
    repo.git("commit", "--quiet", "--allow-empty", "-m", "only on feature");
    repo.git("switch", "--quiet", "main");
    await which.selectOption({ label: "feature" });
    await dialog.getByRole("button", { name: "Delete…" }).click();
    await dialog.getByRole("button", { name: "Delete branch" }).click();
    await expect(dialog.getByText("only on feature")).toBeVisible();
    await dialog.getByRole("button", { name: "Delete anyway" }).click();
    await expect(status).toHaveText("Deleted feature.");

    await dialog.getByRole("button", { name: "New tag here…" }).click();
    await dialog.getByRole("textbox", { name: "Tag name" }).fill("v1");
    await dialog.getByRole("button", { name: "Create tag" }).click();
    await expect(status).toHaveText("Tagged v1.");
    expect(repo.git("tag").trim()).toBe("v1");
  } finally {
    await host.close();
  }
});
