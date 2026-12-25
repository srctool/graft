// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, startHost } from "./host.ts";

const MOD = process.platform === "darwin" ? "Meta" : "Control";

const OLD = "# Plan\n\nOld paragraph.\n";
const NEW = [
  "# Plan",
  "",
  "A **new** paragraph with [a link](https://example.com/page) and [a bad one](javascript:alert(1)).",
  "",
  "- [x] done",
  "- [ ] open",
  "",
  "| a | b |",
  "|---|---|",
  "| 1 | 2 |",
  "",
  "<script>window.hacked = true</script>",
  "",
].join("\n");

async function open(page: Page, repo: Repo) {
  const host = await startHost(repo);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return host;
}

async function openDiff(page: Page, name: RegExp) {
  const changes = page.frameLocator("iframe[title=changes]");
  const diff = page.frameLocator("iframe[title=diff]");
  await changes.getByRole("option", { name }).click();
  await page.keyboard.press("Enter");
  await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
  return { changes, diff };
}

test("a Markdown change opens as a diff and switches to the file rendered, and back", async ({ page }) => {
  const repo = makeRepo({ "docs/PLAN.md": OLD, "f.txt": "a\n" });
  repo.write("docs/PLAN.md", NEW);
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^docs\/PLAN\.md, Modified|^PLAN\.md, Modified/);
    // Diff is the default: the lines, no rendering.
    const diffButton = diff.getByRole("button", { name: "Show the changes as a diff" });
    const previewButton = diff.getByRole("button", { name: "Show the file rendered" });
    await expect(diffButton).toHaveAttribute("aria-pressed", "true");
    await expect(diff.getByRole("option", { name: /Added line 1/ }).first()).toBeVisible();

    await previewButton.click();
    const page_ = diff.getByRole("document", { name: "Rendered file" });
    await expect(page_.getByRole("heading", { name: "Plan", level: 1 })).toBeVisible();
    await expect(page_.locator("strong", { hasText: "new" })).toBeVisible();
    await expect(page_.getByRole("table")).toBeVisible();
    await expect(page_.getByRole("checkbox", { name: "Done", exact: true })).toBeChecked();
    await expect(page_.getByRole("checkbox", { name: "Not done" })).not.toBeChecked();
    await expect(previewButton).toHaveAttribute("aria-pressed", "true");
    // The diff's own controls and list are away while the file is rendered.
    await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeHidden();
    await expect(diff.getByRole("button", { name: "Side by side view" })).toBeHidden();

    // Raw HTML is text, a script link is only its text, a web link is a link.
    await expect(page_.getByText("<script>window.hacked = true</script>")).toBeVisible();
    await expect(page_.locator("script")).toHaveCount(0);
    await expect(page_.getByRole("link", { name: "a bad one" })).toHaveCount(0);
    await expect(page_.getByText("a bad one")).toBeVisible();
    await expect(page_.getByRole("link", { name: "a link" })).toHaveAttribute("href", "https://example.com/page");

    // Mod+Alt+M goes on to Changes, then the diff, then the preview again.
    const changesButton = diff.getByRole("button", { name: "Mark what changed in the rendered file" });
    await page.keyboard.press(`${MOD}+Alt+m`);
    await expect(changesButton).toHaveAttribute("aria-pressed", "true");
    const removed = page_.locator("details.md-removed");
    await expect(removed).toContainText("Old paragraph.");
    await expect(removed.getByText("Old paragraph.")).toBeHidden();
    await removed.locator("summary").click();
    await expect(removed.getByText("Old paragraph.")).toBeVisible();
    await expect(page_.locator(".md-added").getByRole("table")).toBeVisible();
    await page.keyboard.press(`${MOD}+Alt+m`);
    await expect(diffButton).toHaveAttribute("aria-pressed", "true");
    await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
    await page.keyboard.press(`${MOD}+Alt+m`);
    await expect(page_.getByRole("heading", { name: "Plan" })).toBeVisible();
    await expect(page_.locator(".md-added")).toHaveCount(0);
  } finally {
    await host.close();
  }
});

test("a web link asks before anything opens, and Cancel leaves it unopened", async ({ page }) => {
  const repo = makeRepo({ "README.md": OLD });
  repo.write("README.md", NEW);
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^README\.md, Modified/);
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    await diff.getByRole("link", { name: "a link" }).click();
    await expect(diff.getByText("Open https://example.com/page in your browser?")).toBeVisible();
    await diff.getByRole("button", { name: "Cancel" }).click();
    await expect(diff.getByText(/in your browser\?/)).toHaveCount(0);
    expect(host.hostCalls.filter((c) => c === "openers.open")).toHaveLength(0);
  } finally {
    await host.close();
  }
});

