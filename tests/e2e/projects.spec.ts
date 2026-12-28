// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

const TOKEN = "ghp_projects_test_token_000000000000";
const ok = (needle: string, body: unknown) => ({ needle, status: 200, headers: {}, body });
const item = (option: string | null, content: unknown) => ({
  isArchived: false,
  fieldValueByName: option ? { optionId: option } : null,
  content,
});

const board = {
  data: {
    node: {
      title: "Roadmap",
      field: {
        options: [
          { id: "t", name: "Todo" },
          { id: "d", name: "Done" },
        ],
      },
      items: {
        pageInfo: { hasNextPage: false, endCursor: null },
        nodes: [
          item("t", {
            __typename: "Issue",
            number: 9,
            title: "Lanes cross",
            state: "OPEN",
            repository: { nameWithOwner: "srctool/graft" },
          }),
          item("d", { __typename: "DraftIssue", title: "An idea" }),
          item(null, null),
        ],
      },
    },
  },
};

test("a project is shown by its status columns, and a missing permission is said plainly", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  const host = await startShell(page, repo, [], (h) => {
    h.github.tokens.set(TOKEN, "octocat");
    h.github.vault.set("github-token", TOKEN);
    const projects = { nodes: [{ id: "P1", number: 1, title: "Roadmap", closed: false }] };
    const none = { totalCount: 0, pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] };
    h.github.routes.push(
      ok("node(id", board),
      ok("projectsV2", { data: { repository: { projectsV2: projects, owner: { projectsV2: projects } } } }),
      // What the workbench itself asks: its pull requests and the history's checks, none here.
      ok("graphql", { data: { repository: { pullRequests: none, refs: { nodes: [] } } } }),
    );
  });
  try {
    await host.runCommand("srctool.graft.projects");
    const view = page.frameLocator("iframe[title=workbench]");
    await expect(view.getByRole("region", { name: "Todo" })).toContainText("Lanes cross");
    await expect(view.getByRole("region", { name: "Done" })).toContainText("An idea");
    await expect(view.getByText("1 items are not visible to this account.")).toBeVisible();
    await expect(view.getByRole("button", { name: "Open issue 9: Lanes cross" })).toBeVisible();

    host.github.routes.unshift(
      ok("projectsV2", { data: null, errors: [{ type: "INSUFFICIENT_SCOPES", message: "no" }] }),
    );
    await view.getByRole("button", { name: "Read the projects again" }).click();
    await expect(view.getByRole("alert")).toContainText("read:project");
  } finally {
    await host.close();
  }
});
