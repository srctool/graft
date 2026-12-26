// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a commit inside a submodule, then its pointer staged in the parent", async ({ page }) => {
  const lib = makeRepo({ "l.txt": "1\n" });
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.dir, "lib");
  repo.git("commit", "-qm", "add lib");
  repo.git("-C", "lib", "config", "user.name", "T");
  repo.git("-C", "lib", "config", "user.email", "t@example.invalid");
  repo.write("lib/l.txt", "2\n");
  repo.git("-C", "lib", "add", "l.txt");
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "Commit in lib" }).click();
    const dialog = changes.getByRole("dialog", { name: "Commit in lib" });
    await dialog.getByRole("textbox", { name: "Commit message" }).fill("two");
    await dialog.getByRole("checkbox").check();
    await dialog.getByRole("button", { name: "Commit", exact: true }).click();
    await expect(dialog).toBeHidden();
    await expect.poll(() => repo.git("diff", "--cached", "--name-only")).toContain("lib");
    expect(repo.git("-C", "lib", "log", "-1", "--format=%s")).toContain("two");
    expect(repo.git("log", "-1", "--format=%s")).toContain("add lib");
  } finally {
    await host.close();
  }
});
