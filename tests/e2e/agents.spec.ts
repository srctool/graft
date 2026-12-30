// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

const asked = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { asked: Array<{ method: string; params: Record<string, string> }> }).asked,
  );

test("three agent tasks are created, an overlap is marked, and one is discarded", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const host = await startShell(page, repo);
  try {
    const refs = page.frameLocator("iframe[title=refs]");
    const tree = refs.getByRole("tree", { name: "Repository" });
    const view = page.frameLocator("iframe[title=workbench]");
    const changes = view.getByRole("complementary", { name: "Changes" });
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "New agent task", exact: true }).click();

    const paths: string[] = [];
    for (const task of ["Add login", "Add logout", "Write docs"]) {
      const form = view.getByRole("form", { name: "New agent task" });
      if (!(await form.isVisible())) await view.getByRole("button", { name: "New agent task" }).click();
      await form.getByRole("textbox", { name: "Task for the agent" }).fill(task);
      await expect(form.getByRole("textbox", { name: "Branch" })).toHaveValue(
        `agent/${task.toLowerCase().replace(" ", "-")}`,
      );
      await form.getByRole("button", { name: "Create worktree" }).click();
      const detail = view.getByRole("region", { name: "Agent" });
      await expect(
        detail.getByRole("heading", { name: `agent/${task.toLowerCase().replace(" ", "-")}` }),
      ).toBeVisible();
      paths.push((await detail.locator(".path").textContent()) ?? "");
    }
    const [first, second, third] = paths as [string, string, string];
    writeFileSync(join(first, "a.txt"), "first\n");
    writeFileSync(join(second, "a.txt"), "second\n");

    const list = view.getByRole("list", { name: "Agent worktrees" });
    await view.getByRole("heading", { name: "Agents" }).click();
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await view.locator("body").dispatchEvent("focus");
    await expect(list.getByRole("button", { name: /agent\/add-login.*overlap/ })).toBeVisible({ timeout: 15_000 });
    await expect(list.getByRole("button", { name: /agent\/write-docs.*overlap/ })).toHaveCount(0);

    await list.getByRole("button", { name: /agent\/add-login/ }).click();
    const detail = view.getByRole("region", { name: "Agent" });
    await detail.getByRole("button", { name: "Copy the launch command" }).click();
    await detail.getByRole("button", { name: "Open as project" }).click();
    await expect
      .poll(async () => (await asked(page)).map((a) => a.method))
      .toEqual(["clipboard.write", "projects.open"]);
    const [copied, opened] = await asked(page);
    expect(copied?.params.text).toContain("claude 'Add login'");
    expect(opened?.params.uri).toContain("agent-add-login");

    await list.getByRole("button", { name: /agent\/write-docs/ }).click();
    await detail.getByRole("button", { name: "Discard agent/write-docs" }).click();
    await detail.getByRole("button", { name: "Discard the worktree" }).click();
    await expect(list.getByRole("listitem")).toHaveCount(2);
    expect(existsSync(third)).toBe(false);
    expect(repo.git("branch", "--list", "agent/write-docs")).toContain("agent/write-docs");
  } finally {
    await host.close();
  }
});

test("an agent's hunks are reviewed: one rejected, one commented, the rest committed", async ({ page }) => {
  const base = Array.from({ length: 30 }, (_, i) => `line ${i + 1}\n`).join("");
  const repo = makeRepo({ "a.txt": base });
  const host = await startShell(page, repo);
  try {
    const refs = page.frameLocator("iframe[title=refs]");
    const tree = refs.getByRole("tree", { name: "Repository" });
    const view = page.frameLocator("iframe[title=workbench]");
    const changes = view.getByRole("complementary", { name: "Changes" });
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "New agent task", exact: true }).click();
    await view.getByRole("textbox", { name: "Task for the agent" }).fill("Spell the numbers");
    await view.getByRole("button", { name: "Create worktree" }).click();
    const detail = view.getByRole("region", { name: "Agent" });
    await expect(detail.getByRole("heading", { name: "agent/spell-the-numbers" })).toBeVisible();
    const folder = (await detail.locator(".path").textContent()) ?? "";
    const git = (...args: string[]) => execFileSync("git", ["-C", folder, ...args], { encoding: "utf8" });

    writeFileSync(join(folder, "a.txt"), base.replace("line 2\n", "two\n").replace("line 28\n", "twenty-eight\n"));
    await view.locator("body").evaluate(() => window.dispatchEvent(new Event("focus")));
    await detail.getByRole("button", { name: "Review a.txt" }).click({ timeout: 15_000 });
    const review = view.getByRole("region", { name: "Review" });
    await expect(review.getByRole("article")).toHaveCount(2);

    await review
      .getByRole("article")
      .nth(1)
      .getByRole("button", { name: /^Reject/ })
      .click();
    await expect(review.getByRole("article")).toHaveCount(1);
    expect(readFileSync(join(folder, "a.txt"), "utf8")).toContain("line 28\n");

    await review.getByRole("button", { name: /^Comment/ }).click();
    await review.getByRole("textbox", { name: "Comment" }).fill("Spell them all");
    await review.getByRole("button", { name: "Add comment" }).click();
    await expect(review.getByRole("listitem")).toContainText("a.txt:2: Spell them all");
    await review.getByRole("button", { name: "Copy feedback" }).click();
    await expect.poll(async () => (await asked(page)).at(-1)?.params.text).toBe("a.txt:2: Spell them all");

    await review.getByRole("button", { name: /^Accept/ }).click();
    await expect(review.getByRole("heading", { name: "Accepted" })).toBeVisible();
    await review.getByRole("textbox", { name: "Commit message" }).fill("Spell two");
    await review.getByRole("button", { name: "Commit accepted" }).click();
    await expect(review).toContainText("Committed by the agent");
    expect(git("log", "-1", "--format=%s").trim()).toBe("Spell two");
    expect(git("status", "--porcelain").trim()).toBe("");

    await review.getByRole("button", { name: "Merge into base" }).click();
    await expect.poll(() => repo.git("log", "-1", "--format=%s").trim()).toBe("Spell two");
  } finally {
    await host.close();
  }
});
