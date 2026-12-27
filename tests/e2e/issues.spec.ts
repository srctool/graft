// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { type GithubRoute, makeRepo, startHost } from "./host.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";

type Host = Awaited<ReturnType<typeof startHost>>;

const ago = (hours: number) => new Date(Date.now() - hours * 3600_000).toISOString();
const actor = (login: string) => ({ login, avatarUrl: "https://avatars.example/a" });
const json = (needle: string, body: unknown): GithubRoute => ({ needle, status: 200, headers: {}, body });

const issue = (number: number, over: Record<string, unknown> = {}) => ({
  number,
  title: `Issue ${number}`,
  state: "OPEN",
  url: `https://github.com/srctool/graft/issues/${number}`,
  createdAt: ago(30),
  updatedAt: ago(3),
  author: actor("wiki"),
  comments: { totalCount: 0 },
  labels: { nodes: [] },
  assignees: { nodes: [] },
  ...over,
});

const connection = (nodes: unknown[]) => ({
  totalCount: nodes.length,
  pageInfo: { hasNextPage: false, endCursor: null },
  nodes,
});
const list = (nodes: unknown[]) => json("issues(states", { data: { repository: { issues: connection(nodes) } } });
const search = (nodes: unknown[]) => {
  const { totalCount, ...rest } = connection(nodes);
  return json("search(query", { data: { search: { issueCount: totalCount, totalCount, ...rest } } });
};

const detail = json("issue(number", {
  data: {
    repository: {
      issue: issue(5, {
        title: "Preview Markdown",
        body: "## Want\n\nRead **rendered** files. See [the docs](https://example.com/docs).\n\n<script>document.title='pwned'</script>",
        labels: { nodes: [{ name: "ui", color: "1d76db" }] },
        assignees: { nodes: [actor("ada")] },
        milestone: { title: "S1b" },
        timelineItems: {
          totalCount: 2,
          nodes: [
            { __typename: "IssueComment", author: actor("ada"), body: "I will *take* it", createdAt: ago(20) },
            { __typename: "ClosedEvent", actor: actor("wiki"), createdAt: ago(10) },
          ],
        },
      }),
    },
  },
});

async function open(page: Page, at: "issuesUrl" | "issueUrl", setup: (host: Host) => void, query = "") {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  setup(host);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(`${host[at]}${query}`);
  const title = at === "issuesUrl" ? "issues" : "issue";
  return { host, view: page.frameLocator(`iframe[title=${title}]`) };
}

const opened = (page: Page) => page.evaluate(() => (window as unknown as { opened: { uri: string }[] }).opened);
const uri = `?uri=${encodeURIComponent("croft://local/p/?issue=5")}`;

test("the list shows open issues, filters them, and hands one to the host's opener", async ({ page }) => {
  const { host, view } = await open(page, "issuesUrl", (h) => {
    h.github.routes.push(
      search([issue(9, { title: "Mine" })]),
      list([
        issue(7, {
          title: "<b>bold</b> title",
          comments: { totalCount: 2 },
          labels: { nodes: [{ name: "bug", color: "d73a4a" }] },
          assignees: { nodes: [actor("ada")] },
        }),
        issue(6),
      ]),
    );
  });
  const rows = view.locator(".row");
  await expect(rows).toHaveCount(2);
  await expect(view.getByRole("heading", { name: "Issues · srctool/graft" })).toBeVisible();
  await expect(rows.nth(0)).toContainText("<b>bold</b> title");
  await expect(rows.nth(0)).toContainText("#7 by wiki · updated 3 hours ago");
  await expect(rows.nth(0).locator(".label")).toHaveText("bug");
  await expect(rows.nth(0)).toHaveAttribute("aria-label", /labels bug, assigned to ada, 2 comments/);

  await view.getByRole("combobox", { name: "Show" }).selectOption("assigned");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("Mine");
  expect(host.github.requests.some((r) => r.includes("assignee:octocat"))).toBe(true);

  await rows.first().click();
  await expect
    .poll(() => opened(page))
    .toEqual([{ uri: expect.stringMatching(/\?issue=9$/), preferSprout: "srctool.graft" }]);
  await host.close();
});

