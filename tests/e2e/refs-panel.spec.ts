// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo } from "./host.ts";
import { startShell } from "./shell.ts";

/** `main` with many commits, `old` and the tag `v1` at the very first one. */
function repoWithRefs(): Repo {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("branch", "old");
  repo.git("tag", "v1");
  for (let i = 1; i <= 300; i++) repo.git("commit", "-q", "--allow-empty", "-m", `commit ${i}`);
  return repo;
}

function views(page: Page) {
  const refs = page.frameLocator("iframe[title=refs]");
  const workbench = page.frameLocator("iframe[title=workbench]");
  return {
    refs,
    workbench,
    tree: refs.getByRole("tree", { name: "Repository" }),
    commits: workbench.getByRole("listbox", { name: "Commits" }),
  };
}

test("a click on a branch selects its tip in the history, however far down it is", async ({ page }) => {
  const host = await startShell(page, repoWithRefs());
  try {
    const { tree, commits } = views(page);
    await expect(commits.getByRole("option", { name: /^commit 300,/ })).toBeVisible();
    await tree.getByRole("treeitem", { name: "old" }).click();
    await expect(commits.getByRole("option", { name: /^initial,/ })).toHaveAttribute("aria-selected", "true");
  } finally {
    await host.close();
  }
});

test("Enter checks a branch out and the toolbar follows; a tag asks first", async ({ page }) => {
  const repo = repoWithRefs();
  const host = await startShell(page, repo);
  try {
    const { refs, tree, workbench } = views(page);
    await tree.getByRole("treeitem", { name: "old" }).focus();
    await page.keyboard.press("Enter");
    await expect.poll(() => repo.git("branch", "--show-current").trim()).toBe("old");
    await expect(workbench.getByRole("button", { name: "Branch", exact: true })).toContainText("old");

    await tree.getByRole("treeitem", { name: /^▸ Tags \(1\)/ }).click();
    await tree.getByRole("treeitem", { name: "v1" }).dblclick();
    await refs.getByRole("button", { name: "Check out v1" }).click();
    await expect.poll(() => repo.git("branch", "--show-current").trim()).toBe("");
  } finally {
    await host.close();
  }
});

test("typing on the tree filters it, and it works at 160 px", async ({ page }) => {
  const host = await startShell(page, repoWithRefs());
  try {
    await page.addStyleTag({ content: ".side{width:160px !important}" });
    const { refs, tree } = views(page);
    await tree.getByRole("treeitem", { name: "old" }).focus();
    await page.keyboard.type("v1");
    await expect(refs.getByRole("textbox", { name: "Filter the left panel" })).toHaveValue("v1");
    await expect(tree.getByRole("treeitem", { name: "v1" })).toBeVisible();
    await expect(tree.getByRole("treeitem", { name: "old" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(tree.getByRole("treeitem", { name: "old" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("solo and hide from the panel narrow the history, its list agrees, and either clears both", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("checkout", "-q", "-b", "side");
  repo.git("commit", "-q", "--allow-empty", "-m", "only on side");
  repo.git("checkout", "-q", "main");
  repo.git("commit", "-q", "--allow-empty", "-m", "only on main");
  const host = await startShell(page, repo);
  try {
    const { refs, tree, commits, workbench } = views(page);
    const onSide = commits.getByRole("option", { name: /^only on side,/ });
    await expect(onSide).toBeVisible();
    const side = tree.getByRole("treeitem", { name: /^side/ });

    await side.click({ button: "right" });
    await refs.getByRole("menuitemcheckbox", { name: "Hide" }).click();
    await expect(onSide).toHaveCount(0);
    await expect(side).toContainText("hidden");

    await workbench.getByRole("button", { name: "Filter", exact: true }).click();

    await workbench.getByRole("button", { name: "Solo or hide branches" }).click();
    await expect(workbench.getByRole("button", { name: "Hide side" })).toHaveAttribute("aria-pressed", "true");
    await workbench.getByRole("button", { name: "Show every branch" }).click();
    await expect(onSide).toBeVisible();
    await expect(side).not.toContainText("hidden");

    await side.press("Shift+F10");
    await refs.getByRole("menuitemcheckbox", { name: "Solo" }).press("Enter");
    await expect(commits.getByRole("option", { name: /^only on main,/ })).toHaveCount(0);
    await expect(workbench.getByRole("button", { name: "Solo side" })).toHaveAttribute("aria-pressed", "true");
    await side.click({ button: "right" });
    await refs.getByRole("menuitem", { name: "Show every branch" }).click();
    await expect(commits.getByRole("option", { name: /^only on main,/ })).toBeVisible();
    await expect(workbench.getByRole("button", { name: "Solo side" })).toHaveAttribute("aria-pressed", "false");
  } finally {
    await host.close();
  }
});

test("a pinned branch stays first after the panel is loaded again", async ({ page }) => {
  const host = await startShell(page, repoWithRefs());
  try {
    const { refs, tree } = views(page);
    const first = tree.getByRole("treeitem").nth(1);
    await expect(first).toContainText("main");
    await tree.getByRole("treeitem", { name: /^old/ }).click({ button: "right" });
    await refs.getByRole("menuitemcheckbox", { name: "Pin" }).click();
    await expect(first).toContainText("old");
    await host.restartView("refs");
    await expect(first).toContainText("old");
    await expect(first).toContainText("pinned");
  } finally {
    await host.close();
  }
});

test("a long section scrolls on its own, and the other headings stay in view", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  for (let i = 0; i < 40; i++) repo.git("branch", `feature/number-${i}`);
  await page.setViewportSize({ width: 1200, height: 420 });
  const host = await startShell(page, repo);
  try {
    const tree = page.frameLocator("iframe[title=refs]").getByRole("tree", { name: "Repository" });
    await expect(tree.getByRole("treeitem", { name: "feature/number-0" })).toBeVisible();
    for (const name of [/Local \(41\)/, /Remote/, /Tags/, /Worktrees/]) {
      await expect(tree.getByRole("treeitem", { name })).toBeInViewport();
    }
    await expect(tree.getByRole("treeitem", { name: "main", exact: true })).not.toBeInViewport();
  } finally {
    await host.close();
  }
});
