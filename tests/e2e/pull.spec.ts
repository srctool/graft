// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { type GithubRoute, makeRepo, startHost } from "./host.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";

type Host = Awaited<ReturnType<typeof startHost>>;

const ago = (hours: number) => new Date(Date.now() - hours * 3600_000).toISOString();
const actor = (login: string) => ({ login, avatarUrl: "https://avatars.example/a" });
const json = (needle: string, body: unknown, headers: Record<string, string> = {}): GithubRoute => ({
  needle,
  status: 200,
  headers,
  body,
});
const pullNode = (over: Record<string, unknown> = {}) => ({
  data: { repository: { pullRequest: over } },
});

function detail(over: Record<string, unknown> = {}): GithubRoute {
  return json(
    "closingIssuesReferences",
    pullNode({
      number: 12,
      title: "Add Markdown preview",
      state: "OPEN",
      isDraft: false,
      url: "https://github.com/srctool/graft/pull/12",
      createdAt: ago(30),
      updatedAt: ago(2),
      author: actor("wiki"),
      headRefName: "feat/preview",
      baseRefName: "main",
      headRefOid: "0123456789abcdef0123456789abcdef01234567",
      isCrossRepository: false,
      headRepository: { nameWithOwner: "srctool/graft" },
      reviewDecision: "APPROVED",
      comments: { totalCount: 1 },
      labels: { nodes: [{ name: "ui", color: "1d76db" }] },
      commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] },
      body: "## Why\n\nShows **Markdown**. See [the docs](https://example.com/docs).\n\n<script>document.title='pwned'</script>",
      mergeable: "MERGEABLE",
      additions: 40,
      deletions: 3,
      changedFiles: 2,
      commitCount: { totalCount: 2 },
      milestone: { title: "S1b" },
      reviewRequests: { nodes: [{ requestedReviewer: actor("ada") }] },
      assignees: { nodes: [actor("wiki")] },
      closingIssuesReferences: {
        nodes: [{ number: 5, title: "Preview Markdown", url: "https://github.com/srctool/graft/issues/5" }],
      },
      timelineItems: {
        totalCount: 3,
        nodes: [
          { __typename: "IssueComment", author: actor("ada"), body: "Looks *good*", createdAt: ago(20) },
          { __typename: "PullRequestReview", author: actor("ada"), state: "APPROVED", body: "", createdAt: ago(10) },
          { __typename: "ReadyForReviewEvent", actor: actor("wiki"), createdAt: ago(25) },
        ],
      },
      ...over,
    }),
  );
}

const checks = json(
  "isRequired(pullRequestNumber",
  pullNode({
    commits: {
      nodes: [
        {
          commit: {
            statusCheckRollup: {
              state: "FAILURE",
              contexts: {
                nodes: [
                  {
                    __typename: "CheckRun",
                    name: "test (ubuntu)",
                    status: "COMPLETED",
                    conclusion: "FAILURE",
                    detailsUrl: "https://github.com/x",
                    title: "2 tests failed",
                    startedAt: ago(3),
                    completedAt: ago(3),
                    isRequired: true,
                  },
                  {
                    __typename: "StatusContext",
                    context: "dco",
                    state: "SUCCESS",
                    targetUrl: null,
                    description: "ok",
                    createdAt: ago(3),
                    isRequired: false,
                  },
                ],
              },
            },
          },
        },
      ],
    },
  }),
);

const commits = json("/commits?per_page", [
  {
    sha: "a1b2c3d4e5f6",
    commit: { message: "feat: preview\n\nbody", author: { date: ago(29) } },
    author: actor("wiki"),
  },
  { sha: "b2c3d4e5f6a1", commit: { message: "test: preview", author: { date: ago(28) } }, author: null },
]);

const files = json("/files?per_page", [
  { filename: "README.md", status: "modified", additions: 10, deletions: 3, patch: "@@ -1 +1,2 @@\n-a\n+b\n+c" },
  { filename: "docs/new.md", status: "added", additions: 30, deletions: 0 },
]);

const routes = () => [detail(), checks, commits, files];

async function open(page: Page, setup: (host: Host) => void, uri = "croft://local/p/?pull=12") {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  setup(host);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(`${host.pullUrl}?uri=${encodeURIComponent(uri)}`);
  return { host, view: page.frameLocator("iframe[title=pull]") };
}

