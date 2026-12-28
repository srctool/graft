// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, type Page, test } from "@playwright/test";
import { makeRepo } from "./host.ts";
import { startShell } from "./shell.ts";

const TOKEN = "ghp_e2e_token";

const run = {
  id: 9,
  name: "CI",
  display_title: "Add preview",
  run_number: 4,
  head_branch: "main",
  head_sha: "0123456789abcdef",
  event: "push",
  actor: { login: "wiki" },
  status: "completed",
  conclusion: "failure",
  html_url: "https://github.com/srctool/graft/actions/runs/9",
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:01:00Z",
};

const answer = (needle: string, body: unknown) => ({ needle, status: 200, body });

const listOf = (field: string) => ({
  data: { repository: { [field]: { totalCount: 0, pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } },
});

async function open(page: Page, runs = true) {
  const repo = makeRepo({ "a.txt": "one\n" });
  repo.git("remote", "add", "origin", "git@github.com:srctool/graft.git");
  const host = await startShell(page, repo, {}, (host) => {
    host.github.tokens.set(TOKEN, "octocat");
    host.github.vault.set("github-token", TOKEN);
    host.github.routes.push(
      answer("pullRequests(", listOf("pullRequests")),
      answer("issues(", listOf("issues")),
      answer("refs(refPrefix", {
        data: {
          repository: {
            refs: {
              nodes: [
                { target: { oid: repo.git("rev-parse", "HEAD").trim(), statusCheckRollup: { state: "FAILURE" } } },
              ],
            },
          },
        },
      }),
      answer("/check-runs/7/annotations", [
        { annotation_level: "failure", path: "src/a.rs", start_line: 3, message: "boom" },
      ]),
      answer("/actions/runs/9/jobs", {
        jobs: [
          {
            id: 7,
            name: "test",
            status: "completed",
            conclusion: "failure",
            started_at: "2026-01-01T00:00:00Z",
            completed_at: "2026-01-01T00:01:05Z",
            html_url: "https://github.com/srctool/graft/actions/runs/9/job/7",
            steps: [{ name: "cargo test", status: "completed", conclusion: "failure" }],
          },
        ],
      }),
      answer("/actions/runs/9/rerun-failed-jobs", {}),
      answer("/actions/runs/9", run),
      answer("/actions/runs?per_page=30", { workflow_runs: [run] }),
      answer("/actions/workflows/2/dispatches", {}),
      answer("/actions/workflows?", { workflows: [{ id: 2, name: "CI", path: ".github/workflows/ci.yml" }] }),
      answer(
        "/contents/.github/workflows/ci.yml",
        "on:\n  workflow_dispatch:\n    inputs:\n      target:\n        required: true\n",
      ),
      answer("/repos/srctool/graft", { full_name: "srctool/graft", default_branch: "main" }),
    );
  });
  if (runs) {
    const tree = page.frameLocator("iframe[title=refs]").getByRole("tree", { name: "Repository" });
    await tree.getByRole("treeitem", { name: /^▸ CI/ }).click();
    await tree.getByRole("treeitem", { name: "CI runs" }).click();
  }
  return { host, view: page.frameLocator("iframe[title=workbench]") };
}

test("a failed run shows its jobs and annotations and is run again", async ({ page }) => {
  const { host, view } = await open(page);
  await view
    .getByRole("list", { name: "Runs" })
    .getByRole("button", { name: /failed Add preview/ })
    .click();
  const detail = view.getByRole("region", { name: "Run" });
  await expect(detail.getByText("src/a.rs:3: boom (failure, test)")).toBeVisible();
  await expect(detail.getByText("cargo test")).toBeVisible();
  await expect(detail.getByText("1m 5s")).toBeVisible();
  await detail.getByRole("button", { name: "Re-run failed jobs" }).click();
  await expect(view.locator(".note")).toContainText("Asked.");
  expect(host.github.requests.some((r) => r.includes("/actions/runs/9/rerun-failed-jobs"))).toBe(true);
});

test("a workflow is started by hand with its inputs", async ({ page }) => {
  const { host, view } = await open(page);
  await view.getByRole("combobox", { name: "Workflow" }).selectOption({ label: "CI" });
  await view.getByRole("button", { name: "Run the selected workflow" }).click();
  const form = view.getByRole("form", { name: "Run workflow" });
  await form.getByRole("textbox", { name: "target" }).fill("here");
  await form.getByRole("button", { name: "Start the workflow" }).click();
  await expect(view.locator(".note")).toContainText("Started CI.");
  expect(host.github.requests.some((r) => r.includes("/dispatches") && r.includes("here"))).toBe(true);
});

test("the history marks a commit by its checks", async ({ page }) => {
  await open(page, false);
  const history = page.frameLocator("iframe[title=workbench]").getByRole("listbox", { name: "Commits" });
  await expect(history.getByRole("option", { name: /checks failed/ })).toBeVisible();
});
