// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i + 1}`);
const text = (rows: string[]) => `${rows.join("\n")}\n`;

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return host;
}

/** Opens `name` in the diff view from the changes view, with the keyboard. */
async function openDiff(page: Page, name: RegExp) {
  const changes = page.frameLocator("iframe[title=changes]");
  const diff = page.frameLocator("iframe[title=diff]");
  const row = changes.getByRole("option", { name });
  await row.click();
  await page.keyboard.press("Enter");
  await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
  return { changes, diff };
}

const cachedPatch = (repo: Repo) => repo.git("diff", "--cached", "-U0");
const added = (patch: string) => patch.split("\n").filter((l) => l.startsWith("+") && !l.startsWith("+++"));
const removed = (patch: string) => patch.split("\n").filter((l) => l.startsWith("-") && !l.startsWith("---"));

test("Enter in the changes view opens the file's diff, in both layouts", async ({ page }) => {
  const original = lines(30);
  const repo = makeRepo({ "f.txt": text(original) });
  const edited = [...original];
  edited[1] = "line 2 CHANGED";
  edited[27] = "line 28 CHANGED";
  repo.write("f.txt", text(edited));
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^f\.txt, Modified/);
    await expect(diff.getByText("f.txt", { exact: true })).toBeVisible();
    await expect(diff.getByText("Unstaged changes")).toBeVisible();

    // Unified: two hunks, the removed line above the added one.
    const options = diff.getByRole("option");
    await expect(diff.getByRole("option", { name: /^Hunk 1/ })).toBeVisible();
    await expect(diff.getByRole("option", { name: /^Hunk 2/ })).toBeVisible();
    await expect(diff.getByRole("option", { name: "Removed line 2: line 2" })).toBeVisible();
    await expect(diff.getByRole("option", { name: "Added line 2: line 2 CHANGED" })).toBeVisible();
    const unifiedCount = await options.count();

    // Side by side: the removed and the added line share one row, so there are fewer rows.
    await diff.getByRole("button", { name: "Side by side view" }).click();
    await expect(
      diff.getByRole("option", { name: "Removed line 2: line 2; Added line 2: line 2 CHANGED" }),
    ).toBeVisible();
    expect(await options.count()).toBeLessThan(unifiedCount);

    // Mod+Alt+D flips the layout back.
    await diff.getByRole("listbox").focus();
    await page.keyboard.press(`${process.platform === "darwin" ? "Meta" : "Control"}+Alt+d`);
    await expect(diff.getByRole("button", { name: "Unified view" })).toHaveAttribute("aria-pressed", "true");
    await expect(diff.getByRole("option", { name: "Removed line 2: line 2" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("Enter on a hunk stages just that hunk, and F7 gets there", async ({ page }) => {
  const original = lines(30);
  const repo = makeRepo({ "f.txt": text(original) });
  const edited = [...original];
  edited[1] = "line 2 CHANGED";
  edited[27] = "line 28 CHANGED";
  repo.write("f.txt", text(edited));
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^f\.txt, Modified/);
    // A click gives the frame the keyboard; it puts the cursor on the first hunk, and F7 goes to the second.
    await diff.getByRole("option", { name: /^Hunk 1/ }).click();
    await page.keyboard.press("F7");
    await expect(diff.getByRole("option", { name: /^Hunk 2/ })).toHaveClass(/active/);
    await page.keyboard.press("Enter");

    await expect.poll(() => added(cachedPatch(repo))).toEqual(["+line 28 CHANGED"]);
    expect(removed(cachedPatch(repo))).toEqual(["-line 28"]);
    // The first hunk is still unstaged, and the view shows only it now.
    await expect(diff.getByRole("option", { name: /^Hunk/ })).toHaveCount(1);
    await expect(diff.getByRole("option", { name: "Added line 2: line 2 CHANGED" })).toBeVisible();
    await expect(diff.getByRole("status")).toContainText("Staged hunk 2");
  } finally {
    await host.close();
  }
});

test("Space picks single lines and Enter stages only those", async ({ page }) => {
  const repo = makeRepo({ "f.txt": text(lines(10)) });
  repo.write("f.txt", text([...lines(5), "extra A", "extra B", "extra C", ...lines(10).slice(5)]));
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^f\.txt, Modified/);
    // Rows: the header, then context lines 2-5, then the three added lines. A click picks a line and gives the frame the keys.
    await diff.getByRole("option", { name: "Added line 6: extra A" }).click();
    await diff.getByRole("option", { name: "Added line 8: extra C" }).click();
    await expect(diff.getByRole("option", { name: "Added line 6: extra A" })).toHaveAttribute("aria-selected", "true");
    await expect(diff.getByRole("option", { name: "Added line 7: extra B" })).toHaveAttribute("aria-selected", "false");
    await expect(diff.getByRole("button", { name: "Stage 2 lines" })).toBeVisible();

    await page.keyboard.press("Enter");
    await expect.poll(() => added(cachedPatch(repo))).toEqual(["+extra A", "+extra C"]);
    // The line that was not picked is still in the working tree and in the view.
    await expect(diff.getByRole("option", { name: "Added line 7: extra B" })).toBeVisible();
    expect(repo.git("diff", "--name-only").trim()).toBe("f.txt");
  } finally {
    await host.close();
  }
});

