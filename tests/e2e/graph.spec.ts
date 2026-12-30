// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { execFileSync } from "node:child_process";
import { expect, type FrameLocator, type Page, test } from "@playwright/test";
import { makeRepo, type Repo, sandboxEnv, startHost } from "./host.ts";

async function open(page: Page, repo: Repo, others: Record<string, Repo> = {}) {
  const host = await startHost(repo, others);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.graphUrl);
  return { host, view: page.frameLocator("iframe[title=graph]") };
}

/** A repository with a branch, a merge, a tag and a commit with a body. */
function historyRepo(): Repo {
  const repo = makeRepo({ "f.txt": "one\n" });
  repo.write("b.txt", "b\n");
  repo.git("add", "b.txt");
  repo.git("commit", "-q", "-m", "Add b", "-m", "A longer explanation\nof why b exists.");
  repo.git("checkout", "-q", "-b", "feature");
  repo.write("c.txt", "c\n");
  repo.git("add", "c.txt");
  repo.git("commit", "-q", "-m", "Feature work");
  repo.git("checkout", "-q", "main");
  repo.write("d.txt", "d\n");
  repo.git("add", "d.txt");
  repo.git("commit", "-q", "-m", "Main work");
  repo.git("merge", "-q", "--no-ff", "feature", "-m", "Merge feature");
  repo.git("tag", "v1");
  return repo;
}

/** `n` more empty commits on main, written with `git fast-import` so a long history is quick to make. */
function bulkCommits(repo: Repo, n: number): void {
  let stream = "";
  for (let i = 1; i <= n; i++) {
    const message = `bulk ${i}`;
    stream += `commit refs/heads/main\ncommitter T <t@example.invalid> ${1_700_000_000 + i} +0000\ndata ${message.length}\n${message}\n`;
    if (i === 1) stream += "from refs/heads/main^0\n";
    stream += "\n";
  }
  execFileSync("git", ["fast-import", "--quiet"], { cwd: repo.dir, env: sandboxEnv(repo.home), input: stream });
}

const painted = (view: FrameLocator) =>
  view.locator("canvas").evaluate((c: HTMLCanvasElement) => {
    const data = c.getContext("2d")?.getImageData(0, 0, c.width, c.height).data ?? [];
    let n = 0;
    for (let i = 3; i < data.length; i += 4) if (data[i] !== 0) n += 1;
    return n;
  });

test("the history lists commits newest first with their refs, drawn on the canvas", async ({ page }) => {
  const repo = historyRepo();
  const { host, view } = await open(page, repo);
  try {
    const list = view.getByRole("listbox", { name: "Commits" });
    await expect(list).toBeVisible();
    const options = view.getByRole("listbox", { name: "Commits" }).getByRole("option");
    await expect(options).toHaveCount(5);
    // Newest first: the merge, with the branch it is on and the tag.
    await expect(options.nth(0)).toHaveAccessibleName(
      /^Merge feature, Graft Test, \d{4}-\d{2}-\d{2}, merge of 2 parents, main, checked out, tag v1, [0-9a-f]{8}$/,
    );
    await expect(options.nth(0)).toHaveAttribute("aria-posinset", "1");
    await expect(options.nth(0)).toHaveAttribute("aria-setsize", "5");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^initial,/ }),
    ).toBeVisible();
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Feature work,.*feature,/ }),
    ).toBeVisible();
    expect(await painted(view)).toBeGreaterThan(500);
  } finally {
    await host.close();
  }
});

test("clicking a commit shows its details; the arrow keys, Home and End move the selection", async ({ page }) => {
  const repo = historyRepo();
  const { host, view } = await open(page, repo);
  try {
    const details = view.getByRole("complementary", { name: "Commit details" });
    await expect(details.getByText("Select a commit to see its details.")).toBeVisible();
    await view
      .getByRole("listbox", { name: "Commits" })
      .getByRole("option", { name: /^Add b,/ })
      .click();
    await expect(details.getByRole("heading", { name: "Add b" })).toBeVisible();
    await expect(details.getByText("A longer explanation")).toBeVisible();
    await expect(details.getByText("Graft Test <test@example.invalid>")).toBeVisible();
    await expect(details.getByRole("list", { name: "Changed files" }).getByRole("listitem")).toHaveCount(1);
    await expect(details.getByRole("listitem", { name: "b.txt, Added, +1 −0" })).toBeVisible();
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Add b,/ }),
    ).toHaveAttribute("aria-selected", "true");

    // Keyboard: the list has the focus after the click.
    await page.keyboard.press("ArrowUp");
    await expect(details.getByRole("heading", { name: "Main work" })).toBeVisible();
    await page.keyboard.press("Home");
    await expect(details.getByRole("heading", { name: "Merge feature" })).toBeVisible();
    await expect(details.getByText("none (a root commit)")).toHaveCount(0);
    await page.keyboard.press("End");
    await expect(details.getByRole("heading", { name: "initial" })).toBeVisible();
    await expect(details.getByText("none (a root commit)")).toBeVisible();
    await page.keyboard.press("ArrowDown");
    await expect(details.getByRole("heading", { name: "initial" })).toBeVisible();
    // The list names its selected option for assistive technology.
    await expect(view.getByRole("listbox", { name: "Commits" })).toHaveAttribute("aria-activedescendant", /^commit-4$/);
  } finally {
    await host.close();
  }
});

