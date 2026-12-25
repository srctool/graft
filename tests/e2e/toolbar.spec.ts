// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { dirname, join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return { host, view: page.frameLocator("iframe[title=changes]") };
}

/** A repository whose `origin` is a bare repository next to it, with `main` already pushed. */
function withOrigin() {
  const repo = makeRepo({ "a.txt": "one\n" });
  const bare = join(dirname(repo.dir), "origin.git");
  repo.git("init", "--bare", "-q", "-b", "main", bare);
  repo.git("remote", "add", "origin", bare);
  repo.git("push", "-q", "-u", "origin", "main");
  /** Another clone pushes a commit, as a teammate would. */
  const teammate = (file: string) => {
    const other = join(dirname(repo.dir), `other-${file}`);
    repo.git("clone", "-q", bare, other);
    const id = ["-C", other, "-c", "user.name=Mate", "-c", "user.email=mate@example.invalid"];
    repo.git(...id, "commit", "-q", "--allow-empty", "-m", `mate ${file}`);
    repo.git("-C", other, "push", "-q", "origin", "main");
  };
  return { repo, bare, teammate };
}

test("the toolbar shows the branch and its counts", async ({ page }) => {
  const { repo } = withOrigin();
  repo.write("b.txt", "x\n");
  repo.git("add", "b.txt");
  repo.git("commit", "-q", "-m", "local");
  const { host, view } = await open(page, repo);
  try {
    await expect(view.getByRole("button", { name: "Branch", exact: true })).toContainText("main");
    await expect(view.getByLabel("Ahead and behind")).toHaveText("↑1");
  } finally {
    await host.close();
  }
});

