// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { dirname, join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("the companion ticks files, opens a diff in Graft, commits and pushes, and follows outside changes", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "one\n", "b.txt": "two\n" });
  const bare = join(dirname(repo.dir), "origin.git");
  repo.git("init", "--bare", "-q", "-b", "main", bare);
  repo.git("remote", "add", "origin", bare);
  repo.git("push", "-q", "-u", "origin", "main");
  repo.write("a.txt", "one changed\n");
  repo.write("b.txt", "two changed\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.companionUrl);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const option = (name: RegExp) => view.getByRole("option", { name });

    // Changed files only (#330): Graft's own window has the sync bar and the tools.
    await expect(option(/^a\.txt/)).toBeVisible();
    await expect(view.getByRole("toolbar", { name: "Changes" }).getByRole("button")).toHaveText([
      "Stash…",
      "Shelve…",
      "Changelists",
    ]);
    await expect(view.getByRole("button", { name: /^(Fetch|Pull|Branch)$/ })).toHaveCount(0);

    await option(/^a\.txt/)
      .locator(".include")
      .click();
    await expect(view.getByRole("group", { name: /^Staged 1/ })).toBeVisible();
    await expect(option(/^a\.txt/)).toHaveAttribute("aria-checked", "true");

    await option(/^a\.txt/).dblclick();
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { opened: { preferSprout?: string }[] }).opened))
      .toMatchObject([{ preferSprout: "srctool.graft" }]);

    await view.getByRole("textbox", { name: "Commit summary" }).fill("change a");
    await view.getByRole("button", { name: "Commit and Push" }).click();
    await expect.poll(() => repo.git("--git-dir", bare, "log", "-1", "--format=%s").trim()).toBe("change a");

    // No event reaches a companion: it finds this by looking again.
    repo.write("c.txt", "new\n");
    await expect(option(/^c\.txt, Untracked/)).toBeVisible({ timeout: 10_000 });
  } finally {
    await host.close();
  }
});

test("the companion lists stashes and shelves, opens their files in Graft and brings them back", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "stashed\n");
  repo.git("stash", "push", "-q", "-m", "half done");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.companionUrl);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const saved = view.getByRole("region", { name: "Stashes and shelves" });
    await saved.getByText("Stashes (1)").click();
    await saved.getByRole("button", { name: /^Files of .*half done$/ }).click();
    await saved.getByRole("button", { name: "Open a.txt" }).click();
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { opened: { preferSprout?: string }[] }).opened))
      .toMatchObject([{ preferSprout: "srctool.graft" }]);
    await saved.getByRole("button", { name: /^Pop .*half done$/ }).click();
    await expect(saved.getByText("Stashes (0)")).toBeVisible();
    expect(repo.git("diff")).toContain("stashed");
  } finally {
    await host.close();
  }
});
