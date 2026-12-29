// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { execFileSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makePlainFolder, makeRepo, sandboxEnv } from "./host.ts";
import { startShell } from "./shell.ts";

test("Repositories fetches and pulls every project, and one failure doesn't stop the rest", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  const clone = (name: string) => {
    const repo = makeRepo({});
    rmSync(repo.dir, { recursive: true, force: true });
    execFileSync("git", ["clone", "-q", origin.dir, repo.dir], { env: sandboxEnv(repo.home) });
    return { ...repo, name };
  };
  const behind = clone("behind");
  const broken = clone("broken");
  broken.git("remote", "set-url", "origin", join(origin.dir, "missing"));
  origin.write("a.txt", "two\n");
  origin.git("commit", "-qam", "second");
  const shell = await startShell(page, behind, { broken, plain: makePlainFolder() });
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    await expect(view.getByRole("option", { name: /initial/ })).toBeVisible();
    await shell.runCommand("srctool.graft.repositories");
    const list = view.getByRole("list", { name: "Repositories" });
    const rows = list.getByRole("listitem");
    await expect(rows).toHaveCount(3);
    await expect(list).toContainText("Not a Git repository");

    await view.getByRole("button", { name: "Fetch all" }).click();
    await expect(rows.nth(0)).toContainText("Fetched");
    await expect(rows.nth(0)).toContainText("1 behind");
    await expect(list.getByRole("listitem", { name: "broken" })).toContainText(/Failed: .*fatal/);

    await view.getByRole("button", { name: "Pull all" }).click();
    await expect(rows.nth(0)).toContainText("Pulled");
    expect(readFileSync(join(behind.dir, "a.txt"), "utf8")).toBe("two\n");
    await expect(list.getByRole("listitem", { name: "broken" })).toContainText("Failed");
  } finally {
    await shell.close();
  }
});
