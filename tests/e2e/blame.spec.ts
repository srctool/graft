// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("a blame names each line's commit, goes back before it, and leads to the history", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\ntwo\n" });
  repo.write("a.txt", "one\nTWO\n");
  repo.git("commit", "-q", "-am", "shout the second line");
  repo.write("a.txt", "one\nTWO\nthree\n");
  const shell = await startShell(page, repo);
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    await expect(view.getByRole("listbox").first()).toBeVisible();
    const id = await page.evaluate(
      async () =>
        (
          await (window as unknown as { sidecarCall(m: string): Promise<{ result: { id: string } }> }).sidecarCall(
            "host.active",
          )
        ).result.id,
    );
    const root = `croft://local/${id}/`;
    expect(await shell.openUri(`${root}a.txt?blame=worktree`)).toBeTruthy();
    await expect(view.getByRole("heading", { name: "Blame: a.txt" })).toBeVisible();
    await expect(view.getByText("Not committed yet")).toBeVisible();
    await view
      .getByRole("button", { name: /shout the second line$/ })
      .first()
      .waitFor();

    await view.getByRole("button", { name: /^Blame before/ }).click();
    await expect(view.getByText("two", { exact: true })).toBeVisible();
    await expect(view.getByRole("button", { name: /shout the second line$/ })).toHaveCount(0);

    await view.getByRole("button", { name: /^[0-9a-f]{7} by / }).press("Enter");
    await expect(view.getByRole("heading", { name: "Blame: a.txt" })).toBeHidden();
  } finally {
    await shell.close();
  }
});
