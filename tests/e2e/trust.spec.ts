// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("a folder git refuses to trust shows the command to copy, and Graft does not run it", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  // git's own switch for testing this refusal.
  process.env.GIT_TEST_ASSUME_DIFFERENT_OWNER = "1";
  const shell = await startShell(page, repo);
  delete process.env.GIT_TEST_ASSUME_DIFFERENT_OWNER;
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    const dialog = view.getByRole("dialog", { name: "Folder owned by another user" });
    await expect(dialog).toContainText("git config --global --add safe.directory");
    await dialog.getByRole("button", { name: "Copy command" }).click();
    await expect(dialog.getByRole("status")).toContainText("Copied");
    const copied = await page.evaluate(() =>
      (window as unknown as { asked: { method: string; params: { text?: string } }[] }).asked.find(
        (a) => a.method === "clipboard.write",
      ),
    );
    expect(copied?.params.text).toMatch(/^git config --global --add safe\.directory .*repo'?$/);
    const config = join(repo.home, ".gitconfig");
    expect(existsSync(config) ? readFileSync(config, "utf8") : "").not.toContain("safe");
  } finally {
    await shell.close();
  }
});