test("the choice is kept for the repository: the next Markdown file opens rendered, a text file as a diff", async ({
  page,
}) => {
  const repo = makeRepo({ "A.md": "# A\n", "B.md": "# B\n", "t.txt": "x\n" });
  repo.write("A.md", "# A changed\n");
  repo.write("B.md", "# B changed\n");
  repo.write("t.txt", "y\n");
  const host = await open(page, repo);
  try {
    const { changes, diff } = await openDiff(page, /^A\.md, Modified/);
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    await expect(diff.getByRole("heading", { name: "A changed" })).toBeVisible();

    await changes.getByRole("option", { name: /^B\.md, Modified/ }).click();
    await page.keyboard.press("Enter");
    await expect(diff.getByRole("heading", { name: "B changed" })).toBeVisible();

    // A file that is not Markdown has no switch at all.
    await changes.getByRole("option", { name: /^t\.txt, Modified/ }).click();
    await page.keyboard.press("Enter");
    await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
    await expect(diff.getByRole("group", { name: "Show as" })).toBeHidden();
  } finally {
    await host.close();
  }
});

test("the staged side previews the staged text, not the file on disk", async ({ page }) => {
  const repo = makeRepo({ "README.md": "# one\n" });
  repo.write("README.md", "# staged\n");
  repo.git("add", "README.md");
  repo.write("README.md", "# on disk\n");
  const host = await open(page, repo);
  try {
    const changes = page.frameLocator("iframe[title=changes]");
    const diff = page.frameLocator("iframe[title=diff]");
    await changes.locator('[data-section="staged"]').getByRole("option").click();
    await page.keyboard.press("Enter");
    await expect(diff.getByText("Staged changes", { exact: true })).toBeVisible();
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    await expect(diff.getByRole("heading", { name: "staged" })).toBeVisible();
    await expect(diff.getByRole("heading", { name: "on disk" })).toHaveCount(0);
  } finally {
    await host.close();
  }
});

test("a commit's change previews the file as that commit has it, and a deleted file its last version", async ({
  page,
}) => {
  const repo = makeRepo({ "README.md": "# first\n", "gone.md": "# last words\n" });
  repo.write("README.md", "# second\n");
  repo.git("add", "README.md");
  repo.git("rm", "-q", "gone.md");
  repo.git("commit", "-q", "-m", "second");
  const second = repo.git("rev-parse", "HEAD").trim();
  repo.write("README.md", "# third\n");
  repo.git("add", "README.md");
  repo.git("commit", "-q", "-m", "third");
  const host = await open(page, repo);
  try {
    const diff = page.frameLocator("iframe[title=diff]");
    await page.evaluate(
      (uri) => (window as unknown as { openUri(u: string): void }).openUri(uri),
      `croft://local/p/README.md?side=${second}`,
    );
    await expect(diff.getByText(`Commit ${second.slice(0, 7)}`)).toBeVisible();
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    await expect(diff.getByRole("heading", { name: "second" })).toBeVisible();

    await page.evaluate(
      (uri) => (window as unknown as { openUri(u: string): void }).openUri(uri),
      `croft://local/p/gone.md?side=${second}`,
    );
    await expect(diff.getByRole("heading", { name: "last words" })).toBeVisible();
    await expect(diff.getByText(/deleted in this change/)).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a file that is not text says why and the diff is one click away", async ({ page }) => {
  const repo = makeRepo({ "README.md": "# ok\n" });
  repo.write("README.md", "caf\u00e9 \u00ff\n");
  // Not UTF-8 on disk: Latin-1 bytes.
  const { writeFileSync } = await import("node:fs");
  writeFileSync(`${repo.dir}/README.md`, Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a]));
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /^README\.md, Modified/);
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    await expect(diff.getByText(/not UTF-8 text/)).toBeVisible();
    await expect(diff.getByText("GRAFT-S-FILE-NOTTEXT")).toBeVisible();
    await diff.getByRole("button", { name: "Show the changes as a diff" }).click();
    await expect(diff.getByRole("listbox", { name: "Changes in the file" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a link to another Markdown file opens it with a way back, and the repository's images show", async ({ page }) => {
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>\n';
  const repo = makeRepo({ "docs/a.md": "# A\n", "docs/b.md": "# B\n\n![dot](../dot.svg)\n", "dot.svg": svg });
  repo.write("docs/a.md", "# A\n\n[next](b.md) [out](../../x.md) ![dot](/dot.svg) ![gone](none.png)\n");
  const host = await open(page, repo);
  try {
    const { diff } = await openDiff(page, /a\.md, Modified/);
    await diff.getByRole("button", { name: "Show the file rendered" }).click();
    const page_ = diff.getByRole("document", { name: "Rendered file" });
    await expect(page_.getByRole("img", { name: "dot" })).toHaveAttribute("src", /^data:image\/svg\+xml;base64,/);
    await expect(page_.getByText("docs/none.png")).toBeVisible();

    await page_.getByRole("link", { name: "out" }).click();
    await expect(page_.getByText("That link leads out of the repository.")).toBeVisible();
    await page_.getByRole("link", { name: "next" }).click();
    await expect(page_.getByRole("heading", { name: "B" })).toBeVisible();
    await expect(page_.getByRole("img", { name: "dot" })).toHaveAttribute("src", /^data:image/);
    await page_.getByRole("button", { name: "Back to the file before" }).click();
    await expect(page_.getByRole("heading", { name: "A" })).toBeVisible();
  } finally {
    await host.close();
  }
});
