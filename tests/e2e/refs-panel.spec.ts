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
    tree: refs.getByRole("tree", { name: "Branches and tags" }),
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
    await expect(refs.getByRole("textbox", { name: "Filter branches and tags" })).toHaveValue("v1");
    await expect(tree.getByRole("treeitem", { name: "v1" })).toBeVisible();
    await expect(tree.getByRole("treeitem", { name: "old" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(tree.getByRole("treeitem", { name: "old" })).toBeVisible();
  } finally {
    await host.close();
  }
});
