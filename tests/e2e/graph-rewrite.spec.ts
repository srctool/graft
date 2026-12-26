// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a reset from a terminal raises a banner that puts the branch back", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "two\n");
  repo.git("commit", "-q", "-am", "second");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.graphUrl);
  const view = page.frameLocator("iframe[title=graph]");
  try {
    const rows = view.getByRole("listbox", { name: "Commits" }).getByRole("option");
    await expect(rows).toHaveCount(2);
    repo.git("reset", "-q", "--hard", "HEAD~1");
    host.fsChanged([".git/refs/heads/main", "a.txt"]);
    const banner = view.getByRole("alert").filter({ hasText: "rewritten outside Graft" });
    await expect(banner).toContainText("main was rewritten outside Graft");
    await expect(banner).toContainText("1 commit no longer on it");
    await banner.getByRole("button", { name: "Restore main" }).click();
    await expect.poll(() => repo.git("log", "-1", "--format=%s", "main").trim()).toBe("second");
    await expect(banner).toHaveCount(0);
  } finally {
    await host.close();
  }
});
