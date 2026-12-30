// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("a history column is resized by dragging and by the keyboard, and a double click puts it back", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  await page.setViewportSize({ width: 1400, height: 700 });
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    await expect(view.getByRole("option", { name: /^initial,/ })).toBeVisible();
    const head = view.locator(".history-head .col-refs");
    const handle = view.getByRole("separator", { name: "Branch / tag column width" });
    const width = async () => Math.round((await head.boundingBox())?.width ?? 0);
    const before = await width();

    const box = await handle.boundingBox();
    if (!box) throw new Error("no handle");
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 60, box.y + box.height / 2, { steps: 4 });
    await page.mouse.up();
    await expect.poll(width).toBe(before + 60);

    await handle.press("ArrowLeft");
    await expect.poll(width).toBe(before + 50);
    await handle.dblclick();
    await expect.poll(width).toBe(before);
  } finally {
    await host.close();
  }
});