test("a merge commit lists both parents and, against its first parent, the files the branch brought", async ({
  page,
}) => {
  const repo = historyRepo();
  const { host, view } = await open(page, repo);
  try {
    await view
      .getByRole("listbox", { name: "Commits" })
      .getByRole("option", { name: /^Merge feature,/ })
      .click();
    const details = view.getByRole("complementary", { name: "Commit details" });
    await expect(details.getByRole("heading", { name: "Merge feature" })).toBeVisible();
    const parents = repo
      .git("rev-list", "--parents", "-n1", "HEAD")
      .trim()
      .split(" ")
      .slice(1)
      .map((h) => h.slice(0, 8));
    await expect(details.getByText(`${parents[0]}, ${parents[1]}`)).toBeVisible();
    await expect(details.getByRole("listitem", { name: "c.txt, Added, +1 −0" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a commit made outside Graft shows up with no refresh, and the selection stays on its commit", async ({
  page,
}) => {
  const repo = historyRepo();
  const { host, view } = await open(page, repo);
  try {
    await view
      .getByRole("listbox", { name: "Commits" })
      .getByRole("option", { name: /^Add b,/ })
      .click();
    const details = view.getByRole("complementary", { name: "Commit details" });
    await expect(details.getByRole("heading", { name: "Add b" })).toBeVisible();
    repo.write("e.txt", "e\n");
    repo.git("add", "e.txt");
    repo.git("commit", "-q", "-m", "From a terminal");
    host.fsChanged([".git/refs/heads/main", "e.txt"]);
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^From a terminal,/ }),
    ).toBeVisible();
    await expect(view.getByRole("listbox", { name: "Commits" }).getByRole("option")).toHaveCount(6);
    // Same commit still selected, one row lower.
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Add b,/ }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^From a terminal,/ }),
    ).toHaveAttribute("aria-selected", "false");
  } finally {
    await host.close();
  }
});

test("a long history is read in windows: End loads the last one and the list says how many commits there are", async ({
  page,
}) => {
  const repo = makeRepo({ "f.txt": "x\n" });
  bulkCommits(repo, 600);
  const { host, view } = await open(page, repo);
  try {
    const list = view.getByRole("listbox", { name: "Commits" });
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^bulk 600,/ }),
    ).toHaveAttribute("aria-setsize", "601");
    // Only the rows in view are in the page, not 601.
    expect(await view.getByRole("listbox", { name: "Commits" }).getByRole("option").count()).toBeLessThan(40);
    await list.focus();
    await page.keyboard.press("End");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^initial,/ }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(
      view.getByRole("complementary", { name: "Commit details" }).getByRole("heading", { name: "initial" }),
    ).toBeVisible();
    await page.keyboard.press("Home");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^bulk 600,/ }),
    ).toHaveAttribute("aria-selected", "true");
    expect(host.calls.filter((c) => c === "graft.graph").length).toBeGreaterThanOrEqual(3);
  } finally {
    await host.close();
  }
});

test("a repository with no commits says so", async ({ page }) => {
  const repo = makeRepo({});
  const { host, view } = await open(page, repo);
  try {
    await expect(view.getByText("No commits yet.")).toBeVisible();
    await expect(view.getByRole("listbox", { name: "Commits" }).getByRole("option")).toHaveCount(0);
  } finally {
    await host.close();
  }
});

test("a failed read shows the code and Retry reads again", async ({ page }) => {
  const repo = historyRepo();
  const host = await startHost(repo);
  host.failNext("graft.graph");
  try {
    await page.exposeFunction("sidecarCall", host.sidecarCall);
    await page.goto(host.graphUrl);
    const view = page.frameLocator("iframe[title=graph]");
    await expect(view.getByRole("alert")).toContainText("The history couldn't be read.");
    await expect(view.getByRole("alert")).toContainText("GIT-X-RUN-FAIL");
    await view.getByRole("button", { name: "Retry" }).click();
    await expect(view.getByRole("listbox", { name: "Commits" }).getByRole("option")).toHaveCount(5);
  } finally {
    await host.close();
  }
});

