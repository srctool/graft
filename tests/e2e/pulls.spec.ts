// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { type GithubRoute, makeRepo, type Repo, startHost } from "./host.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";
const ORIGIN = "git@github.com:srctool/graft.git";

type Host = Awaited<ReturnType<typeof startHost>>;

function hoursAgo(h: number): string {
  return new Date(Date.now() - h * 3600_000).toISOString();
}

function gh(number: number, over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    number,
    title: `Pull request ${number}`,
    state: "OPEN",
    isDraft: false,
    url: `https://github.com/srctool/graft/pull/${number}`,
    createdAt: hoursAgo(30),
    updatedAt: hoursAgo(3),
    author: { login: "wiki", avatarUrl: "https://avatars.example/w" },
    headRefName: `feat/x${number}`,
    baseRefName: "main",
    headRefOid: "0123456789abcdef0123456789abcdef01234567",
    isCrossRepository: false,
    headRepository: { nameWithOwner: "srctool/graft" },
    reviewDecision: null,
    comments: { totalCount: 0 },
    labels: { nodes: [] },
    commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
    ...over,
  };
}

function listRoute(nodes: unknown[], next: string | null = null, total = nodes.length): GithubRoute {
  return {
    needle: "pullRequests(states",
    status: 200,
    headers: {},
    body: {
      data: {
        repository: {
          pullRequests: { totalCount: total, pageInfo: { hasNextPage: next !== null, endCursor: next }, nodes },
        },
      },
    },
  };
}

async function open(page: Page, repo: Repo, setup: (host: Host) => void = () => {}) {
  repo.git("remote", "add", "origin", ORIGIN);
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  setup(host);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.pullsUrl);
  return { host, view: page.frameLocator("iframe[title=pulls]") };
}

/** Signed in already: the token is in the keychain, as it is after a sign-in. */
const signedIn = (host: Host) => host.github.vault.set("github-token", TOKEN);

test("signed out: the form takes a token once, signs in and shows the list, and the token is nowhere else", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => h.github.routes.push(listRoute([gh(3), gh(2)])));
  await expect(view.getByRole("heading", { name: "Sign in to GitHub" })).toBeVisible();
  await expect(view.getByRole("listbox")).toHaveCount(0);

  // A wrong token: the reason, and the form stays.
  const input = view.getByLabel("Personal access token");
  await input.fill("ghp_WrongTokenWrongTokenWrongToken0000");
  await view.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(view.getByRole("alert")).toContainText("did not accept that token");
  await expect(view.getByText("GRAFT-S-HOSTING-BADTOKEN")).toBeVisible();
  await expect(input).toHaveValue("");

  await input.fill(TOKEN);
  await view.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(view.locator(".row")).toHaveCount(2);
  await expect(view.getByRole("heading", { name: "Pull requests · srctool/graft" })).toBeVisible();
  expect(host.github.vault.get("github-token")).toBe(TOKEN);

  // No answer to the view, no frame text and no value in the DOM holds the token.
  expect(host.replies.join("\n")).not.toContain(TOKEN);
  const html = await view.locator("body").innerHTML();
  expect(html).not.toContain(TOKEN);
  await host.close();
});

