// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

for (const list of ["pulls", "issues"] as const) {
  test(`the ${list} view takes its own list and no other`, async ({ page }) => {
    const repo = makeRepo({ "a.txt": "a\n" });
    const host = await startHost(repo);
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    const handled = () =>
      page.evaluate(() => (window as unknown as { handled?: { handled: boolean } }).handled?.handled);
    const base = list === "pulls" ? host.pullsUrl : host.issuesUrl;
    for (const [asked, want] of [
      [list, true],
      [list === "pulls" ? "issues" : "pulls", false],
    ] as const) {
      await page.goto(`${base}?uri=${encodeURIComponent(`croft://local/p/?${asked}=open`)}`);
      await expect.poll(handled).toBe(want);
    }
    await host.close();
  });
}
