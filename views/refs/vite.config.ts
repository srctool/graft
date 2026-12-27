// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import { defineConfig } from "vite";

// Relative URLs: Croft serves the view from inside the sprout, under a path the build can't know.
export default defineConfig({
  base: "./",
  build: { outDir: "dist", target: "es2022", sourcemap: true },
});