test("rows show number, title, author, branches, checks, review, comments and when it was updated", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(
      listRoute([
        gh(12, {
          title: "Add Markdown preview",
          reviewDecision: "APPROVED",
          comments: { totalCount: 4 },
          labels: { nodes: [{ name: "ui", color: "1d76db" }] },
          commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] },
        }),
        gh(11, { isDraft: true, commits: { nodes: [{ commit: { statusCheckRollup: { state: "PENDING" } } }] } }),
        gh(10, {
          state: "MERGED",
          reviewDecision: "CHANGES_REQUESTED",
          commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] },
        }),
      ]),
    );
  });
  const rows = view.locator(".row");
  await expect(rows).toHaveCount(3);
  const first = rows.nth(0);
  await expect(first).toContainText("Add Markdown preview");
  await expect(first).toContainText("#12 by wiki · feat/x12 → main · updated 3 hours ago");
  await expect(first).toContainText("Approved");
  await expect(first).toContainText("4");
  await expect(first.locator(".label")).toHaveText("ui");
  await expect(first.locator(".dot.pass")).toHaveCount(1);
  await expect(first).toHaveAttribute("aria-label", /Checks passed, Approved, 4 comments/);
  await expect(rows.nth(1)).toContainText("Draft");
  await expect(rows.nth(1).locator(".dot.wait")).toHaveCount(1);
  await expect(rows.nth(2)).toContainText("Merged");
  await expect(rows.nth(2)).toContainText("Changes requested");
  await expect(rows.nth(2).locator(".dot.fail")).toHaveCount(1);
  await host.close();
});

test("a title that holds markup is shown as text and nothing runs", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(
      listRoute([
        gh(1, {
          title: "<img src=x onerror=\"document.title='pwned'\"> <b>bold</b>",
          labels: { nodes: [{ name: "x", color: "red;background:url(//evil)" }] },
        }),
      ]),
    );
  });
  await expect(view.locator(".row")).toHaveCount(1);
  await expect(view.locator(".name")).toHaveText("<img src=x onerror=\"document.title='pwned'\"> <b>bold</b>");
  await expect(view.locator("img, b")).toHaveCount(0);
  await expect(view.locator(".label")).toHaveAttribute("style", "--label: #888888");
  await host.close();
});

test("Open and Closed tabs and the scope select ask the sidecar, which asks GitHub for exactly that", async ({
  page,
}) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(
      { ...listRoute([gh(9, { state: "MERGED" })]), needle: "CLOSED" },
      {
        needle: "is:pr",
        status: 200,
        headers: {},
        body: {
          data: { search: { totalCount: 1, pageInfo: { hasNextPage: false, endCursor: null }, nodes: [gh(5)] } },
        },
      },
      listRoute([gh(1)]),
    );
  });
  await expect(view.locator(".row")).toHaveCount(1);
  await expect(view.getByRole("button", { name: "Open", exact: true })).toHaveAttribute("aria-pressed", "true");
  await view.getByRole("button", { name: "Closed" }).click();
  await expect(view.locator(".row").first()).toContainText("Pull request 9");
  await expect(view.locator(".row").first()).toContainText("Merged");
  await view.getByLabel("Show").selectOption("reviewRequested");
  await expect(view.locator(".row").first()).toContainText("Pull request 5");
  expect(host.github.requests.some((r) => r.includes("is:pr is:closed review-requested:octocat"))).toBe(true);
  await host.close();
});

test("Load more continues the list, and the count says how many there are", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push({ ...listRoute([gh(1)], null, 3), needle: "CUR1" }, listRoute([gh(3), gh(2)], "CUR1", 3));
  });
  await expect(view.locator(".row")).toHaveCount(2);
  await expect(view.getByText("2 of 3 pull requests")).toBeVisible();
  await view.getByRole("button", { name: "Load more" }).click();
  await expect(view.locator(".row")).toHaveCount(3);
  await expect(view.getByText("3 of 3 pull requests")).toBeVisible();
  await expect(view.getByRole("button", { name: "Load more" })).toHaveCount(0);
  await host.close();
});

test("a project with no GitHub remote says so, and an empty list says it is empty", async ({ page }) => {
  const plain = makeRepo({ "a.txt": "a\n" });
  const first = await open(page, plain, (h) => {
    signedIn(h);
    h.github.routes.push(listRoute([]));
  });
  await expect(first.view.getByRole("heading", { name: "No open pull requests" })).toBeVisible();
  await first.host.close();

  const bare = makeRepo({ "a.txt": "a\n" });
  const host = await startHost(bare);
  host.github.tokens.set(TOKEN, "octocat");
  signedIn(host);
  const second = await page.context().newPage();
  await second.exposeFunction("sidecarCall", host.sidecarCall);
  await second.goto(host.pullsUrl);
  await expect(
    second.frameLocator("iframe[title=pulls]").getByRole("heading", { name: "No GitHub repository" }),
  ).toBeVisible();
  await host.close();
});

