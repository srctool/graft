// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("the changes are saved as a patch, and the patch is previewed and applied", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  writeFileSync(join(repo.dir, "a.txt"), "one\ntwo\n");
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Make or apply a patch" }).click();
    await view.getByRole("button", { name: "Save all changes as a patch file" }).click();
    await expect(view.getByText("Written to changes.patch.")).toBeVisible();
    const patch = readFileSync(join(repo.dir, "changes.patch"), "utf8");
    repo.git("checkout", "-q", "a.txt");

    await view.getByRole("textbox", { name: "Patch to apply" }).fill(patch);
    await view.getByRole("button", { name: "Preview the patch" }).click();
    await expect(view.getByRole("list", { name: "Files in the patch" })).toContainText("a.txt");
    await view.getByRole("button", { name: "Apply the patch to the working tree" }).click();
    await expect(view.getByText("Applied.")).toBeVisible();
    expect(readFileSync(join(repo.dir, "a.txt"), "utf8")).toBe("one\ntwo\n");
  } finally {
    await host.close();
  }
});
