// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

test("a key is made in the sandbox home and its public half is shown", async ({ page }) => {
  const repo = makeRepo({ "f.txt": "one\n" });
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "SSH keys", exact: true }).click();
    const dialog = changes.getByRole("dialog", { name: "SSH keys" });
    await expect(dialog.getByText("No keys in ~/.ssh yet.")).toBeVisible();
    await dialog.getByRole("button", { name: "New key" }).click();
    await dialog.getByRole("textbox", { name: "Key name" }).fill("work");
    await dialog.getByRole("textbox", { name: "Comment (your email)" }).fill("ada@acme.example");
    await dialog.getByLabel("Passphrase (recommended)").fill("correct horse");
    await dialog.getByLabel("Passphrase again").fill("correct horse");
    await dialog.getByRole("button", { name: "Create the key" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Created.");
    await dialog.getByRole("button", { name: "Show the public key of graft_work_ed25519" }).click();
    await expect(dialog.getByRole("textbox", { name: "Public key" })).toHaveValue(/^ssh-ed25519 .* ada@acme\.example$/);
  } finally {
    await host.close();
  }
});
