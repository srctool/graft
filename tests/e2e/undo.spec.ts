// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a commit is undone, leaving its changes staged, and redone from the keyboard", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "two\n");
  repo.git("add", "a.txt");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  const view = page.frameLocator("iframe[title=changes]");
  const count = () => repo.git("rev-list", "--count", "HEAD").trim();
  try {
    await view.getByLabel("Commit summary").fill("Second");
    await view.getByRole("button", { name: "Commit 1 file" }).click();
    await expect.poll(count).toBe("2");
    await view.getByRole("button", { name: "Undo commit" }).click();
    await expect.poll(count).toBe("1");
    await expect(view.getByRole("option", { name: /^a\.txt, Modified/ })).toBeVisible();
    await view.getByRole("listbox", { name: "Changed files" }).press("ControlOrMeta+Shift+z");
    await expect.poll(count).toBe("2");
    await expect(view.getByRole("button", { name: "Redo", exact: true })).toBeDisabled();
  } finally {
    await host.close();
  }
});
