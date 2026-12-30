// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { makeRepo, type Repo } from "./host.ts";
import { startShell } from "./shell.ts";

const TOKEN = "ghp_e2e_token";
const answer = (needle: string, body: unknown) => ({ needle, status: 200, body });

function commit(repo: Repo, file: string) {
  writeFileSync(join(repo.dir, file), `${file}\n`);
  repo.git("add", file);
  repo.git("commit", "-qm", file);
}

async function open(page: Page, repo: Repo, setup: Parameters<typeof startShell>[3] = undefined) {
  const host = await startShell(page, repo, {}, setup);
  const view = page.frameLocator("iframe[title=workbench]");
  const changes = view.getByRole("complementary", { name: "Changes" });
  await changes.getByRole("button", { name: "More actions" }).click();
  await changes.getByRole("button", { name: "Stacked branches", exact: true }).click();
  return { host, view };
}

test("a branch is put on the current one, and the stack is restacked when its parent moves", async ({ page }) => {
  const repo = makeRepo({ "a.txt": "one\n" });
  const { host, view } = await open(page, repo);
  try {
    await view.getByRole("textbox", { name: "New branch name" }).fill("api");
    await view.getByRole("button", { name: "Create a branch on the current one" }).click();
    const stack = view.getByRole("region", { name: "Stack on main" });
    await expect(stack.getByRole("listitem", { name: "api" })).toContainText("0 commits on main");
    commit(repo, "api.txt");
    repo.git("switch", "-q", "main");
    commit(repo, "main.txt");
    repo.git("switch", "-q", "api");
    await view.getByRole("button", { name: "Restack the stack on main", exact: true }).click();
    await expect(view.locator(".note")).toContainText("Restacked api.");
    await expect(stack.getByRole("listitem", { name: "api" })).toContainText("1 commit on main");
    expect(repo.git("log", "--format=%s", "main..api").trim()).toBe("api.txt");
  } finally {
    await host.close();
  }
});

test("a stack is submitted as one pull request per branch, with the stack listed in each", async ({ page }) => {
  const origin = makeRepo({ "a.txt": "one\n" });
  origin.git("config", "core.bare", "true");
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  repo.git("config", `url.${origin.dir}.insteadOf`, "git@github.com:srctool/graft.git");
  for (const name of ["api", "ui"]) {
    repo.git("switch", "-q", "-c", name);
    commit(repo, `${name}.txt`);
  }
  repo.git("config", "branch.api.graftParent", "main");
  repo.git("config", "branch.ui.graftParent", "api");
  let created = 0;
  const { host, view } = await open(page, repo, (host) => {
    host.github.tokens.set(TOKEN, "octocat");
    host.github.vault.set("github-token", TOKEN);
    host.github.routes.push(
      answer("refs(refPrefix", { data: { repository: { refs: { nodes: [] } } } }),
      answer("pullRequests(", {
        data: {
          repository: {
            pullRequests: { totalCount: 0, pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] },
          },
        },
      }),
      answer("&head=", []),
      answer("/repos/srctool/graft/pulls/", {}),
      {
        needle: "/repos/srctool/graft/pulls",
        status: 201,
        get body() {
          return { number: 40 + ++created };
        },
      },
      answer("/repos/srctool/graft", { full_name: "srctool/graft", default_branch: "main" }),
    );
  });
  try {
    await view.getByRole("button", { name: "Submit the stack on main" }).click();
    await expect(view.locator(".note")).toContainText("Submitted 2 pull requests, 2 of them new.");
    const patches = host.github.requests.filter((r) => /\/pulls\/4\d /.test(r));
    expect(patches).toHaveLength(2);
    expect(patches[0]).toContain("- #41 ← this one");
    expect(origin.git("log", "--format=%s", "-1", "ui").trim()).toBe("ui.txt");
  } finally {
    await host.close();
  }
});