test("Fetch brings a teammate's commit and the behind count shows it", async ({ page }) => {
  const { repo, teammate } = withOrigin();
  const { host, view } = await open(page, repo);
  try {
    teammate("one");
    await view.getByRole("button", { name: "Fetch" }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText(/^Fetched: \d+ refs? updated\./);
    await expect(view.getByLabel("Ahead and behind")).toHaveText("↓1");
    await view.getByRole("button", { name: "Fetch" }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Fetched: nothing new.");
  } finally {
    await host.close();
  }
});

test("Pull fast-forwards, and says it is up to date the second time", async ({ page }) => {
  const { repo, teammate } = withOrigin();
  const { host, view } = await open(page, repo);
  try {
    teammate("two");
    await view.getByRole("button", { name: "Pull", exact: true }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Pulled: fast-forwarded.");
    expect(repo.git("log", "-1", "--format=%s").trim()).toBe("mate two");
    await view.getByRole("button", { name: "Pull", exact: true }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Already up to date.");
  } finally {
    await host.close();
  }
});

test("Pull options offers rebase", async ({ page }) => {
  const { repo, teammate } = withOrigin();
  repo.write("b.txt", "x\n");
  repo.git("add", "b.txt");
  repo.git("commit", "-q", "-m", "local");
  const { host, view } = await open(page, repo);
  try {
    teammate("three");
    await view.getByRole("button", { name: "Pull options" }).click();
    await view.getByRole("menuitem", { name: "Pull: Rebase" }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Pulled: rebased.");
    expect(repo.git("log", "--format=%s").trim().split("\n")).toEqual(["local", "mate three", "initial"]);
  } finally {
    await host.close();
  }
});

test("Push sends the commit, and a rejected push shows git's message and the code", async ({ page }) => {
  const { repo, bare, teammate } = withOrigin();
  repo.write("b.txt", "x\n");
  repo.git("add", "b.txt");
  repo.git("commit", "-q", "-m", "local");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Push", exact: true }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Pushed main to origin.");
    expect(repo.git("--git-dir", bare, "log", "-1", "--format=%s").trim()).toBe("local");
    await expect(view.getByLabel("Ahead and behind")).toHaveText("");

    teammate("four");
    repo.write("c.txt", "y\n");
    repo.git("add", "c.txt");
    repo.git("commit", "-q", "-m", "second");
    await view.getByRole("button", { name: "Fetch" }).click();
    await expect(view.getByLabel("Ahead and behind")).toHaveText("↑1 ↓1");
    await view.getByRole("button", { name: "Push", exact: true }).click();
    const problem = view.locator(".syncbar").getByRole("alert");
    await expect(problem).toContainText(/GIT-R-PUSH/);
    await expect(problem).toContainText("The remote refused the push");
    await expect(view.getByRole("button", { name: "Push", exact: true })).toBeEnabled();
  } finally {
    await host.close();
  }
});

test("a branch with no upstream is published, setting its upstream", async ({ page }) => {
  const { repo } = withOrigin();
  repo.git("switch", "-q", "-c", "topic");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Publish" }).click();
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Pushed topic to origin.");
    expect(repo.git("config", "branch.topic.remote").trim()).toBe("origin");
    await expect(view.getByRole("button", { name: "Push", exact: true })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("the branch popup finds a branch by typing and switches with Enter", async ({ page }) => {
  const { repo } = withOrigin();
  repo.git("branch", "feature/login");
  repo.git("branch", "other");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Branch", exact: true }).click();
    const filter = view.getByRole("combobox", { name: "Filter branches" });
    await expect(filter).toBeFocused();
    await expect(view.getByRole("option")).toHaveCount(3);
    await filter.fill("log");
    await expect(view.getByRole("option")).toHaveCount(2); // feature/login, and Create
    await page.keyboard.press("Enter");
    await expect.poll(() => repo.git("branch", "--show-current").trim()).toBe("feature/login");
    await expect(view.getByRole("button", { name: "Branch", exact: true })).toContainText("feature/login");
    await expect(view.locator(".syncbar").getByRole("listbox")).toBeHidden();
  } finally {
    await host.close();
  }
});

test("typing a new name creates the branch from the current one", async ({ page }) => {
  const { repo } = withOrigin();
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Branch", exact: true }).click();
    await view.getByRole("combobox", { name: "Filter branches" }).fill("topic/new");
    await view.getByRole("option", { name: /Create branch “topic\/new”/ }).click();
    await expect.poll(() => repo.git("branch", "--show-current").trim()).toBe("topic/new");
    await expect(view.locator(".syncbar").getByRole("status")).toHaveText("Created and switched to topic/new.");
  } finally {
    await host.close();
  }
});

test("a remote branch is checked out as a local one tracking it; the current branch can't be chosen", async ({
  page,
}) => {
  const { repo, bare } = withOrigin();
  repo.git("push", "-q", "origin", "main:refs/heads/remote-only");
  repo.git("fetch", "-q");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Branch", exact: true }).click();
    await expect(view.getByRole("option", { name: /^main/ })).toHaveAttribute("aria-disabled", "true");
    await view.getByRole("option", { name: /origin\/remote-only/ }).click();
    await expect.poll(() => repo.git("branch", "--show-current").trim()).toBe("remote-only");
    expect(repo.git("config", "branch.remote-only.remote").trim()).toBe("origin");
    expect(bare).toBeTruthy();
  } finally {
    await host.close();
  }
});

test("a checkout git refuses shows why, and the popup stays open", async ({ page }) => {
  const { repo } = withOrigin();
  repo.git("switch", "-q", "-c", "other");
  repo.write("a.txt", "other\n");
  repo.git("commit", "-q", "-am", "other change");
  repo.git("switch", "-q", "main");
  repo.write("a.txt", "dirty\n");
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Branch", exact: true }).click();
    await view.getByRole("option", { name: /^other/ }).click();
    const problem = view.locator(".syncbar").getByRole("alert");
    await expect(problem).toContainText(/GIT-/);
    await expect(view.locator(".syncbar").getByRole("listbox")).toBeVisible();
    expect(repo.git("branch", "--show-current").trim()).toBe("main");
    expect(repo.git("diff", "--name-only").trim()).toBe("a.txt");
  } finally {
    await host.close();
  }
});

test("Escape closes the popup and gives the focus back to the branch button", async ({ page }) => {
  const { repo } = withOrigin();
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("button", { name: "Branch", exact: true }).click();
    await expect(view.locator(".syncbar").getByRole("listbox")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(view.locator(".syncbar").getByRole("listbox")).toBeHidden();
    await expect(view.getByRole("button", { name: "Branch", exact: true })).toBeFocused();
  } finally {
    await host.close();
  }
});

test("a commit made in a terminal moves the counts when Croft reports the change, with no refresh", async ({
  page,
}) => {
  const { repo } = withOrigin();
  const { host, view } = await open(page, repo);
  try {
    await expect(view.getByRole("button", { name: "Branch", exact: true })).toContainText("main");
    await expect(view.getByLabel("Ahead and behind")).toHaveText("");
    repo.write("t.txt", "x\n");
    repo.git("add", "t.txt");
    repo.git("commit", "-q", "-m", "from a terminal");
    host.fsChanged([".git/refs/heads/main"]);
    await expect(view.getByLabel("Ahead and behind")).toHaveText("↑1");
  } finally {
    await host.close();
  }
});
