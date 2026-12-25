// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** Where a link or an image in a repository's Markdown file points, inside that repository. No DOM. */

/**
 * The repository path `href` names when written in the file `from`, and its `#fragment`; `null` when it has a
 * scheme, names the file itself, or climbs out of the repository.
 */
export function resolveRelative(from: string, href: string): { path: string; fragment: string } | null {
  if (/^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith("//")) return null;
  const hash = href.indexOf("#");
  const fragment = hash < 0 ? "" : href.slice(hash + 1);
  const raw = (hash < 0 ? href : href.slice(0, hash)).split("?")[0] ?? "";
  let decoded: string;
  try {
    decoded = decodeURIComponent(raw);
  } catch {
    return null;
  }
  if (decoded === "") return null;
  // A leading slash means the top of the repository, as GitHub reads it.
  const parts = decoded.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const part of decoded.split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (parts.length === 0) return null;
      parts.pop();
    } else parts.push(part);
  }
  return parts.length === 0 ? null : { path: parts.join("/"), fragment };
}
