// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { Page } from "./route.ts";

/**
 * What the right panel shows: the changes with nothing or the WIP row selected, a commit's details with a commit.
 * A diff leaves the panel as it is; the other pages have the whole width. A pull request's summary, picked in the
 * left panel, takes it over any page, and the centre stays.
 */
export function rightPanel(
  page: Page["kind"],
  selected: number | null,
  summary = false,
): "changes" | "commit" | "summary" | null {
  if (summary) return "summary";
  if (page !== "graph" && page !== "diff") return null;
  return selected === null ? "changes" : "commit";
}
