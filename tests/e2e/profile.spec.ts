// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a profile is made, its rule is written after being shown, and the repository is pinned to it", async ({
  page,
}) => {
  const repo = makeRepo({ "f.txt": "one\n" });
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "Profiles", exact: true }).click();
    const dialog = changes.getByRole("dialog", { name: "Profiles" });
    await dialog.getByRole("button", { name: "New profile" }).click();
    await dialog.getByRole("textbox", { name: "Profile name" }).fill("Work");
    await dialog.getByRole("textbox", { name: "Name on commits" }).fill("Ada");
    await dialog.getByRole("textbox", { name: "Email on commits" }).fill("ada@acme.example");
    await dialog.getByRole("textbox", { name: "Rules" }).fill("github.com/acme/*");
    await dialog.getByRole("button", { name: "Save the profile" }).click();
    await expect(dialog.getByRole("group", { name: "Git config" })).toContainText("+ [includeIf");

    await dialog.getByRole("button", { name: "Write the change to ~/.gitconfig" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Written.");
    await expect(dialog.getByRole("group", { name: "Git config" })).toBeEmpty();

    await dialog.getByRole("button", { name: "Use Work here" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Pinned.");
    expect(repo.git("config", "--includes", "--get", "user.email").trim()).toBe("ada@acme.example");
  } finally {
    await host.close();
  }
});
