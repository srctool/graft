// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("pointing at a row's names lists all of them", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  for (const name of ["release-candidate-one", "release-candidate-two"]) repo.git("branch", name);
  repo.git("tag", "v1.0.0");
  const host = await startShell(page, repo);
  try {
    const view = page.frameLocator("iframe[title=workbench]");
    const row = view.getByRole("option", { name: /^initial,/ });
    const list = view.locator(".ref-list");
    // Forced: the list comes up under the pointer, which the usual hit check reads as something in the way.
    await row.hover({ position: { x: 30, y: 12 }, force: true });
    await expect(list).toBeVisible();
    for (const name of ["main", "release-candidate-one", "release-candidate-two", "◆ v1.0.0"]) {
      await expect(list.getByText(name, { exact: true })).toBeVisible();
    }
    await list.click();
    await expect(row).toHaveAttribute("aria-selected", "true");
    // Away from the names it goes.
    await view.getByRole("searchbox").hover();
    await expect(list).toBeHidden();
  } finally {
    await host.close();
  }
});
