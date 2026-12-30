// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

test("absorb shows where each hunk would go, then puts it there", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "1\n2\n3\n4\n5\n6\n7\n8\n" });
  const write = (text: string) => writeFileSync(join(repo.dir, "a.txt"), text);
  repo.git("switch", "-q", "-c", "work");
  write("1\ntwo\n3\n4\n5\n6\n7\n8\n");
  repo.git("commit", "-qam", "change two");
  write("1\ntwo\n3\n4\n5\n6\nseven\n8\n");
  repo.git("commit", "-qam", "change seven");
  write("1\nTWO\n3\n4\n5\n6\nSEVEN\n8\n");
  repo.git("add", "a.txt");
  const host = await startShell(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=workbench]");
    await changes.getByRole("button", { name: "More actions" }).click();
    await changes.getByRole("button", { name: "Fixup and absorb" }).click();
    await changes.getByRole("button", { name: "Preview where each staged hunk would go" }).click();
    const preview = changes.getByRole("list", { name: "Absorb preview" });
    await expect(preview.getByRole("listitem")).toHaveCount(2);
    await expect(preview.getByRole("combobox", { name: "Commit for a.txt:2" })).toContainText("change two");
    await changes.getByRole("button", { name: "Absorb the changes as shown" }).click();
    await expect(changes.getByText("Absorbed.")).toBeVisible();
    expect(repo.git("log", "--format=%s", "main..HEAD").trim()).toBe("change seven\nchange two");
    expect(repo.git("show", "HEAD~1:a.txt")).toContain("TWO");
    expect(repo.git("status", "--porcelain")).toBe("");

    const after = repo.git("rev-parse", "HEAD");
    await changes.getByRole("button", { name: /^Undo/ }).click();
    await expect.poll(() => repo.git("rev-parse", "HEAD")).not.toBe(after);
    expect(repo.git("show", "HEAD~1:a.txt")).toContain("two");
    expect(repo.git("log", "--format=%s", "main..HEAD").trim()).toBe("change seven\nchange two");
  } finally {
    await host.close();
  }
});
