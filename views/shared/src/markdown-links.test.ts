// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveRelative } from "./markdown-links.ts";

test("a relative link resolves from the file's folder", () => {
  assert.deepEqual(resolveRelative("docs/a.md", "b.md"), { path: "docs/b.md", fragment: "" });
  assert.deepEqual(resolveRelative("docs/a.md", "./img/x%20y.png?raw=1"), { path: "docs/img/x y.png", fragment: "" });
  assert.deepEqual(resolveRelative("docs/a.md", "../README.md#use"), { path: "README.md", fragment: "use" });
  assert.deepEqual(resolveRelative("docs/a.md", "/LICENSE"), { path: "LICENSE", fragment: "" });
});

test("nothing outside the repository, and nothing with a scheme", () => {
  for (const href of [
    "../../x.md",
    "https://example.com/a.md",
    "//host/a.png",
    "data:image/png;base64,AA",
    "#top",
    "%",
  ]) {
    assert.equal(resolveRelative("docs/a.md", href), null, href);
  }
});