test("an issue shows its description, comments, events and sidebar, and writes nothing by itself", async ({ page }) => {
  const { host, view } = await open(page, "issueUrl", (h) => h.github.routes.push(detail), uri);
  await expect(view.getByRole("heading", { level: 1 })).toContainText("Preview Markdown #5");
  await expect(view.locator(".sub")).toContainText("Open");
  await expect(view.locator(".panel strong")).toHaveText("rendered");
  await expect(view.locator(".panel")).toContainText("I will take it");
  await expect(view.locator(".panel")).toContainText("wiki closed this");
  for (const text of ["ada", "ui", "S1b"]) await expect(view.locator(".sidebar")).toContainText(text);
  await expect(view.locator("script:text('pwned')")).toHaveCount(0);
  const names = await view
    .locator("button, input, textarea, select")
    .evaluateAll((all) => all.filter((el) => (el as HTMLElement).offsetParent).map((el) => el.textContent ?? ""));
  expect(names).toEqual(["Refresh", "Open on GitHub", "Start work", "Edit", "Close issue", "", "Comment"]);
  expect(host.github.requests.every((r) => !r.includes("mutation"))).toBe(true);

  await view.getByRole("link", { name: "the docs" }).click();
  expect(await opened(page)).toEqual([]);
  await view.getByRole("alertdialog").getByRole("button", { name: /^Open/ }).click();
  await expect.poll(() => opened(page)).toEqual([{ uri: "https://example.com/docs", target: "system" }]);
  await host.close();
});

test("a URI that is not an issue is left to another opener", async ({ page }) => {
  const other = `?uri=${encodeURIComponent("croft://local/p/?pull=5")}`;
  const { host, view } = await open(page, "issueUrl", () => {}, other);
  await expect(view.locator("body")).toContainText("Open an issue from the Issues view.");
  expect(host.github.requests).toHaveLength(0);
  await host.close();
});

test("an issue is opened, commented on, closed, and work on it started", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  const ok = (needle: string, body: unknown) => ({ needle, status: 200, headers: {}, body });
  host.github.routes.push(
    ok("/issues/9/comments", { id: 1 }),
    ok("/issues/9/assignees", {}),
    ok("issue(number", {
      data: {
        repository: {
          issue: {
            number: 9,
            title: "Lanes cross",
            state: "OPEN",
            url: "https://github.com/srctool/graft/issues/9",
            createdAt: "2026-12-01T00:00:00Z",
            updatedAt: "2026-12-01T00:00:00Z",
            author: null,
            comments: { totalCount: 0 },
            labels: { nodes: [] },
            assignees: { nodes: [] },
            body: "They do.",
            milestone: null,
            timelineItems: { totalCount: 0, nodes: [] },
          },
        },
      },
    }),
    ok("/issues/9", {}),
  );
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(`${host.issueUrl}?uri=${encodeURIComponent("croft://local/p/?issue=9")}`);
  try {
    const view = page.frameLocator("iframe[title=issue]");
    const actions = view.getByRole("region", { name: "Actions" });
    await actions.getByRole("textbox", { name: "New comment" }).fill("Seen.");
    await actions.getByRole("button", { name: "Comment on this issue" }).click();
    await expect(actions.getByRole("status")).toHaveText("Comment sent.");
    await actions.getByRole("button", { name: "Close issue" }).click();
    await expect(actions.getByRole("status")).toHaveText("Closed.");
    expect(host.github.requests.some((r) => r.includes('"state":"closed"'))).toBe(true);
    await actions.getByRole("button", { name: "Start work on this issue" }).click();
    await expect(actions.getByRole("status")).toHaveText("On branch 9-lanes-cross.");
    expect(repo.git("branch", "--show-current").trim()).toBe("9-lanes-cross");
  } finally {
    await host.close();
  }
});
