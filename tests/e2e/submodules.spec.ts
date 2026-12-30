// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a moved submodule is seen and its pointer staged", async ({ page }) => {
  const lib = makeRepo({ "l.txt": "1\n" });
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.dir, "lib");
  repo.git("commit", "-qm", "add lib");
  repo.write("lib/l.txt", "2\n");
  repo.git("-C", "lib", "-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-qam", "two");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "Submodules", exact: true }).click();
    const dialog = changes.getByRole("dialog", { name: "Submodules" });
    await expect(dialog.getByText("lib: moved: 1 ahead of recorded")).toBeVisible();
    await dialog.getByRole("button", { name: "Stage pointer lib" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Pointer staged.");
    expect(repo.git("diff", "--cached", "--name-only")).toContain("lib");
  } finally {
    await host.close();
  }
});
