// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { expect, test } from "@playwright/test";
import { makeRepo, startHost } from "./host.ts";

const TOKEN = "ghp_E2eFakeTokenNotRealAtAll0000000000";

test("My Work lists what needs the user, and a notification can be marked read", async ({ page }) => {
  const host = await startHost(makeRepo({ "a.txt": "a\n" }));
  host.github.tokens.set(TOKEN, "octocat");
  host.github.vault.set("github-token", TOKEN);
  const ok = (needle: string, body: unknown) => ({ needle, status: 200, headers: {}, body });
  const pull = {
    __typename: "PullRequest",
    number: 4,
    title: "Fix the lanes",
    url: "https://github.com/srctool/graft/pull/4",
    updatedAt: "2026-12-01T00:00:00Z",
    isDraft: false,
    repository: { nameWithOwner: "srctool/graft" },
    author: { login: "ada" },
  };
  const nodes = (list: unknown[]) => ({ nodes: list });
  host.github.routes.push(
    ok("review-requested:@me", {
      data: { review: nodes([pull]), mine: nodes([]), assigned: nodes([]), mentioned: nodes([]) },
    }),
    ok("/notifications/threads/77", {}),
    ok("/notifications", [
      {
        id: "77",
        reason: "mention",
        updated_at: "2026-12-01T00:00:00Z",
        repository: { full_name: "srctool/graft" },
        subject: { title: "About lanes", type: "Issue", url: "https://api.github.com/repos/srctool/graft/issues/9" },
      },
    ]),
  );
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  await page.goto(host.workUrl);
  try {
    const view = page.frameLocator("iframe[title=work]");
    const review = view.getByRole("region", { name: "Review requested" });
    await review.getByRole("button", { name: "Open srctool/graft#4" }).click();
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { opened: unknown[] }).opened))
      .toEqual([{ uri: pull.url, target: "system" }]);
    await view.getByRole("button", { name: "Mark About lanes read" }).click();
    await expect(view.getByText("Nothing unread.")).toBeVisible();
  } finally {
    await host.close();
  }
});