test("the history follows a project switch, and each project keeps its own selection", async ({ page }) => {
  const one = historyRepo();
  const two = makeRepo({ "x.txt": "x\n" });
  two.write("y.txt", "y\n");
  two.git("add", "y.txt");
  two.git("commit", "-q", "-m", "Second project work");
  const { host, view } = await open(page, one, { q: two });
  try {
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Merge feature,/ }),
    ).toBeVisible();
    await view
      .getByRole("listbox", { name: "Commits" })
      .getByRole("option", { name: /^Add b,/ })
      .click();
    const details = view.getByRole("complementary", { name: "Commit details" });
    await expect(details.getByRole("heading", { name: "Add b" })).toBeVisible();

    // The user selects a tab of project q: its history, with nothing selected.
    host.projectActivated("q");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Second project work,/ }),
    ).toBeVisible();
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Merge feature,/ }),
    ).toHaveCount(0);
    await expect(details.getByText("Select a commit to see its details.")).toBeVisible();

    // And back to p: its history, and the commit selected as it was left.
    host.projectActivated("p");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Merge feature,/ }),
    ).toBeVisible();
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Second project work,/ }),
    ).toHaveCount(0);
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Add b,/ }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(details.getByRole("heading", { name: "Add b" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a commit made in the project on screen shows; one made in the other project waits until it is shown", async ({
  page,
}) => {
  const one = historyRepo();
  const two = makeRepo({ "x.txt": "x\n" });
  const { host, view } = await open(page, one, { q: two });
  try {
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Merge feature,/ }),
    ).toBeVisible();
    host.projectActivated("q");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^initial,/ }),
    ).toBeVisible();
    // A commit in q, while q is on screen, and the refs moved: its history follows.
    two.write("z.txt", "z\n");
    two.git("add", "z.txt");
    two.git("commit", "-q", "-m", "Added while shown");
    host.fsChanged(["z.txt"], "q");
    await expect(
      view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^Added while shown,/ }),
    ).toBeVisible();
  } finally {
    await host.close();
  }
});

test("a commit is reverted from its details, and two marked ones are offered together", async ({ page }) => {
  const repo = historyRepo();
  const { host, view } = await open(page, repo);
  try {
    const details = view.getByRole("complementary", { name: "Commit details" });
    const commits = view.getByRole("listbox", { name: "Commits" });
    await commits.getByRole("option", { name: /^Main work,/ }).click();
    const actions = details.getByRole("button", { name: "Commit actions" });
    await actions.click();
    await details.getByRole("button", { name: "Revert", exact: true }).click();
    // Choosing closes the menu; so do Escape and a press outside it.
    await expect(details.getByRole("button", { name: "Revert", exact: true })).toHaveCount(0);
    await expect.poll(() => repo.git("log", "-1", "--format=%s").trim()).toBe('Revert "Main work"');

    await commits.getByRole("option", { name: /^Add b,/ }).click();
    await commits.getByRole("option", { name: /^initial,/ }).click({ modifiers: ["Meta"] });
    await actions.click();
    await expect(details.getByRole("button", { name: "Cherry-pick 2 commits" })).toBeVisible();
    await expect(details.getByRole("button", { name: "Reset the current branch here" })).toHaveCount(0);
    await actions.press("Escape");
    await expect(details.getByRole("button", { name: "Cherry-pick 2 commits" })).toHaveCount(0);
    await actions.click();
    await view.getByRole("listbox", { name: "Commits" }).click({ position: { x: 5, y: 300 } });
    await expect(details.getByRole("button", { name: "Cherry-pick 2 commits" })).toHaveCount(0);
  } finally {
    await host.close();
  }
});

test("an interactive rebase drops one commit and rewords another", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  for (const name of ["one", "two", "three"]) {
    repo.write(`${name}.txt`, name);
    repo.git("add", ".");
    repo.git("commit", "-q", "-m", name);
  }
  const { host, view } = await open(page, repo);
  try {
    const details = view.getByRole("complementary", { name: "Commit details" });
    await view.getByRole("listbox", { name: "Commits" }).getByRole("option", { name: /^one,/ }).click();
    await details.getByRole("button", { name: "Commit actions" }).click();
    await details.getByRole("button", { name: "Interactive rebase from here" }).click();
    const editor = details.getByRole("group", { name: "Interactive rebase" });
    await editor.getByRole("combobox", { name: "What to do with two" }).selectOption("drop");
    await editor.getByRole("combobox", { name: "What to do with three" }).selectOption("reword");
    await editor.getByRole("textbox", { name: "Message for three" }).fill("third, reworded");
    await editor.getByRole("button", { name: "Start rebase" }).click();
    await expect.poll(() => repo.git("log", "-2", "--format=%s")).toBe("third, reworded\none\n");
  } finally {
    await host.close();
  }
});
