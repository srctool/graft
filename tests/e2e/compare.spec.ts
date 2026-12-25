// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("two branches show what differs, one file's changes, and the conflict a merge would have", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("switch", "-q", "-c", "feature");
  repo.write("a.txt", "feature\n");
  repo.git("commit", "-q", "-am", "feature edits a");
  repo.git("switch", "-q", "main");
  repo.write("a.txt", "main\n");
  repo.git("commit", "-q", "-am", "main edits a");
  repo.git("switch", "-q", "feature");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.compareUrl);
  const view = page.frameLocator("iframe[title=compare]");
  try {
    await expect(
      view.getByRole("textbox", { name: "Base" }).or(view.getByRole("combobox", { name: "Base" })),
    ).toHaveValue("main");
    const about = view.locator(".about");
    await expect(about).toContainText("feature is 1 ahead and 1 behind main.");
    await expect(about).toContainText("Would conflict in a.txt.");
    await view.getByRole("button", { name: /^a\.txt/ }).click();
    await expect(view.getByRole("group", { name: "Changes in a.txt" })).toContainText("feature");
    await view.getByRole("tab", { name: "1 only in feature" }).click();
    await expect(view.getByRole("list", { name: "Commits" })).toContainText("feature edits a");
    await view.getByRole("button", { name: "Swap the sides" }).click();
    await expect(about).toContainText("main is 1 ahead and 1 behind feature.");
  } finally {
    await host.close();
  }
});

test("a Markdown file that differs can be read rendered, with what changed marked", async ({ page }) => {
  const repo = makeRepo({ "README.md": "# Title\n\nOld words.\n" });
  repo.git("switch", "-q", "-c", "feature");
  repo.write("README.md", "# Title\n\nNew words.\n\nAnother part.\n");
  repo.git("commit", "-q", "-am", "rewrite");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.compareUrl);
  const view = page.frameLocator("iframe[title=compare]");
  try {
    await view.getByRole("button", { name: /^README\.md/ }).click();
    await view.getByRole("button", { name: "Show the file rendered" }).click();
    await expect(view.getByRole("heading", { name: "Title" })).toBeVisible();
    await expect(view.getByText("Another part.")).toBeVisible();
    await view.getByRole("button", { name: "Mark what changed in the rendered file" }).click();
    await expect(view.locator(".md-added").first()).toBeVisible();
    await view.getByRole("button", { name: "Show the changes as a diff" }).click();
    await expect(view.getByRole("group", { name: "Changes in README.md" })).toBeVisible();
  } finally {
    await host.close();
  }
});
