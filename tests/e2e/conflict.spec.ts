// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return host;
}

/** `main` and `topic` changed both files, and the merge stopped. */
function conflicted(): Repo {
  const repo = makeRepo({ "a.txt": "base\n", "b.txt": "base\n" });
  const commit = (content: string) => {
    repo.write("a.txt", `${content}\n`);
    repo.write("b.txt", `${content}\n`);
    repo.git("commit", "-qam", content);
  };
  repo.git("switch", "-qc", "topic");
  commit("theirs");
  repo.git("switch", "-q", "-");
  commit("ours");
  try {
    repo.git("merge", "topic");
  } catch {
    // It stops on the conflicts.
  }
  return repo;
}

test("a conflict is resolved in the merge editor and another with one side", async ({ page }) => {
  const repo = conflicted();
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    const diff = page.frameLocator("iframe[title=diff]");
    await changes.getByRole("option", { name: /^a\.txt, Conflict/ }).click();
    await page.keyboard.press("Enter");

    await expect(diff.getByRole("region", { name: "Ours" })).toContainText("ours");
    await expect(diff.getByRole("region", { name: "Base" })).toContainText("base");
    await diff.getByRole("button", { name: "Use both for the next conflict" }).click();
    await expect(diff.getByRole("textbox", { name: "Result" })).toHaveValue("ours\ntheirs\n");
    await diff.getByRole("button", { name: "Mark resolved (Mod+Enter)" }).click();
    await expect(diff.getByRole("status")).toHaveText("Resolved and staged.");

    // The list is drawn again when the resolved file moves to Staged; a row hovered before that loses its buttons.
    await expect(changes.getByRole("group", { name: "Staged 1", exact: true })).toBeVisible();
    await changes.getByRole("option", { name: /^b\.txt, Conflict/ }).hover();
    await changes.getByRole("button", { name: "Resolve with theirs: b.txt" }).click();
    await expect.poll(() => repo.git("ls-files", "-u")).toBe("");
    expect(repo.git("show", ":a.txt")).toBe("ours\ntheirs\n");
    expect(repo.git("show", ":b.txt")).toBe("theirs\n");
  } finally {
    await host.close();
  }
});
