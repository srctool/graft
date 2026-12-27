// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo } from "./host.ts";
import { startShell } from "./shell.ts";

/** A repository with `count` commits, `commit 1` the oldest, and one changed file. */
function repoWithHistory(count: number): Repo {
  const repo = makeRepo({ "a.txt": "one\n" });
  for (let i = 1; i <= count; i++) repo.git("commit", "-q", "--allow-empty", "-m", `commit ${i}`);
  repo.write("a.txt", "one changed\n");
  return repo;
}

function views(page: Page) {
  const workbench = page.frameLocator("iframe[title=workbench]");
  const changes = workbench.getByRole("complementary", { name: "Changes" });
  return {
    changes,
    commits: workbench.getByRole("listbox", { name: "Commits" }),
    diff: workbench.getByRole("listbox", { name: "Changes in the file" }),
    back: workbench.getByRole("button", { name: "History ›" }),
    workbench,
    openFromChanges: () => changes.getByRole("option", { name: /^a\.txt/ }).dblclick(),
  };
}

test("FR opening a changed file shows its diff", async ({ page }) => {
  const host = await startShell(page, repoWithHistory(1));
  try {
    const { diff, openFromChanges } = views(page);
    await openFromChanges();
    await expect(diff.getByRole("option", { name: "Added line 1: one changed" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("History › and Escape go back to the graph as it was left: same commit, same scroll", async ({ page }) => {
  const host = await startShell(page, repoWithHistory(60));
  try {
    const { commits, diff, back, openFromChanges } = views(page);
    await expect(back).toBeHidden();
    // The history is read: `End` before that has no row to go to.
    await expect(commits.getByRole("option").first()).toBeVisible();
    await commits.focus();
    await page.keyboard.press("End");
    const selected = commits.getByRole("option", { selected: true });
    await expect(selected).toHaveAttribute("aria-label", /initial/);
    // A few rows up, so that the selected row stays in view when the list is scrolled off its end.
    for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowUp");
    await expect(selected).toHaveAttribute("aria-label", /commit 5,/);
    await commits.evaluate((list) => {
      list.scrollTop -= 48;
    });
    const scroll = await commits.evaluate((list) => list.scrollTop);
    expect(scroll).toBeGreaterThan(0);

    for (const leave of ["button", "Escape"]) {
      await host.openUri("croft://local/p/a.txt?side=worktree");
      await expect(diff).toBeVisible();
      await expect(commits).toBeHidden();
      if (leave === "button") await back.click();
      else {
        await diff.focus();
        await page.keyboard.press("Escape");
      }
      await expect(commits).toBeVisible();
      await expect(diff).toBeHidden();
      await expect(selected).toHaveAttribute("aria-label", /commit 5,/);
      expect(await commits.evaluate((list) => list.scrollTop)).toBe(scroll);
    }
  } finally {
    await host.close();
  }
});

test("Escape clears a selection of lines before it leaves the diff", async ({ page }) => {
  const host = await startShell(page, repoWithHistory(1));
  try {
    const { diff, commits, openFromChanges } = views(page);
    await openFromChanges();
    const line = diff.getByRole("option", { name: "Added line 1: one changed" });
    await line.click();
    await expect(line).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Escape");
    await expect(line).toHaveAttribute("aria-selected", "false");
    await expect(diff).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(commits).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a file in a commit opens with the breadcrumb", async ({ page }) => {
  const repo = repoWithHistory(1);
  const hash = repo.git("rev-parse", "HEAD~1").trim();
  const host = await startShell(page, repo);
  try {
    const { diff, back, commits, workbench } = views(page);
    await expect(commits).toBeVisible();
    await host.openUri(`croft://local/p/a.txt?side=${hash}`);
    await expect(workbench.getByText(`Commit ${hash.slice(0, 7)}`)).toBeVisible();
    await expect(diff.getByRole("option", { name: "Added line 1: one" })).toBeVisible();
    await back.click();
    await expect(commits).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a file of another project, opened before Graft was used: its diff, then the graph on screen", async ({
  page,
}) => {
  const one = repoWithHistory(1);
  const two = makeRepo({ "b.txt": "two\n" });
  two.write("b.txt", "two changed\n");
  const host = await startShell(page, one, { q: two });
  try {
    const { diff, back, commits, workbench } = views(page);
    // Right after the frames were made, as Farmhand or Tend would.
    await host.openUri("croft://local/q/b.txt?side=worktree");
    await expect(diff.getByRole("option", { name: "Added line 1: two changed" })).toBeVisible();
    await back.click();
    await expect(commits).toBeVisible();
    await expect(workbench.getByRole("option", { name: /commit 1/ })).toBeVisible();
    // Dismissed, so it isn't waiting over there.
    host.projectActivated("q");
    await expect(workbench.getByRole("option", { name: /commit 1/ })).toHaveCount(0);
    await expect(commits).toBeVisible();
    await expect(diff).toBeHidden();
  } finally {
    await host.close();
  }
});

test("each project keeps its own page: nothing of one shows under another", async ({ page }) => {
  const one = repoWithHistory(1);
  const two = makeRepo({ "b.txt": "two\n" });
  const host = await startShell(page, one, { q: two });
  try {
    const { diff, commits, workbench, openFromChanges } = views(page);
    await openFromChanges();
    const line = diff.getByRole("option", { name: "Added line 1: one changed" });
    await expect(line).toBeVisible();

    host.projectActivated("q");
    await expect(commits).toBeVisible();
    await expect(diff).toBeHidden();
    await expect(workbench.getByRole("option", { name: /commit 1/ })).toHaveCount(0);

    host.projectActivated("p");
    await expect(line).toBeVisible();
    await expect(commits).toBeHidden();
  } finally {
    await host.close();
  }
});

test("an open diff comes back with the frame", async ({ page }) => {
  const host = await startShell(page, repoWithHistory(1));
  try {
    const { diff, commits, openFromChanges } = views(page);
    await openFromChanges();
    const line = diff.getByRole("option", { name: "Added line 1: one changed" });
    await expect(line).toBeVisible();
    await host.restartView("workbench");
    await expect(line).toBeVisible();
    await expect(commits).toBeHidden();
  } finally {
    await host.close();
  }
});

test("every command and resource opens as a page of the main view, and goes back to the graph", async ({ page }) => {
  const host = await startShell(page, repoWithHistory(1));
  try {
    const { commits, back, workbench } = views(page);
    await expect(commits).toBeVisible();
    const pages = [
      ["pulls", workbench.getByRole("heading", { name: "Sign in to GitHub" })],
      ["issues", workbench.getByRole("heading", { name: "Sign in to GitHub" })],
      ["work", workbench.getByRole("button", { name: "Read My Work again" })],
      ["localHistory", workbench.locator(".page > .history")],
      ["reflog", workbench.locator(".page > .reflog")],
      ["compare", workbench.locator(".page > .compare")],
    ] as const;
    for (const [command, content] of pages) {
      await host.runCommand(`srctool.graft.${command}`);
      await expect(content).toBeVisible();
      await expect(commits).toBeHidden();
      await back.click();
      await expect(commits).toBeVisible();
      await expect(content).toBeHidden();
    }
    // The first opener takes it: all of them hand to the one view.
    await host.openUri("croft://local/p/?pull=1");
    await expect(workbench.locator(".page > .pull:not(.issue)")).toBeVisible();
    await back.click();
    await host.openUri("croft://local/p/?issue=1");
    await expect(workbench.locator(".page > .issue")).toBeVisible();
    await back.click();
    await expect(commits).toBeVisible();
  } finally {
    await host.close();
  }
});