test("the header, the sidebar, the description, the timeline and the status box", async ({ page }) => {
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes()));
  await expect(view.getByRole("heading", { level: 1 })).toContainText("Add Markdown preview #12");
  await expect(view.locator(".required-left")).toHaveText("Required and not passed: test (ubuntu)");
  await expect(view.locator(".sub")).toContainText("Open");
  await expect(view.locator(".sub")).toContainText("wiki wants to merge 2 commits from feat/preview into main");
  await expect(view.locator(".sub")).toContainText("+40 −3 in 2 files");

  const side = view.locator(".sidebar");
  for (const text of ["ada", "wiki", "ui", "S1b", "#5 Preview Markdown"]) await expect(side).toContainText(text);

  const panel = view.getByRole("tabpanel");
  await expect(panel.getByRole("heading", { name: "Why" })).toBeVisible();
  await expect(panel.locator("strong", { hasText: "Markdown" })).toBeVisible();
  await expect(panel).toContainText("<script>document.title='pwned'</script>");
  await expect(panel.locator("script")).toHaveCount(0);
  await expect(panel).toContainText("ada commented");
  await expect(panel).toContainText("ada approved these changes");
  await expect(panel).toContainText("wiki marked this ready for review");

  const status = view.getByRole("region", { name: "Status" });
  await expect(status).toContainText("Checks failed (1 passed, 1 failed, 2 checks)");
  await expect(status).toContainText("No conflicts with the base branch.");
  await host.close();
});

test("the Commits, Checks and Files changed tabs read their lists when first looked at", async ({ page }) => {
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes()));
  await expect(view.getByRole("heading", { level: 1 })).toContainText("#12");
  expect(host.github.requests.some((r) => r.includes("/commits?") || r.includes("/files?"))).toBe(false);

  await view.getByRole("tab", { name: "Commits" }).click();
  const panel = view.getByRole("tabpanel");
  await expect(panel.getByRole("listitem")).toHaveCount(2);
  await expect(panel).toContainText("feat: preview");
  await expect(panel).toContainText("a1b2c3d");
  await expect(panel).toContainText("Unknown");
  await expect(view.locator(".sidebar")).toBeHidden();

  await view.getByRole("tab", { name: "Checks" }).click();
  await expect(panel.getByRole("listitem")).toHaveCount(2);
  await expect(panel).toContainText("test (ubuntu)");
  await expect(panel).toContainText("2 tests failed");
  const failed = panel.getByRole("listitem").filter({ hasText: "test (ubuntu)" });
  await expect(failed.locator(".required")).toHaveText("Required");
  await expect(failed.locator(".duration")).toHaveText("0 s");
  await expect(panel.getByRole("listitem").filter({ hasText: "dco" }).locator(".required")).toHaveCount(0);
  await failed.getByRole("button", { name: /^Details/ }).click();
  await expect(view.getByRole("alertdialog")).toContainText("https://github.com/x");
  await view.getByRole("button", { name: /^Cancel/ }).click();

  await view.getByRole("tab", { name: "Files changed" }).click();
  await expect(panel.locator(".files-list").getByRole("listitem")).toHaveCount(2);
  await expect(panel).toContainText("README.md");
  await expect(panel).toContainText("+30");

  // Arrow keys move between the tabs.
  await view.getByRole("tab", { name: "Files changed" }).press("ArrowRight");
  await expect(view.getByRole("tab", { name: "Conversation" })).toHaveAttribute("aria-selected", "true");
  await host.close();
});

test("reading a pull request writes nothing to GitHub", async ({ page }) => {
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes()));
  await expect(view.getByRole("heading", { level: 1 })).toContainText("#12");
  for (const tab of ["Commits", "Checks", "Files changed", "Conversation"]) {
    await view.getByRole("tab", { name: tab }).click();
  }
  const written = host.github.requests.filter((r) => r.includes("mutation") || /\/(reviews|merge)\b/.test(r));
  expect(written).toEqual([]);
  await host.close();
});

test("a link in the description asks before the system browser opens it", async ({ page }) => {
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes()));
  await view.getByRole("link", { name: "the docs" }).click();
  const ask = view.getByRole("alertdialog");
  await expect(ask).toContainText("https://example.com/docs");
  const opened = () => page.evaluate(() => (window as unknown as { opened: unknown[] }).opened);
  expect(await opened()).toEqual([]);
  await ask.getByRole("button", { name: /^Open/ }).click();
  await expect.poll(opened).toEqual([{ uri: "https://example.com/docs", target: "system" }]);
  await host.close();
});

