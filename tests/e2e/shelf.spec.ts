// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("changes are shelved, a hunk comes back from the diff, and the rest is exported and unshelved", async ({
  page,
}) => {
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
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "Shelve changes" }).click();
    const dialog = changes.getByRole("dialog", { name: "Shelves" });
    await dialog.getByRole("textbox", { name: "Shelf name" }).fill("two edits");
    await dialog.getByRole("button", { name: "Shelve the changes" }).click();
    await expect.poll(() => repo.git("status", "--porcelain")).toBe("");

    await dialog.getByRole("button", { name: "Show files" }).click();
    await dialog.getByRole("button", { name: "Open f.txt" }).click();
    const diff = page.frameLocator("iframe[title=diff]");
    await diff.getByRole("button", { name: "Unshelve the picked lines or the hunk" }).click();
    await expect(diff.getByText("Unshelved.")).toBeAttached();
    expect(repo.git("diff")).toContain("first edit");
    expect(repo.git("diff")).not.toContain("second edit");

    await dialog.getByRole("button", { name: "Export" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Written to two-edits.patch.");
    expect(existsSync(join(repo.dir, "two-edits.patch"))).toBe(true);

    repo.git("checkout", "-q", "f.txt");
    await dialog.getByRole("button", { name: "Unshelve", exact: true }).click();
    await expect(dialog.getByRole("status")).toHaveText("Unshelved.");
    expect(repo.git("diff")).toContain("second edit");
    expect(repo.git("diff")).not.toContain("first edit");
    await expect(dialog.getByText("No shelves.")).toBeVisible();
  } finally {
    await host.close();
  }
});
