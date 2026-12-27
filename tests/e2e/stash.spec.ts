// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("changes are stashed, looked at, dropped, restored and popped", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.write("a.txt", "changed\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "Stash changes" }).click();
    const dialog = changes.getByRole("dialog", { name: "Stash" });
    await dialog.getByRole("textbox", { name: "Message (optional)" }).fill("half a fix");
    await dialog.getByRole("button", { name: "Stash the changes" }).click();
    await expect.poll(() => repo.git("status", "--porcelain")).toBe("");

    await dialog.getByRole("button", { name: "Show files" }).click();
    await dialog.getByRole("button", { name: "Open a.txt" }).click();
    await expect(page.frameLocator("iframe[title=diff]").getByRole("option", { name: /changed/ })).toBeVisible();

    await dialog.getByRole("button", { name: "Drop…" }).click();
    await dialog.getByRole("button", { name: "Drop the stash" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Dropped. It can be restored for 30 days.");
    await expect.poll(() => repo.git("stash", "list")).toBe("");
    await dialog.getByRole("button", { name: "Restore the dropped stash" }).click();
    // Not before git has finished: a `stash list` run while the stash ref is being written fails.
    await expect(dialog.getByRole("status")).toHaveText("Restored.");
    await expect.poll(() => repo.git("stash", "list")).toContain("half a fix");

    await dialog.getByRole("button", { name: "Pop" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Applied and dropped.");
    expect(repo.git("status", "--porcelain")).toBe(" M a.txt\n");
    expect(repo.git("stash", "list")).toBe("");
  } finally {
    await host.close();
  }
});

test("one hunk is stashed from the diff view", async ({ page }) => {
  const lines = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`);
  const repo = makeRepo({ "f.txt": `${lines.join("\n")}\n` });
  const edited = [...lines];
  edited[1] = "first edit";
  edited[27] = "second edit";
  repo.write("f.txt", `${edited.join("\n")}\n`);
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    await page
      .frameLocator("iframe[title=changes]")
      .getByRole("option", { name: /^f\.txt/ })
      .click();
    await page.keyboard.press("Enter");
    const diff = page.frameLocator("iframe[title=diff]");
    await diff.getByRole("button", { name: "Stash the picked lines or the hunk" }).click();
    await expect.poll(() => repo.git("diff")).not.toContain("first edit");
    expect(repo.git("diff")).toContain("second edit");
    expect(repo.git("stash", "show", "-p")).toContain("first edit");
  } finally {
    await host.close();
  }
});
