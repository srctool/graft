// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("a bisect finds the commit that broke it, without touching the working tree", async ({ page }) => {
  const repo = makeRepo({ "state.txt": "ok\n" });
  for (let n = 1; n <= 6; n += 1) {
    writeFileSync(join(repo.dir, "state.txt"), n >= 4 ? `broken ${n}\n` : `ok ${n}\n`);
    repo.git("commit", "-qam", `change ${n}`);
  }
  const head = repo.git("rev-parse", "HEAD");
  const host = await startShell(page, repo);
  try {
    const tree = page.frameLocator("iframe[title=refs]").getByRole("tree", { name: "Repository" });
    await tree.getByRole("treeitem", { name: /^▸ Bisect/ }).click();
    await tree.getByRole("treeitem", { name: "Find the commit that broke it" }).click();
    const view = page.frameLocator("iframe[title=workbench]");
    await view.getByRole("textbox", { name: "Good commit" }).fill("HEAD~6");
    await view.getByRole("button", { name: "Start the bisect" }).click();

    await expect(view.getByRole("heading", { name: "Try this commit" })).toBeVisible();
    const under = view.locator(".running .commit");
    const done = view.getByRole("heading", { name: "The first bad commit" });
    let tried = "";
    while (!(await done.isVisible())) {
      tried = (await under.textContent()) ?? "";
      const n = Number(tried.split(" ").at(-1));
      await view.getByRole("button", { name: `This commit is ${n >= 4 ? "bad" : "good"}` }).click();
      // The next commit to try, or the answer.
      await expect.poll(async () => (await done.isVisible()) || (await under.textContent()) !== tried).toBe(true);
    }
    await expect(view.getByRole("heading", { name: "The first bad commit" })).toBeVisible();
    await expect(under).toContainText("change 4");
    await expect(view.getByRole("textbox", { name: "Good commit" })).toBeHidden();

    await view.getByRole("button", { name: "Finish the bisect" }).click();
    await expect(view.getByRole("textbox", { name: "Good commit" })).toBeVisible();
    expect(repo.git("rev-parse", "HEAD")).toBe(head);
    expect(repo.git("worktree", "list").trim().split("\n")).toHaveLength(1);
    expect(readFileSync(join(repo.dir, "state.txt"), "utf8")).toBe("broken 6\n");
  } finally {
    await host.close();
  }
});
