// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a reset branch goes back from the reflog, and a deleted branch is found again", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("switch", "-q", "-c", "side");
  repo.write("side.txt", "s\n");
  repo.git("add", "side.txt");
  repo.git("commit", "-q", "-m", "work nobody merged");
  repo.git("switch", "-q", "main");
  repo.write("a.txt", "two\n");
  repo.git("commit", "-q", "-am", "second");
  repo.git("reset", "-q", "--hard", "HEAD~1");
  repo.git("reflog", "expire", "--expire=now", "refs/heads/side");
  repo.git("branch", "-q", "-D", "side");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.reflogUrl);
  const view = page.frameLocator("iframe[title=reflog]");
  try {
    await view.getByRole("combobox", { name: "Ref" }).selectOption("refs/heads/main");
    const moves = view.getByRole("list", { name: "Moves" });
    // The newest "commit: second" is the state before the reset.
    await moves.getByRole("button", { name: /^commit: second/ }).click();
    await view.getByRole("button", { name: "Restore main to here" }).click();
    await view.getByRole("button", { name: "Restore main", exact: true }).click();
    await expect(view.getByRole("status")).toContainText("Put main back");
    await expect.poll(() => repo.git("log", "-1", "--format=%s", "main").trim()).toBe("second");

    // HEAD's reflog still knows the side branch's commit; without it nothing does.
    repo.git("reflog", "expire", "--expire-unreachable=now", "--all");
    await view.getByRole("button", { name: "Find lost commits" }).click();
    const lost = view.getByRole("region", { name: "Lost commits" });
    await lost.getByRole("button", { name: /^work nobody merged/ }).click();
    await view.getByRole("button", { name: "Create branch here" }).click();
    await view.getByRole("textbox", { name: "Branch name" }).fill("rescued");
    await view.getByRole("button", { name: "Create", exact: true }).click();
    await expect
      .poll(() => repo.git("branch", "--list", "rescued", "--format=%(contents:subject)").trim())
      .toBe("work nobody merged");
  } finally {
    await host.close();
  }
});
