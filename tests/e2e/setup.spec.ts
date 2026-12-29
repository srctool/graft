// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { makePlainFolder, makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

const opened = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { asked: { method: string; params: { uri?: string } }[] }).asked.filter(
      (a) => a.method === "projects.open",
    ),
  );

test("Clone says why it failed, then clones and asks Croft to open the folder", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  const shell = await startShell(page, origin);
  const view = page.frameLocator("iframe[title=workbench]");
  const copy = `${origin.dir}-copy`;
  try {
    await expect(view.getByRole("option", { name: /initial/ })).toBeVisible();
    await shell.runCommand("srctool.graft.clone");
    const dialog = view.getByRole("dialog", { name: "Clone a repository" });
    await dialog.getByLabel("Repository address").fill(join(origin.dir, "missing"));
    await dialog.getByLabel("Folder", { exact: true }).fill(copy);
    await dialog.getByRole("button", { name: "Clone" }).click();
    await expect(dialog.getByRole("alert")).not.toBeEmpty();
    expect(existsSync(copy)).toBe(false);

    await dialog.getByLabel("Repository address").fill(origin.dir);
    await dialog.getByRole("button", { name: "Clone" }).click();
    await expect(dialog).toBeHidden();
    expect(existsSync(join(copy, "a.txt"))).toBe(true);
    const asked = await opened(page);
    expect(asked[0]?.params.uri).toMatch(/^file:\/\/\/.*-copy$/);
  } finally {
    rmSync(copy, { recursive: true, force: true });
    await shell.close();
  }
});

test("a folder that is not a repository offers to make one, and shows it", async ({ page }) => {
  const repo = makePlainFolder();
  writeFileSync(join(repo.home, ".gitconfig"), "[user]\n\tname = Graft Test\n\temail = test@example.invalid\n");
  const shell = await startShell(page, repo);
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    await expect(view.getByText("This folder isn't a Git repository.")).toBeVisible();
    await view.getByRole("button", { name: "New repository" }).click();
    const dialog = view.getByRole("dialog", { name: "New repository" });
    await dialog.getByLabel("Add a README").check();
    await dialog.getByRole("button", { name: "Create" }).click();
    await expect(dialog).toBeHidden();
    await expect(view.getByRole("option", { name: /Initial commit/ })).toBeVisible();
    expect(existsSync(join(repo.dir, "README.md"))).toBe(true);
  } finally {
    await shell.close();
  }
});

test("a clone can be stopped, and leaves no folder", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  const shell = await startShell(page, origin);
  const view = page.frameLocator("iframe[title=workbench]");
  const copy = `${origin.dir}-stopped`;
  // A server that takes the connection and never answers.
  const { createServer } = await import("node:net");
  const server = createServer(() => {});
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  try {
    await expect(view.getByRole("option", { name: /initial/ })).toBeVisible();
    await shell.runCommand("srctool.graft.clone");
    const dialog = view.getByRole("dialog", { name: "Clone a repository" });
    const { port } = server.address() as { port: number };
    await dialog.getByLabel("Repository address").fill(`git://127.0.0.1:${port}/x`);
    await dialog.getByLabel("Folder", { exact: true }).fill(copy);
    await dialog.getByRole("button", { name: "Clone" }).click();
    await expect.poll(() => existsSync(join(copy, ".git"))).toBe(true);
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog.getByRole("alert")).not.toBeEmpty();
    await expect.poll(() => existsSync(copy)).toBe(false);
  } finally {
    server.close();
    await shell.close();
  }
});

test("Clone lists your repositories and a pick fills the address", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  const shell = await startShell(page, origin, {}, (host) => {
    host.github.tokens.set("ghp_FakeTokenForTestsOnly", "octocat");
    host.github.vault.set("github-token", "ghp_FakeTokenForTestsOnly");
    host.github.routes.push({
      needle: "/user/repos",
      status: 200,
      headers: {},
      body: [
        {
          full_name: "octocat/hello",
          description: "A greeting",
          private: true,
          clone_url: "https://github.com/octocat/hello.git",
          ssh_url: "git@github.com:octocat/hello.git",
        },
      ],
    });
  });
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    await expect(view.getByRole("option", { name: /initial/ })).toBeVisible();
    await shell.runCommand("srctool.graft.clone");
    const dialog = view.getByRole("dialog", { name: "Clone a repository" });
    await dialog.getByRole("button", { name: "Choose from GitHub" }).click();
    await dialog.getByRole("button", { name: "octocat/hello" }).click();
    await expect(dialog.getByLabel("Repository address")).toHaveValue("https://github.com/octocat/hello.git");
    await expect(dialog.getByLabel("Folder", { exact: true })).toHaveValue(/\/hello$/);
  } finally {
    await shell.close();
  }
});

test("Clone says to sign in when no one is", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  const shell = await startShell(page, origin);
  const view = page.frameLocator("iframe[title=workbench]");
  try {
    await expect(view.getByRole("option", { name: /initial/ })).toBeVisible();
    await shell.runCommand("srctool.graft.clone");
    const dialog = view.getByRole("dialog", { name: "Clone a repository" });
    await dialog.getByRole("button", { name: "Choose from GitHub" }).click();
    await expect(dialog.locator(".setup-picker [role=status]")).toContainText(/sign/i);
  } finally {
    await shell.close();
  }
});
