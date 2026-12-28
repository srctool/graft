// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { type GithubRoute, makeRepo, type Repo } from "./host.ts";
import { type Shell, startShell } from "./shell.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";

const at = new Date(Date.now() - 3600_000).toISOString();
const actor = { login: "wiki", avatarUrl: "https://avatars.example/w" };
const json = (needle: string, body: unknown): GithubRoute => ({ needle, status: 200, headers: {}, body });
const connection = (nodes: unknown[]) => ({
  totalCount: nodes.length,
  pageInfo: { hasNextPage: false, endCursor: null },
  nodes,
});
const pull = {
  number: 12,
  title: "Add Markdown preview",
  state: "OPEN",
  isDraft: false,
  url: "https://github.com/srctool/graft/pull/12",
  createdAt: at,
  updatedAt: at,
  author: actor,
  headRefName: "feat/preview",
  baseRefName: "main",
  headRefOid: "0123456789abcdef0123456789abcdef01234567",
  isCrossRepository: false,
  headRepository: { nameWithOwner: "srctool/graft" },
  reviewDecision: "APPROVED",
  comments: { totalCount: 0 },
  labels: { nodes: [] },
  commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] },
};

const routes: GithubRoute[] = [
  json("closingIssuesReferences", {
    data: {
      repository: {
        pullRequest: {
          ...pull,
          body: "Why",
          mergeable: "MERGEABLE",
          additions: 1,
          deletions: 0,
          changedFiles: 1,
          commitCount: { totalCount: 1 },
          milestone: null,
          reviewRequests: { nodes: [] },
          assignees: { nodes: [] },
          closingIssuesReferences: { nodes: [] },
          timelineItems: { totalCount: 0, nodes: [] },
        },
      },
    },
  }),
  json("isRequired(pullRequestNumber", {
    data: {
      repository: {
        pullRequest: {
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
                          startedAt: at,
                          completedAt: at,
                          isRequired: true,
                        },
                      ],
                    },
                  },
                },
              },
            ],
          },
        },
      },
    },
  }),
  json("pullRequests(states", { data: { repository: { pullRequests: connection([pull]) } } }),
  json("issues(states", {
    data: {
      repository: {
        issues: connection([
          {
            number: 5,
            title: "Preview Markdown",
            state: "OPEN",
            url: "https://github.com/srctool/graft/issues/5",
            createdAt: at,
            updatedAt: at,
            author: actor,
            comments: { totalCount: 0 },
            labels: { nodes: [] },
            assignees: { nodes: [] },
          },
        ]),
      },
    },
  }),
];

const onGithub = (): Repo => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  return repo;
};

async function start(page: Page, repo: Repo, signedIn: boolean): Promise<Shell> {
  return startShell(page, repo, {}, (host) => {
    host.github.tokens.set(TOKEN, "octocat");
    if (signedIn) host.github.vault.set("github-token", TOKEN);
    const checks = { needle: "refs(refPrefix", status: 200, body: { data: { repository: { refs: { nodes: [] } } } } };
    host.github.routes.push(checks, ...routes);
  });
}

function views(page: Page) {
  const refs = page.frameLocator("iframe[title=refs]");
  const workbench = page.frameLocator("iframe[title=workbench]");
  return {
    workbench,
    tree: refs.getByRole("tree", { name: "Repository" }),
    commits: workbench.getByRole("listbox", { name: "Commits" }),
    summary: workbench.getByRole("complementary", { name: "Pull request summary" }),
  };
}

test("one click shows a pull request's summary beside the history, Enter opens its page", async ({ page }) => {
  const host = await start(page, onGithub(), true);
  try {
    const { tree, commits, summary, workbench } = views(page);
    await tree.getByRole("treeitem", { name: /^▸ Pull Requests/ }).click();
    const row = tree.getByRole("treeitem", { name: "#12 Add Markdown preview" });
    await row.click();
    await expect(summary.getByRole("heading", { name: "#12 Add Markdown preview" })).toBeVisible();
    await expect(summary).toContainText("feat/preview → main");
    await expect(summary).toContainText("Approved");
    await expect(summary.getByRole("list", { name: "Checks" })).toContainText("test (ubuntu): failed");
    await expect(commits).toBeVisible();

    await row.press("Enter");
    await expect(workbench.getByRole("heading", { name: /Add Markdown preview/ }).first()).toBeVisible();
    await expect(commits).toBeHidden();
  } finally {
    await host.close();
  }
});

test("an issue opens its page, and Show all opens the list", async ({ page }) => {
  const host = await start(page, onGithub(), true);
  try {
    const { tree, workbench } = views(page);
    await tree.getByRole("treeitem", { name: /^▸ Issues/ }).click();
    await expect(tree.getByRole("treeitem", { name: "#5 Preview Markdown" })).toBeVisible();
    await tree.getByRole("treeitem", { name: "Show all" }).click();
    await expect(workbench.getByRole("heading", { name: "Issues · srctool/graft" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("signed out, an opened section offers to sign in", async ({ page }) => {
  const host = await start(page, onGithub(), false);
  try {
    const { tree, workbench } = views(page);
    await tree.getByRole("treeitem", { name: /^▸ Pull Requests/ }).click();
    await tree.getByRole("treeitem", { name: "Sign in to GitHub…" }).click();
    await expect(workbench.getByRole("heading", { name: "Sign in to GitHub" })).toBeVisible();
  } finally {
    await host.close();
  }
});

test("with no GitHub remote and no submodule there are no such sections, and worktrees are listed", async ({
  page,
}) => {
  const host = await startShell(page, makeRepo({ "a.txt": "one\n" }));
  try {
    const { tree } = views(page);
    await tree.getByRole("treeitem", { name: /^▸ Worktrees \(1\)/ }).click();
    await expect(tree.getByRole("treeitem", { name: /main.*current/ })).toBeVisible();
    await expect(tree.getByRole("treeitem", { name: /Pull Requests|Issues|Submodules/ })).toHaveCount(0);
  } finally {
    await host.close();
  }
});
