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

test("a file's history follows a rename, from the diff, the commit's files and a command", async ({ page }) => {
  const repo = makeRepo({ "old.txt": "one\ntwo\nthree\n" });
  repo.git("mv", "old.txt", "new.txt");
  repo.git("commit", "-q", "-m", "rename it");
  repo.write("new.txt", "one\ntwo\nTHREE\n");
  const shell = await startShell(page, repo);
  const view = page.frameLocator("iframe[title=workbench]");
  const heading = view.getByRole("heading", { name: "History: new.txt" });
  try {
    // From the commit's files.
    await view.getByRole("option", { name: /rename it/ }).click();
    await view.getByRole("button", { name: "History of new.txt" }).click();
    await expect(heading).toBeVisible();
    await expect(view.getByRole("button", { name: /renamed from old\.txt/ })).toBeVisible();
    await expect(view.getByRole("button", { name: /^initial/ })).toBeVisible();
    // A row opens that commit's change, and the diff leads to the blame.
    await view.getByRole("button", { name: /^initial/ }).click();
    await view.getByRole("button", { name: "Who last changed each line" }).click();
    await expect(view.getByRole("heading", { name: "Blame: old.txt" })).toBeVisible();
    await view.getByRole("button", { name: "History ›" }).click();

    // From the changed files.
    await view.getByRole("button", { name: "Uncommitted changes (1 file)" }).click();
    await view.getByTitle("File history of new.txt").click();
    await expect(heading).toBeVisible();
    await view.getByRole("button", { name: "History ›" }).click();

    // From the command, with and without a file selected.
    await shell.runCommand("srctool.graft.blameFile");
    await expect
      .poll(() =>
        page.evaluate(() => (window as unknown as { asked: { method: string }[] }).asked.map((a) => a.method)),
      )
      .toContain("ui.notify");
    await page.evaluate(async () => {
      const w = window as unknown as {
        selection: string[];
        sidecarCall(m: string): Promise<{ result: { id: string } }>;
      };
      w.selection = [`croft://local/${(await w.sidecarCall("host.active")).result.id}/new.txt`];
    });
    await shell.runCommand("srctool.graft.blameFile");
    await expect(view.getByRole("heading", { name: "Blame: new.txt" })).toBeVisible();
  } finally {
    await shell.close();
  }
});
