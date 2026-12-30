// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("an untracked file is ignored by extension, and a clean deletes what was ticked", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("run.log", "log\n");
  repo.write("draft.txt", "draft\n");
  repo.write("keep.txt", "keep\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  const view = page.frameLocator("iframe[title=changes]");
  try {
    await view.getByRole("option", { name: /^run\.log, Untracked/ }).click();
    await view.getByRole("listbox", { name: "Changed files" }).press("i");
    const ignore = view.getByRole("dialog", { name: "Ignore" });
    await ignore.getByRole("combobox", { name: "What to ignore" }).selectOption({ label: "All with this extension" });
    await expect(ignore.getByRole("status")).toHaveText("Matches run.log.");
    await ignore.getByRole("button", { name: "Add the pattern" }).click();
    await expect.poll(() => existsSync(join(repo.dir, ".gitignore"))).toBe(true);
    expect(readFileSync(join(repo.dir, ".gitignore"), "utf8")).toBe("*.log\n");
    await expect(view.getByRole("option", { name: /^run\.log/ })).toHaveCount(0);

    await view.getByRole("button", { name: "More actions" }).click();

    await view.getByRole("button", { name: "Delete untracked files" }).click();
    const clean = view.getByRole("dialog", { name: "Clean" });
    await clean.getByRole("checkbox", { name: "draft.txt" }).check();
    await clean.getByRole("button", { name: "Delete the ticked files" }).click();
    await expect.poll(() => existsSync(join(repo.dir, "draft.txt"))).toBe(false);
    expect(existsSync(join(repo.dir, "keep.txt"))).toBe(true);
    expect(existsSync(join(repo.dir, "run.log"))).toBe(true);
  } finally {
    await host.close();
  }
});

test("the ignore file is edited, saying what a line matches and when a negation cannot work", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("run.log", "log\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  const view = page.frameLocator("iframe[title=changes]");
  try {
    await view.getByRole("button", { name: "More actions" }).click();
    await view.getByRole("button", { name: "Edit the ignore files" }).click();
    const editor = view.getByRole("dialog", { name: "Ignore files" });
    const patterns = editor.getByRole("textbox", { name: "Patterns" });
    await expect(patterns).toBeEnabled();
    await patterns.pressSequentially("*.log");
    await expect(editor.getByRole("status")).toHaveText("Matches run.log.");
    await patterns.pressSequentially("\nbuild/\n!build/keep.txt");
    await expect(editor.getByRole("status")).toContainText("This cannot work");
    await editor.getByRole("combobox", { name: "Template" }).selectOption("Rust");
    await expect(editor.getByRole("status")).toHaveText("Added Rust. Save to keep it.");
    await editor.getByRole("button", { name: "Save the ignore file" }).click();
    await expect.poll(() => existsSync(join(repo.dir, ".gitignore"))).toBe(true);
    const saved = readFileSync(join(repo.dir, ".gitignore"), "utf8");
    expect(saved.startsWith("*.log\nbuild/\n!build/keep.txt\n\n")).toBe(true);
    expect(saved).toContain("\ntarget\n");
    await expect(view.getByRole("option", { name: /^run\.log/ })).toHaveCount(0);
  } finally {
    await host.close();
  }
});