test("a fork's head and a merged pull request say so", async ({ page }) => {
  const { host, view } = await open(page, (h) =>
    h.github.routes.push(
      detail({
        state: "MERGED",
        isCrossRepository: true,
        headRepository: { nameWithOwner: "someone/graft" },
        closingIssuesReferences: { nodes: [] },
        reviewRequests: { nodes: [] },
        milestone: null,
        body: "",
        timelineItems: { totalCount: 250, nodes: [] },
      }),
      checks,
    ),
  );
  await expect(view.locator(".sub")).toContainText("Merged");
  await expect(view.locator(".sub")).toContainText("merged 2 commits from someone:feat/preview into main");
  const panel = view.getByRole("tabpanel");
  await expect(panel).toContainText("No description provided.");
  await expect(panel).toContainText("Only the first 100 entries");
  await expect(panel).toContainText("This pull request is merged.");
  await expect(view.locator(".sidebar")).toContainText("No milestone");
  await host.close();
});

test("a pull request that is not there says why, and Retry reads again", async ({ page }) => {
  const missing = json("closingIssuesReferences", { data: { repository: { pullRequest: null } } });
  const { host, view } = await open(page, (h) => h.github.routes.push(missing, checks));
  await expect(view.getByRole("heading", { name: "The pull request could not be read" })).toBeVisible();
  await expect(view.getByText("GRAFT-S-HOSTING-NOTFOUND")).toBeVisible();
  host.github.routes = [detail(), checks];
  await view.getByRole("button", { name: /^Retry/ }).click();
  await expect(view.getByRole("heading", { level: 1 })).toContainText("#12");
  await host.close();
});

test("a URI that is not a pull request is left to another opener", async ({ page }) => {
  const { host, view } = await open(page, () => {}, "croft://local/p/a.txt");
  await expect(view.getByText("Open a pull request from the Pull requests view.")).toBeVisible();
  expect(host.github.requests).toEqual([]);
  await host.close();
});

const HEAD = "0123456789abcdef0123456789abcdef01234567";

/** The contents API, asked for the raw file, answers with the text itself. */
const content = (needle: string, text: string): GithubRoute => json(needle, text);

test("a changed README switches between its diff and the rendered file at the pull request's head", async ({
  page,
}) => {
  const readme = content("/contents/README.md", "# Graft\n\nReads **pull requests**.\n");
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes(), readme));
  await view.getByRole("tab", { name: "Files changed" }).click();
  const pane = view.getByRole("region", { name: "README.md" });
  await expect(pane.locator(".cell.added")).toContainText(["b", "c"]);
  await expect(pane.locator(".cell.removed")).toContainText("a");
  await expect(pane.locator(".cell.added").first()).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await pane.getByRole("button", { name: "Side by side view" }).click();
  await expect(pane.locator(".difftext.split")).toBeVisible();
  for (const row of await pane.locator(".row.line").all()) expect((await row.boundingBox())?.height).toBeLessThan(30);
  expect(host.github.requests.some((r) => r.includes("/contents/"))).toBe(false);

  const preview = pane.getByRole("button", { name: "Show the file rendered" });
  // From the keyboard: the focus stays on the toggle although the pane is drawn anew.
  await preview.press("Enter");
  await expect(pane.getByRole("heading", { name: "Graft" })).toBeVisible();
  await expect(pane.locator(".preview-page strong")).toHaveText("pull requests");
  await expect(preview).toBeFocused();
  expect(host.github.requests.some((r) => r.includes("/contents/README.md") && r.includes(HEAD))).toBe(true);

  // The canned patch doesn't fit the file at the head: Changes says so and shows the file unmarked.
  await preview.press("ControlOrMeta+Alt+m");
  await expect(pane).toContainText("the changes can't be marked");
  await expect(pane.locator(".preview-page strong")).toHaveText("pull requests");
  await preview.press("ControlOrMeta+Alt+m");
  await expect(pane.locator(".cell.added")).toContainText(["b", "c"]);
  await host.close();
});

