// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makePlainFolder, makeRepo, startHost } from "./host.ts";

async function open(page: import("@playwright/test").Page, repo: ReturnType<typeof makeRepo>) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return host;
}

const cached = (repo: ReturnType<typeof makeRepo>) =>
  repo.git("diff", "--cached", "--name-only").trim().split("\n").filter(Boolean);

test("stage and unstage files with the keyboard alone", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n", "b.txt": "two\n" });
  repo.write("a.txt", "one changed\n");
  repo.write("c.txt", "new\n");
  const host = await open(page, repo);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const list = view.getByRole("listbox", { name: "Changed files" });
    const option = (name: RegExp) => view.getByRole("option", { name });

    // The two files are in Unstaged: one modified, one untracked.
    await expect(option(/^a\.txt, Modified/)).toBeVisible();
    await expect(option(/^c\.txt, Untracked/)).toBeVisible();
    await expect(view.getByRole("group", { name: /^Unstaged 2/ })).toBeVisible();

    // Tab reaches the list; the first file is the cursor.
    for (let i = 0; i < 6; i++) {
      await page.keyboard.press("Tab");
      if (await list.evaluate((node) => node === node.ownerDocument.activeElement)) break;
    }
    await expect(list).toBeFocused();
    await expect(option(/^a\.txt/)).toHaveAttribute("aria-selected", "true");

    // Space stages a.txt; the cursor moves on to the next file of the list.
    await page.keyboard.press("Space");
    await expect.poll(() => cached(repo)).toEqual(["a.txt"]);
    await expect(view.getByRole("group", { name: /^Staged 1/ })).toBeVisible();
    await expect(option(/^c\.txt/)).toHaveAttribute("aria-selected", "true");

    // Space again stages c.txt, which git sees as a new file.
    await page.keyboard.press("Space");
    await expect.poll(() => cached(repo)).toEqual(["a.txt", "c.txt"]);
    await expect(view.getByRole("group", { name: /^Unstaged/ })).toHaveCount(0);

    // Home, then Space on a staged file unstages it.
    await page.keyboard.press("Home");
    await expect(option(/^a\.txt, Modified/)).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Space");
    await expect.poll(() => cached(repo)).toEqual(["c.txt"]);
    await expect(view.getByRole("group", { name: /^Unstaged 1/ })).toBeVisible();

    // The screen-reader line says what happened.
    await expect(view.locator(".pane").getByRole("status")).toContainText("Unstaged a.txt");
  } finally {
    await host.close();
  }
});

test("the rarer actions are in one menu that Escape closes", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "changed\n");
  repo.write("b.txt", "new\n");
  const host = await open(page, repo);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const menu = view.getByRole("group", { name: "More actions" });
    await expect(menu).toBeHidden();
    const more = view.getByRole("button", { name: "More actions" });
    await more.click();
    for (const group of ["Changes", "History", "Repository"])
      await expect(menu.getByRole("group", { name: group })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(menu).toBeHidden();
    await expect(more).toBeFocused();
  } finally {
    await host.close();
  }
});

test("Stage all and Unstage all move every file", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "changed\n");
  repo.write("b.txt", "new\n");
  const host = await open(page, repo);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    await view.getByRole("button", { name: "Stage all changes", exact: true }).click();
    await expect.poll(() => cached(repo)).toEqual(["a.txt", "b.txt"]);
    await expect(view.getByRole("button", { name: "Stage all changes", exact: true })).toHaveCount(0);
    await view.getByRole("button", { name: "Unstage all changes", exact: true }).click();
    await expect.poll(() => cached(repo)).toEqual([]);
  } finally {
    await host.close();
  }
});

test("a clean repository says why the list is empty", async ({ page }) => {
  const host = await open(page, makeRepo({ "a.txt": "one\n" }));
  try {
    await expect(
      page
        .frameLocator("iframe[title=changes]")
        .getByText("No changes in the working tree. Edit a file and it shows up here."),
    ).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a folder that is not a repository says so", async ({ page }) => {
  const host = await open(page, makePlainFolder());
  try {
    await expect(
      page
        .frameLocator("iframe[title=changes]")
        .getByText("This folder isn't a Git repository, so there are no changes to show."),
    ).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a failed load shows the code and Show output, and Retry loads the list", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "changed\n");
  const host = await startHost(repo);
  host.failNext("graft.status");
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    await expect(view.locator(".pane").getByRole("alert")).toContainText("Git couldn't read the status.");
    await expect(view.locator(".pane").getByRole("alert")).toContainText("GIT-X-RUN-FAIL");
    await view.getByRole("button", { name: "Show output" }).click();
    await expect(view.locator(".pane").getByRole("alert")).toContainText("git status exited with code 128");
    await view.getByRole("button", { name: "Retry" }).click();
    await expect(view.getByRole("option", { name: /^a\.txt, Modified/ })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("Discard asks first, then puts the file back and keeps a copy", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "changed\n");
  const host = await open(page, repo);
  try {
    const view = page.frameLocator("iframe[title=changes]");
    const list = view.getByRole("listbox", { name: "Changed files" });
    await expect(view.getByRole("option", { name: /^a\.txt/ })).toBeVisible();
    await list.focus();
    await page.keyboard.press("Delete");
    const dialog = view.getByRole("alertdialog", { name: "Discard changes" });
    await expect(dialog).toContainText("A copy is kept in Local history.");
    await dialog.getByRole("button", { name: "Discard a.txt" }).click();
    await expect.poll(() => repo.git("status", "--porcelain")).toBe("");
    expect(repo.git("show", "refs/graft/history/main:a.txt")).toBe("changed\n");
  } finally {
    await host.close();
  }
});
