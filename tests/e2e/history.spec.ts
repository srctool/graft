// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { existsSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a deleted file comes back from a snapshot", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("draft.txt", "never committed\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.historyUrl);
  const view = page.frameLocator("iframe[title=history]");
  try {
    await view.getByRole("textbox", { name: "Snapshot name" }).fill("before the agent");
    await view.getByRole("button", { name: "Snapshot now" }).click();
    const snapshot = view.getByRole("button", { name: /^before the agent/ });
    await expect(snapshot).toBeVisible();

    const draft = join(repo.dir, "draft.txt");
    rmSync(draft);
    await snapshot.click();
    await expect(view.getByText("Deleted since")).toBeVisible();
    await view.getByRole("button", { name: "Restore draft.txt" }).click();
    await expect.poll(() => existsSync(draft) && readFileSync(draft, "utf8")).toBe("never committed\n");
    await expect(view.getByRole("status")).toContainText("Restored draft.txt.");
  } finally {
    await host.close();
  }
});

test("a Markdown file is read as a snapshot has it", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.write("notes.md", "# Then\n");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.historyUrl);
  const view = page.frameLocator("iframe[title=history]");
  try {
    await view.getByRole("textbox", { name: "Snapshot name" }).fill("first");
    await view.getByRole("button", { name: "Snapshot now" }).click();
    const snapshot = view.getByRole("button", { name: /^first/ });
    await expect(snapshot).toBeVisible();
    repo.write("notes.md", "# Now\n");
    await snapshot.click();
    await view.getByRole("button", { name: "Preview notes.md as it was" }).click();
    await expect(view.getByRole("heading", { name: "Then" })).toBeVisible();
    await view.getByRole("button", { name: "Close the preview" }).click();
    await expect(view.getByRole("heading", { name: "Then" })).toHaveCount(0);
  } finally {
    await host.close();
  }
});