test("Changes marks the words a pull request changed in a Markdown file", async ({ page }) => {
  const patched = json("/files?per_page", [
    {
      filename: "README.md",
      status: "modified",
      additions: 1,
      deletions: 1,
      patch: "@@ -1,3 +1,3 @@\n # Graft\n \n-Reads **issues**.\n+Reads **pull requests**.",
    },
  ]);
  const readme = content("/contents/README.md", "# Graft\n\nReads **pull requests**.\n");
  const { host, view } = await open(page, (h) => h.github.routes.push(readme, detail(), checks, commits, patched));
  await view.getByRole("tab", { name: "Files changed" }).click();
  const pane = view.getByRole("region", { name: "README.md" });
  await pane.getByRole("button", { name: "Mark what changed in the rendered file" }).click();
  await expect(pane.locator(".preview-page ins")).toHaveText(["pull", "requests"]);
  await expect(pane.locator(".preview-page del.md-cut")).toHaveText("issues");
  await host.close();
});

test("a patch GitHub left out or cut short says so and links to GitHub", async ({ page }) => {
  const big = json("/files?per_page", [
    { filename: "big.txt", status: "modified", additions: 9000, deletions: 0 },
    { filename: "cut.txt", status: "modified", additions: 5, deletions: 0, patch: "@@ -0,0 +1 @@\n+one" },
    { filename: "logo.png", status: "added", additions: 0, deletions: 0 },
  ]);
  const { host, view } = await open(page, (h) => h.github.routes.push(detail(), checks, commits, big));
  await view.getByRole("tab", { name: "Files changed" }).click();
  const panel = view.getByRole("tabpanel");
  await expect(panel).toContainText("too large for GitHub to send.");
  await panel.getByRole("link", { name: "Open the files on GitHub" }).click();
  await expect(view.getByRole("alertdialog")).toContainText("https://github.com/srctool/graft/pull/12/files");
  await view.getByRole("button", { name: /^Cancel/ }).click();
  await panel.getByRole("button", { name: /cut\.txt/ }).click();
  await expect(panel).toContainText("too large for GitHub to send whole.");
  await expect(panel.locator(".cell.added")).toContainText("one");
  await panel.getByRole("button", { name: /logo\.png/ }).click();
  await expect(panel).toContainText("binary");
  await host.close();
});

test("a linked issue opens in the issue view", async ({ page }) => {
  const { host, view } = await open(page, (h) => h.github.routes.push(...routes()));
  await view.getByRole("button", { name: /^#5 Preview Markdown/ }).click();
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { opened: unknown[] }).opened))
    .toEqual([{ uri: expect.stringMatching(/\?issue=5$/), preferSprout: "srctool.graft" }]);
  await host.close();
});

/** A repository whose GitHub remote is really a folder beside it, with the pull request's head on it. */
function hosted() {
  const remote = makeRepo({ "a.txt": "a\n" });
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  repo.git("config", `url.${remote.dir}.insteadOf`, "git@github.com:srctool/graft.git");
  remote.git("update-ref", "refs/pull/12/head", "HEAD");
  return { repo, remote };
}

test("a pull request is checked out, approved and merged, each only when asked", async ({ page }) => {
  const { repo } = hosted();
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  host.github.routes.push(...routes(), json("/pulls/12/reviews", { id: 1 }), json("/pulls/12/merge", { merged: true }));
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(`${host.pullUrl}?uri=${encodeURIComponent("croft://local/p/?pull=12")}`);
  try {
    const view = page.frameLocator("iframe[title=pull]");
    const actions = view.getByRole("region", { name: "Actions" });
    await actions.getByRole("button", { name: "Check out this pull request" }).click();
    await expect(actions.getByRole("status")).toHaveText("Switched to pr/12.");
    expect(repo.git("branch", "--show-current").trim()).toBe("pr/12");

    await actions.getByRole("button", { name: /^Approve/ }).click();
    await expect(actions.getByRole("status")).toHaveText("Approved.");
    expect(host.github.requests.some((r) => r.includes("/reviews") && r.includes('"APPROVE"'))).toBe(true);

    await actions.getByRole("button", { name: "Merge this pull request" }).click();
    expect(host.github.requests.some((r) => r.includes("/pulls/12/merge"))).toBe(false);
    await actions.getByRole("button", { name: "Confirm merge" }).click();
    await expect(actions.getByRole("status")).toHaveText("Merged.");
    const merge = host.github.requests.find((r) => r.includes("/pulls/12/merge"));
    expect(merge).toContain('"sha":"0123456789abcdef0123456789abcdef01234567"');
  } finally {
    await host.close();
  }
});