test("a staged file opens on the staged side, and Enter unstages the hunk", async ({ page }) => {
  const repo = makeRepo({ "f.txt": text(lines(5)) });
  repo.write("f.txt", text([...lines(5), "tail"]));
  repo.git("add", "f.txt");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^f\.txt, Modified/);
    await expect(diff.getByText("Staged changes", { exact: true })).toBeVisible();
    await expect(diff.getByRole("button", { name: "Unstage hunk" })).toBeVisible();
    await diff.getByRole("option", { name: /^Hunk 1/ }).click();
    await page.keyboard.press("Enter");
    await expect.poll(() => repo.git("diff", "--cached", "--name-only").trim()).toBe("");
    await expect(diff.getByText("No differences on this side of the file.")).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a missing newline at the end of the file is shown", async ({ page }) => {
  const repo = makeRepo({ "n.txt": "one\ntwo\n" });
  repo.write("n.txt", "one\ntwo\nthree");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^n\.txt, Modified/);
    await expect(diff.getByText("No newline at end of file")).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a binary file says there is no text diff", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "x\n" });
  repo.write("img.bin", "\u0000\u0001\u0002binary\u0000");
  repo.git("add", "img.bin");
  repo.git("commit", "-q", "-m", "add binary");
  repo.write("img.bin", "\u0000\u0001\u0003changed\u0000");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^img\.bin, Modified/);
    await expect(diff.getByText("This is a binary file, so there is no text diff to show.")).toBeVisible();
  } finally {
    await host.close();
  }
});

test("the diff view offers no discard", async ({ page }) => {
  const repo = makeRepo({ "f.txt": "a\n" });
  repo.write("f.txt", "b\n");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^f\.txt/);
    await expect(diff.getByRole("button", { name: /discard|revert|reset/i })).toHaveCount(0);
    expect(host.calls.some((m) => /discard/.test(m))).toBe(false);
  } finally {
    await host.close();
  }
});

test("a file git doesn't track yet says so, and Stage file shows it on the staged side", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "x\n" });
  repo.write("new.txt", "first\nsecond\n");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^new\.txt, Untracked/);
    await expect(diff.getByText(/Git doesn't track this file yet/)).toBeVisible();
    await diff.getByRole("button", { name: "Stage file" }).click();
    await expect.poll(() => repo.git("diff", "--cached", "--name-only").trim()).toBe("new.txt");
    await expect(diff.getByText("Staged changes", { exact: true })).toBeVisible();
    await expect(diff.getByRole("option", { name: "Added line 1: first" })).toBeVisible();
  } finally {
    await host.close();
  }
});
