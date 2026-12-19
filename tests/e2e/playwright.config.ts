// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { defineConfig } from "@playwright/test";

// WebKit first: it is the engine of the WebView on macOS (Croft's reference platform) and the browser Playwright
// already has on the author's machine. CI adds Chromium with `playwright install`.
export default defineConfig({
  testDir: ".",
  testMatch: "*.spec.ts",
  timeout: 30_000,
  fullyParallel: true,
  reporter: [["list"]],
  use: { trace: "retain-on-failure" },
  projects: [{ name: "webkit", use: { browserName: "webkit" } }],
});
