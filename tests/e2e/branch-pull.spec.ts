// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";

const pull = (rollup: string | null) => ({
  needle: "pullRequests(states",
  status: 200,
  headers: {},
  body: {
    data: {
      repository: {
        pullRequests: {
          totalCount: 1,
          pageInfo: { hasNextPage: false, endCursor: null },
          nodes: [
            {
              number: 12,
              title: "Add the thing",
              state: "OPEN",
              isDraft: false,
              url: "https://github.com/srctool/graft/pull/12",
              createdAt: "2026-12-01T00:00:00Z",
              updatedAt: "2026-12-01T00:00:00Z",
              author: { login: "wiki", avatarUrl: "https://avatars.example/w" },
              headRefName: "feat/thing",
              baseRefName: "main",
              headRefOid: "0123456789abcdef0123456789abcdef01234567",
              isCrossRepository: false,
              headRepository: { nameWithOwner: "srctool/graft" },
              reviewDecision: null,
              comments: { totalCount: 0 },
              labels: { nodes: [] },
              commits: { nodes: [{ commit: { statusCheckRollup: rollup ? { state: rollup } : null } }] },
            },
          ],
        },
      },
    },
  },
});

async function open(page: Page, rollup: string | null) {
  const repo = makeRepo({ "a.txt": "a\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  repo.git("switch", "-c", "feat/thing");
  const host = await startHost(repo);
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  host.github.routes.push(pull(rollup));
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.url);
  return { host, view: page.frameLocator("iframe[title=changes]") };
}

for (const [rollup, words, tone] of [
  ["SUCCESS", "Checks passed", "pass"],
  ["FAILURE", "Checks failed", "fail"],
  ["PENDING", "Checks running", "wait"],
  [null, "No checks", "none"],
] as const) {
  test(`the toolbar shows the branch's pull request: ${words}`, async ({ page }) => {
    const { host, view } = await open(page, rollup);
    const line = view.getByRole("button", { name: `Pull request #12 Add the thing, ${words}. Open it` });
    await expect(line).toBeVisible();
    await expect(line.locator(`.dot.${tone}`)).toHaveCount(1);
    await host.close();
  });
}
