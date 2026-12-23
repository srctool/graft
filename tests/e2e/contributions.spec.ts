// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

const ITEM = "graft.branch";

test("the status bar shows the branch, the dock badge counts the changed files, and both follow the repository", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.write("one.txt", "1\n");
  repo.write("two.txt", "2\n");
  const host = await startHost(repo);
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    // The changes view opened the root: the item and the badge are on the host.
    await expect.poll(() => host.statusItems()[ITEM]?.text).toBe("main");
    expect(host.statusItems()[ITEM]?.tooltip).toMatch(/^On branch main/);
    await expect.poll(() => host.badge()).toBe(2);

    // A branch and one more file, as a terminal would make them, reported by Croft's watcher.
    repo.git("checkout", "-q", "-b", "topic");
    repo.write("three.txt", "3\n");
    host.fsChanged([".git/HEAD", "three.txt"]);
    await expect.poll(() => host.statusItems()[ITEM]?.text).toBe("topic");
    await expect.poll(() => host.badge()).toBe(3);

    // Committing everything clears the badge; the item stays.
    repo.git("add", "-A");
    repo.git("commit", "-q", "-m", "all");
    host.fsChanged([".git/refs/heads/topic", "one.txt"]);
    await expect.poll(() => host.badge()).toBeNull();
    expect(Object.keys(host.statusItems())).toEqual([ITEM]);
  } finally {
    await host.close();
  }
});

test("the status item and the badge follow the project of the selected tab", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.write("one.txt", "1\n");
  const host = await startHost(repo);
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    await expect.poll(() => host.statusItems()[ITEM]?.text).toBe("main");
    await expect.poll(() => host.badge()).toBe(1);

    // The user selects a tab of another project, one Graft has not opened: nothing of this one is on the bar.
    host.projectActivated("other");
    await expect.poll(() => host.statusItems()[ITEM]).toBeUndefined();
    await expect.poll(() => host.badge()).toBeNull();

    // And back.
    host.projectActivated("p");
    await expect.poll(() => host.statusItems()[ITEM]?.text).toBe("main");
    await expect.poll(() => host.badge()).toBe(1);
  } finally {
    await host.close();
  }
});