test("a rate limit says when it renews and Retry reads again", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const reset = String(Math.floor(Date.now() / 1000) + 12 * 60);
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push({
      needle: "pullRequests(states",
      status: 403,
      headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": reset },
      body: { message: "API rate limit exceeded" },
    });
  });
  await expect(view.getByRole("heading", { name: "GitHub's request limit is used up" })).toBeVisible();
  await expect(view.getByText(/It renews in 1[12] minutes/)).toBeVisible();
  host.github.routes = [listRoute([gh(1)])];
  await view.getByRole("button", { name: "Retry" }).click();
  await expect(view.locator(".row")).toHaveCount(1);
  await host.close();
});

test("a token GitHub revokes puts the sign-in form back", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(listRoute([gh(1)]));
  });
  await expect(view.locator(".row")).toHaveCount(1);
  host.github.tokens.clear();
  await view.getByRole("button", { name: "Closed" }).click();
  await expect(view.getByRole("heading", { name: "Sign in to GitHub" })).toBeVisible();
  await host.close();
});

test("clicking a row, or Enter on it, hands the pull request to the host's opener", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(listRoute([gh(8), gh(7)]));
  });
  await expect(view.locator(".row")).toHaveCount(2);
  await view.locator(".row").nth(1).click();
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { opened: unknown[] }).opened))
    .toEqual([{ uri: "croft://local/p/?pull=7", preferSprout: "srctool.graft" }]);
  await view.locator(".row").first().focus();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect
    .poll(async () => (await page.evaluate(() => (window as unknown as { opened: unknown[] }).opened)).length)
    .toBe(2);
  await host.close();
});

test("Refresh reads the list again and keeps it on screen while it does", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(listRoute([gh(1)]));
  });
  await expect(view.locator(".row")).toHaveCount(1);
  host.github.routes = [listRoute([gh(2), gh(1)])];
  await view.getByRole("button", { name: "Refresh" }).click();
  await expect(view.locator(".row")).toHaveCount(2);
  host.github.routes = [{ needle: "pullRequests(states", status: 502, headers: {}, body: "bad gateway" }];
  await view.getByRole("button", { name: "Refresh" }).click();
  await expect(view.getByRole("status").filter({ hasText: "could not be refreshed" })).toBeVisible();
  await expect(view.locator(".row")).toHaveCount(2);
  await host.close();
});

test("a new pull request pushes the branch and opens it for the default base", async ({ page }) => {
  const remote = makeRepo({ "a.txt": "a\n" });
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("config", `url.${remote.dir}.insteadOf`, ORIGIN);
  repo.git("switch", "-qc", "feat/new");
  const { host, view } = await open(page, repo, (h) => {
    signedIn(h);
    h.github.routes.push(listRoute([gh(3)]), {
      needle: "/repos/srctool/graft/pulls",
      status: 201,
      headers: {},
      body: { number: 9 },
    });
  });
  try {
    await view.getByRole("button", { name: "New pull request" }).click();
    await view.getByRole("textbox", { name: "Title" }).fill("Add a thing");
    await expect(view.getByRole("textbox", { name: "Base branch" })).toHaveValue("main");
    await view.getByRole("button", { name: "Create pull request" }).click();
    await expect(view.getByText("Opened #9.")).toBeVisible();
    expect(remote.git("branch", "--list", "feat/new")).toContain("feat/new");
    const sent = host.github.requests.find((r) => r.includes('"title":"Add a thing"'));
    expect(sent).toContain('"head":"feat/new"');
  } finally {
    await host.close();
  }
});
