// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("each command opens its list on the project on screen", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  await expect(page.frameLocator("iframe[title=changes]").getByRole("button", { name: "Refresh" })).toBeVisible();
  const run = (id: string) =>
    page.evaluate((command) => {
      const frame = document.getElementById("changes") as HTMLIFrameElement;
      frame.contentWindow?.postMessage({ jsonrpc: "2.0", method: "commands.execute", params: { id: command } }, "*");
    }, id);
  for (const id of ["srctool.graft.pulls", "srctool.graft.issues", "srctool.graft.signIn", "srctool.graft.other"]) {
    await run(id);
  }
  const opened = () =>
    page.evaluate(() => (window as unknown as { opened: { uri: string }[] }).opened.map((o) => o.uri));
  await expect.poll(opened).toEqual(["pulls", "issues", "pulls"].map((list) => `croft://local/p/?${list}=open`));
  await host.close();
});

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
