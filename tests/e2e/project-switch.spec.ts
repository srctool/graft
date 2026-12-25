// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makePlainFolder, makeRepo, startHost } from "./host.ts";

test("the side panel follows a project switch: list, branch and commit draft, and each project keeps its own", async ({
  page,
}) => {
  const one = makeRepo({ "a.txt": "a\n" });
  one.write("only-in-one.txt", "1\n");
  const two = makeRepo({ "b.txt": "b\n" });
  two.git("checkout", "-q", "-b", "feature");
  two.write("only-in-two.txt", "2\n");
  const host = await startHost(one, { q: two });
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const view = page.frameLocator("iframe[title=changes]");
    const branch = view.getByRole("button", { name: "Branch", exact: true });

    // Project p: its file, its branch, and a message the user starts writing.
    await expect(view.getByText("only-in-one.txt")).toBeVisible();
    await expect(branch).toContainText("main");
    await view.getByLabel("Commit summary").fill("Work in progress in one");

    // The user selects a tab of project q: the panel now shows q's repository, with an empty box.
    host.projectActivated("q");
    await expect(view.getByText("only-in-two.txt")).toBeVisible();
    await expect(view.getByText("only-in-one.txt")).toHaveCount(0);
    await expect(branch).toContainText("feature");
    await expect(view.getByLabel("Commit summary")).toHaveValue("");
    await view.getByLabel("Commit summary").fill("Idea for two");

    // And back to p: its list, its branch, and the message as it was left.
    host.projectActivated("p");
    await expect(view.getByText("only-in-one.txt")).toBeVisible();
    await expect(view.getByText("only-in-two.txt")).toHaveCount(0);
    await expect(branch).toContainText("main");
    await expect(view.getByLabel("Commit summary")).toHaveValue("Work in progress in one");

    // q kept its own message too.
    host.projectActivated("q");
    await expect(view.getByLabel("Commit summary")).toHaveValue("Idea for two");
  } finally {
    await host.close();
  }
});

test("staging in one project does not touch the other, and a switch in the middle does not mix the lists", async ({
  page,
}) => {
  const one = makeRepo({ "a.txt": "a\n" });
  one.write("in-one.txt", "1\n");
  const two = makeRepo({ "b.txt": "b\n" });
  two.write("in-two.txt", "2\n");
  const host = await startHost(one, { q: two });
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const view = page.frameLocator("iframe[title=changes]");
    await expect(view.getByText("in-one.txt")).toBeVisible();

    // Two quick switches: the panel ends on the last project, with that project's list only.
    host.projectActivated("q");
    host.projectActivated("p");
    host.projectActivated("q");
    await expect(view.getByText("in-two.txt")).toBeVisible();
    await expect(view.getByText("in-one.txt")).toHaveCount(0);

    // Stage in q: only q's index moves.
    await view.getByRole("button", { name: "Stage all changes", exact: true }).click();
    await expect.poll(() => two.git("diff", "--cached", "--name-only").trim()).toBe("in-two.txt");
    expect(one.git("diff", "--cached", "--name-only").trim()).toBe("");
  } finally {
    await host.close();
  }
});

test("a project that is not a repository says so, and the next project is fine", async ({ page }) => {
  const one = makeRepo({ "a.txt": "a\n" });
  one.write("in-one.txt", "1\n");
  const plain = makePlainFolder();
  const host = await startHost(one, { plain });
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const view = page.frameLocator("iframe[title=changes]");
    await expect(view.getByText("in-one.txt")).toBeVisible();
    host.projectActivated("plain");
    await expect(view.getByText("This folder isn't a Git repository")).toBeVisible();
    await expect(view.getByText("in-one.txt")).toHaveCount(0);
    host.projectActivated("p");
    await expect(view.getByText("in-one.txt")).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a diff tab keeps its own file when the project changes", async ({ page }) => {
  const one = makeRepo({ "f.txt": "one\n" });
  one.write("f.txt", "one changed\n");
  const two = makeRepo({ "g.txt": "two\n" });
  two.write("g.txt", "two changed\n");
  const host = await startHost(one, { q: two });
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const changes = page.frameLocator("iframe[title=changes]");
    const diff = page.frameLocator("iframe[title=diff]");
    await changes.getByRole("option", { name: /^f\.txt, Modified/ }).click();
    await page.keyboard.press("Enter");
    await expect(diff.getByText("one changed")).toBeVisible();

    // The side panel moves to project q; the diff tab is still project p's file.
    host.projectActivated("q");
    await expect(changes.getByText("g.txt")).toBeVisible();
    await expect(diff.getByText("one changed")).toBeVisible();
    await expect(diff.getByText("two changed")).toHaveCount(0);
  } finally {
    await host.close();
  }
});
