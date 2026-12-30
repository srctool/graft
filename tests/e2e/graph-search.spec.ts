// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("search steps through matches, and the filters and solo narrow the history", async ({ page }) => {
  const repo = makeRepo({ "f.txt": "one\n" });
  repo.git("checkout", "-q", "-b", "side");
  repo.write("side.txt", "s\n");
  repo.git("add", "side.txt");
  repo.git("commit", "-q", "-m", "needle on the side");
  repo.git("checkout", "-q", "main");
  repo.write("f.txt", "two\n");
  repo.git("commit", "-q", "-am", "needle on main");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.graphUrl);
  try {
    const view = page.frameLocator("iframe[title=graph]");
    const rows = view.getByRole("listbox", { name: "Commits" }).getByRole("option");
    await expect(rows).toHaveCount(3);

    const search = view.getByRole("searchbox", { name: "Search commits" });
    await search.fill("needle");
    await search.press("Enter");
    await expect(view.locator(".found")).toHaveText("1 of 2");
    await search.press("Enter");
    await expect(view.locator(".found")).toHaveText("2 of 2");

    await view.getByRole("button", { name: "Filter", exact: true }).click();

    await view.getByRole("combobox", { name: "Branches shown" }).selectOption("current");
    await expect(rows).toHaveCount(2);
    await expect(view.locator(".found")).toHaveText("1 of 1");

    await view.getByRole("combobox", { name: "Branches shown" }).selectOption("all");
    await view.getByRole("button", { name: "Solo or hide branches" }).click();
    await view.getByRole("button", { name: "Hide side" }).click();
    await expect(rows).toHaveCount(2);
    await view.getByRole("button", { name: "Show every branch" }).click();
    await view.getByRole("button", { name: "Solo side" }).click();
    await expect(rows).toHaveCount(2);
    await expect(rows.first()).toHaveAttribute("aria-label", /needle on the side/);
  } finally {
    await host.close();
  }
});
