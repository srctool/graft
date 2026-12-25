// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The ignore patterns offered for one untracked path (Ignore and Clean). */

/** A name as a pattern that matches only itself: glob characters and trailing spaces are escaped. */
export function escapePattern(name: string): string {
  return name.replace(/[\\*?[\]]/g, "\\$&").replace(/ (?= *$)/g, "\\ ");
}

export interface Choice {
  label: string;
  pattern: string;
}

/** `path` is relative to the repository; a folder's ends in `/`. */
export function choices(path: string): Choice[] {
  const folder = path.endsWith("/");
  const clean = folder ? path.slice(0, -1) : path;
  const parts = clean.split("/");
  const name = parts.at(-1) ?? clean;
  const own = `/${parts.map(escapePattern).join("/")}`;
  if (folder) return [{ label: "This folder", pattern: `${own}/` }];
  const offered = [{ label: "This file", pattern: own }];
  const dot = name.lastIndexOf(".");
  if (dot > 0 && dot < name.length - 1)
    offered.push({ label: "All with this extension", pattern: `*.${escapePattern(name.slice(dot + 1))}` });
  if (parts.length > 1)
    offered.push({ label: "Its folder", pattern: `/${parts.slice(0, -1).map(escapePattern).join("/")}/` });
  return offered;
}

/** `1536` as `1.5 kB`. */
export function bytes(size: number): string {
  if (size < 1000) return `${size} B`;
  const units = ["kB", "MB", "GB", "TB"];
  let value = size / 1000;
  let at = 0;
  while (value >= 999.95 && at < units.length - 1) {
    value /= 1000;
    at += 1;
  }
  return `${value.toFixed(1)} ${units[at]}`;
}

export type LineKind = "blank" | "comment" | "negation" | "pattern";

export function lineKind(line: string): LineKind {
  if (line.trim() === "") return "blank";
  if (line.startsWith("#")) return "comment";
  return line.startsWith("!") ? "negation" : "pattern";
}

/**
 * Why the `!` line at `at` cannot work: an earlier line ignores a folder above the file, and git does not look
 * inside an ignored folder. Only folders named outright are recognised (`build/`, `/build`, `a/b/`); `null`
 * when nothing is certain.
 */
export function deadNegation(lines: string[], at: number): string | null {
  const line = lines[at] ?? "";
  if (lineKind(line) !== "negation") return null;
  const parts = line.slice(1).trimEnd().replace(/^\//, "").replace(/\/$/, "").split("/");
  for (let depth = 1; depth < parts.length; depth++) {
    const folder = parts.slice(0, depth).join("/");
    const names = (rule: string) => {
      const anchored = rule.replace(/^\//, "").replace(/\/$/, "");
      // A bare name matches that folder at any depth.
      return anchored === folder || (!rule.replace(/\/$/, "").includes("/") && anchored === parts[depth - 1]);
    };
    let by: string | null = null;
    for (const earlier of lines.slice(0, at)) {
      const kind = lineKind(earlier);
      if (kind === "pattern" && names(earlier.trimEnd())) by = earlier.trimEnd();
      if (kind === "negation" && names(earlier.slice(1).trimEnd())) by = null;
    }
    if (by) return `This cannot work: \`${by}\` ignores the folder, and git does not look inside an ignored folder.`;
  }
  return null;
}

/**
 * `current` with a template's lines added. A pattern the file already has is not added again, and a block of the
 * template (lines between blank ones) with nothing new to add is left out, comments and all.
 */
export function mergeTemplate(current: string, template: string): string {
  const have = new Set(current.split("\n").map((line) => line.trimEnd()));
  const added: string[] = [];
  for (const block of template.replace(/\r\n/g, "\n").split(/\n[ \t]*\n/)) {
    const lines = block.split("\n").filter((line) => line.trim() !== "");
    const fresh = lines.filter((line) => !have.has(line.trimEnd()));
    const patterns = lines.filter((line) => lineKind(line) !== "comment");
    const wanted = patterns.length > 0 ? fresh.some((line) => lineKind(line) !== "comment") : fresh.length > 0;
    if (wanted) added.push(fresh.join("\n"));
  }
  if (added.length === 0) return current;
  const before = current.replace(/\n+$/, "");
  return `${before ? `${before}\n\n` : ""}${added.join("\n\n")}\n`;
}
