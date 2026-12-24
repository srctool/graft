// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

/** Built at run time, so no token-shaped string sits in this file (the guards would block it, and rightly). */
const SECRET = `ghp_${"k".repeat(36)}`;
const MASKED = "ghp_****…kkkk";

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return { host, view: page.frameLocator("iframe[title=changes]") };
}

const subjects = (repo: Repo) => repo.git("log", "--format=%s").trim().split("\n");

test("a guard finding blocks the commit and names the rule, with the secret masked", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("config.ts", `export const token = "${SECRET}";\n`);
  repo.git("add", "config.ts");
  const { host, view } = await open(page, repo);
  try {
    const finding = view.getByRole("listitem").filter({ hasText: "github-token" });
    await expect(finding).toBeVisible();
    await expect(finding.getByText("Blocks")).toBeVisible();
    await expect(finding).toContainText("config.ts:1");
    await expect(finding.getByText(MASKED)).toBeVisible();

    await view.getByLabel("Commit summary").fill("Add config");
    await expect(view.getByRole("button", { name: /^Commit(?! and)/ })).toBeDisabled();
    await expect(view.getByText("1 finding blocks this commit.")).toBeVisible();

    // The secret is nowhere: not on the screen, and the sidecar never sent it.
    expect(await view.locator("body").innerText()).not.toContain(SECRET);
    expect(host.replies.some((r) => r.includes(SECRET))).toBe(false);
    expect(subjects(repo)).toEqual(["initial"]);
  } finally {
    await host.close();
  }
});

test("Unstage file takes the blocked file out of the commit", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("config.ts", `export const token = "${SECRET}";\n`);
  repo.git("add", "config.ts");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Unstage config.ts" }).click();
    await expect.poll(() => repo.git("diff", "--cached", "--name-only").trim()).toBe("");
    await expect(view.getByRole("listitem").filter({ hasText: "github-token" })).toHaveCount(0);
  } finally {
    await host.close();
  }
});

test("Allow once lets the commit through, for that commit only", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("config.ts", `export const token = "${SECRET}";\n`);
  repo.git("add", "config.ts");
  const { host, view } = await open(page, repo);
  try {
    await view.getByLabel("Commit summary").fill("Add config");
    await view.getByRole("button", { name: /^Allow github-token/ }).click();
    await expect(view.getByText("1 finding is allowed for this commit.")).toBeVisible();
    await view.getByRole("button", { name: "Commit 1 file" }).click();
    await expect.poll(() => subjects(repo)[0]).toBe("Add config");
    await expect(view.locator(".commit-box").getByRole("status")).toContainText(/^Committed [0-9a-f]{7}\./);
    // The next commit is checked again.
    repo.write("other.ts", `const t = "${SECRET}";\n`);
    repo.git("add", "other.ts");
    await view.getByRole("button", { name: "Refresh changes" }).click();
    await expect(view.getByRole("listitem").filter({ hasText: "github-token" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a warning shows but does not block", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("google-services.json", "{}\n");
  repo.git("add", "google-services.json");
  const { host, view } = await open(page, repo);
  try {
    const finding = view.getByRole("listitem").filter({ hasText: "google-services.json" });
    await expect(finding.getByText("Warning")).toBeVisible();
    await view.getByLabel("Commit summary").fill("Add services");
    await view.getByRole("button", { name: "Commit 1 file" }).click();
    await expect.poll(() => subjects(repo)[0]).toBe("Add services");
  } finally {
    await host.close();
  }
});

test("stage with the keyboard, write a message, and commit with Mod+Enter", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("a.txt", "two\n");
  const { host, view } = await open(page, repo);
  try {
    await expect(view.getByRole("button", { name: "Commit", exact: true })).toBeDisabled();
    await expect(view.getByText("Stage changes to commit them.")).toBeVisible();
    await view.getByRole("option", { name: /^a\.txt/ }).click();
    await page.keyboard.press("Space");
    await expect(view.getByRole("button", { name: "Commit 1 file" })).toBeDisabled(); // no summary yet
    await view.getByLabel("Commit summary").fill("Change a");
    await view.getByLabel("Commit description").fill("It was one, now two.");
    await page.keyboard.press(`${process.platform === "darwin" ? "Meta" : "Control"}+Enter`);

    await expect.poll(() => subjects(repo)[0]).toBe("Change a");
    expect(repo.git("log", "-1", "--format=%b").trim()).toBe("It was one, now two.");
    await expect(view.getByText("No changes in the working tree.")).toBeVisible();
    await expect(view.getByLabel("Commit summary")).toHaveValue("");
  } finally {
    await host.close();
  }
});

test("the 50/72 guide speaks up for a long summary", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const { host, view } = await open(page, repo);
  try {
    await view.getByLabel("Commit summary").fill("x".repeat(60));
    await expect(view.getByText(/60 characters: a summary of 50 or fewer reads best/)).toBeVisible();
    await view.getByLabel("Commit summary").fill("x".repeat(80));
    await expect(view.getByText(/cut the summary at 72/)).toBeVisible();
  } finally {
    await host.close();
  }
});

test("Amend fills in the last message and rewrites that commit", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const { host, view } = await open(page, repo);
  try {
    await view.getByLabel("Amend last commit").check();
    await expect(view.getByLabel("Commit summary")).toHaveValue("initial");
    await view.getByLabel("Commit summary").fill("initial, reworded");
    await view.getByRole("button", { name: "Amend commit" }).click();
    await expect.poll(() => subjects(repo)).toEqual(["initial, reworded"]);
    await expect(view.locator(".commit-box").getByRole("status")).toContainText(/^Amended/);
  } finally {
    await host.close();
  }
});

test("Sign off adds the trailer", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("b.txt", "new\n");
  repo.git("add", "b.txt");
  const { host, view } = await open(page, repo);
  try {
    await view.getByLabel("Sign off").check();
    await view.getByLabel("Commit summary").fill("Add b");
    await view.getByRole("button", { name: "Commit 1 file" }).click();
    await expect.poll(() => subjects(repo)[0]).toBe("Add b");
    expect(repo.git("log", "-1", "--format=%B")).toContain("Signed-off-by: Graft Test <test@example.invalid>");
  } finally {
    await host.close();
  }
});
