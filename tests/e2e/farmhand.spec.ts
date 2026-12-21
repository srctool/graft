// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

declare global {
  interface Window {
    openUri(uri: string): void;
  }
}

const P = "croft://local/p/";

test("Farmhand's Outputs open a file's diff, and a file git doesn't know yet says to stage it", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\ntwo\n" });
  repo.write("a.txt", "one\ntwo CHANGED\n");
  repo.write("new.txt", "brand new\n");
  const host = await startHost(repo);
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const changes = page.frameLocator("iframe[title=changes]");
    await expect(changes.getByRole("option", { name: /^a\.txt/ })).toBeVisible();

    // Farmhand knows a path and nothing more: no side, no untracked flag.
    await page.evaluate((uri) => window.openUri(uri), `${P}a.txt`);
    const diff = page.frameLocator("iframe[title=diff]");
    await expect(diff.getByRole("option", { name: "Added line 2: two CHANGED" })).toBeVisible();

    await page.evaluate((uri) => window.openUri(uri), `${P}new.txt`);
    await expect(diff.getByText("Git doesn't track this file yet", { exact: false })).toBeVisible();
    await expect(diff.getByRole("button", { name: "Stage file" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("Review in Graft narrows the changes to the chat's files, opens the first diff, and Show all brings the rest back", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n", "b.txt": "b\n", "c.txt": "c\n" });
  repo.write("a.txt", "a2\n");
  repo.write("b.txt", "b2\n");
  repo.write("c.txt", "c2\n");
  const host = await startHost(repo);
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.url);
    const changes = page.frameLocator("iframe[title=changes]");
    await expect(changes.getByRole("option")).toHaveCount(3);

    // Two of the three, and one the chat touched that has no changes now.
    await page.evaluate((uri) => window.openUri(uri), `${P}?review=c.txt&review=a.txt&review=gone.txt`);
    await expect(changes.getByRole("option")).toHaveCount(2);
    await expect(changes.getByText("Reviewing 3 files from a chat: 2 still have changes.")).toBeVisible();
    await expect(changes.getByRole("option", { name: /^b\.txt/ })).toHaveCount(0);
    // The first of them opens in the diff view.
    const diff = page.frameLocator("iframe[title=diff]");
    await expect(diff.getByRole("option", { name: "Added line 1: a2" })).toBeVisible();

    await changes.getByRole("button", { name: "Show all changes" }).click();
    await expect(changes.getByRole("option")).toHaveCount(3);
    await expect(changes.getByText(/Reviewing/)).toHaveCount(0);
  } finally {
    await host.close();
  }
});
