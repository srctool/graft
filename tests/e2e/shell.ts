// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A stand-in for Croft's workbench that follows `sprout.toml` as Croft does (S2b-1), on top of the real sidecar of
 * {@link startHost}. `host.ts`'s own pages place frames by hand and un-hide the diff frame on `openers.open`, which
 * hid that Croft never shows a view its layout does not list.
 *
 * As in Croft (`croft-stage.ts` `handle` and `arrange`, `openers.rs` `hand_off`, read and not run here):
 * - every declared view gets a frame, and only the views of the first layout are shown, in their areas;
 * - `openers.handle` goes to the view of the opener, **shown or not**, and on to the next opener when it answers
 *   `handled: false`;
 * - a published event goes to the frames that subscribed to its topic.
 */

import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { type Host, REPO_ROOT, type Repo, startHost } from "./host.ts";

interface View {
  id: string;
  url: string;
  area: string | null;
}

interface Manifest {
  views: View[];
  /** The openers in the order the host tries them, each with the view it hands to. */
  openers: { id: string; view: string }[];
}

type Table = Record<string, string | string[] | number>;

/**
 * The arrays of tables of `sprout.toml`, with their one-line string, string list and integer values: all this needs,
 * without a TOML dependency. A layout or a view written another way would be missed, so {@link readManifest} checks
 * that it found some.
 */
function tables(toml: string): Map<string, Table[]> {
  const found = new Map<string, Table[]>();
  let table: Table | null = null;
  for (const line of toml.split("\n")) {
    const head = /^\s*\[\[([^\]]+)\]\]/.exec(line);
    if (head?.[1]) {
      table = {};
      found.set(head[1], [...(found.get(head[1]) ?? []), table]);
      continue;
    }
    if (/^\s*\[/.test(line)) table = null;
    const pair = /^\s*([A-Za-z]+)\s*=\s*("[^"]*"|\[[^\]]*\]|-?\d+)\s*(#.*)?$/.exec(line);
    if (!table || !pair?.[1] || !pair[2]) continue;
    table[pair[1]] = JSON.parse(pair[2]) as string | string[] | number;
  }
  return found;
}

function readManifest(): Manifest {
  const all = tables(readFileSync(join(REPO_ROOT, "sprout.toml"), "utf8"));
  const layout = (all.get("contributes.workbench.layouts")?.[0]?.views ?? []) as string[];
  const areas = new Map(layout.map((entry) => entry.split(":").reverse() as [string, string]));
  const views = (all.get("contributes.views") ?? []).map((view) => ({
    id: String(view.id),
    url: `/${String(view.entry)}`,
    area: areas.get(String(view.id)) ?? null,
  }));
  const openers = (all.get("contributes.openers") ?? [])
    .toSorted((a, b) => Number(b.rank ?? 0) - Number(a.rank ?? 0))
    .map((opener) => ({ id: String(opener.id), view: String(opener.view) }));
  if (views.length === 0 || openers.length === 0 || areas.size === 0) throw new Error("sprout.toml was not understood");
  return { views, openers };
}

/** The side area starts at 240 px in Croft; the main area takes the rest. */
const shellPage = ({ views, openers }: Manifest) => {
  const frame = (view: View) =>
    `<iframe title="${view.id}" sandbox="allow-scripts" src="${view.url}"${view.area ? "" : " hidden"}></iframe>`;
  const area = (name: string) =>
    views
      .filter((view) => view.area === name)
      .map(frame)
      .join("");
  return `<!doctype html>
<meta charset="utf-8">
<title>Graft test shell</title>
<style>
  html,body{margin:0;height:100%} body{display:flex}
  .side{width:240px;flex:none;border-right:1px solid #888} .main{flex:1;min-width:0}
  .side,.main{display:flex;flex-direction:column}
  iframe{border:0;width:100%;flex:1;min-height:0} iframe[hidden]{display:none}
</style>
<div class="side">${area("side")}</div>
<div class="main">${area("main")}</div>
<div>${views
    .filter((view) => !view.area)
    .map(frame)
    .join("")}</div>
<script>
  const openers = ${JSON.stringify(openers)};
  const frames = new Map();
  const pending = new Map();
  let next = 1;
  window.opened = [];
  window.selection = [];
  window.asked = [];

  const send = (frame, message) => frame.element.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, "*");
  const request = (frame, method, params) => new Promise((resolve) => {
    const id = "shell-" + next++;
    pending.set(id, resolve);
    send(frame, { id, method, params });
  });

  function start(frame) {
    frame.ready = new Promise((resolve) => {
      frame.element.addEventListener("load", () => {
        send(frame, { id: "init", method: "initialize", params: { sprout: "srctool.graft" } });
        send(frame, { method: "initialized" });
        resolve();
      }, { once: true });
    });
  }
  for (const element of document.querySelectorAll("iframe")) {
    const frame = { id: element.title, element, topics: new Set() };
    frames.set(frame.id, frame);
    start(frame);
  }

  // What Croft does for \`openers.open\` of a resource of Graft's: hand it to the openers in turn. It never shows a view.
  window.openUri = async (uri) => {
    for (const opener of openers) {
      const frame = frames.get(opener.view);
      await frame.ready;
      const reply = await request(frame, "openers.handle", { uris: [uri], openerId: opener.id, viewId: opener.view, reason: "open" });
      if (reply.result && reply.result.handled) return opener.id;
    }
    return null;
  };

  // A command from the palette: Croft tells the sprout's open views.
  window.runCommand = async (id) => {
    for (const frame of frames.values()) {
      await frame.ready;
      send(frame, { id: "command-" + next++, method: "commands.execute", params: { id } });
    }
  };

  /** The frame loaded again with what it saved, as after a restart of Croft. */
  window.restartView = async (id) => {
    const frame = frames.get(id);
    const saved = (await request(frame, "lifecycle.saveState")).result;
    frame.topics.clear();
    start(frame);
    frame.element.src = frame.element.getAttribute("src");
    await frame.ready;
    await request(frame, "lifecycle.restoreState", saved);
  };

  window.addEventListener("message", async (event) => {
    const frame = [...frames.values()].find((f) => f.element.contentWindow === event.source);
    if (!frame) return;
    const { id, method, params } = event.data;
    if (typeof method !== "string") {
      pending.get(id)?.(event.data);
      pending.delete(id);
      return;
    }
    if (id === undefined) return;
    if (method === "projects.active") return send(frame, { id, result: { project: (await window.sidecarCall("host.active")).result } });
    if (method === "projects.list") {
      return send(frame, { id, result: { projects: (await window.sidecarCall("host.projects")).result } });
    }
    if (method === "projects.roots") {
      return send(frame, { id, result: { roots: ["croft://local/" + params.projectId + "/"] } });
    }
    if (method === "events.subscribe") {
      await window.sidecarCall("host.subscribe", { topic: params.topic });
      frame.topics.add(params.topic);
      return send(frame, { id, result: null });
    }
    if (method === "openers.open") {
      window.opened.push(params);
      if (params.target !== "system") void window.openUri(params.uri);
      return send(frame, { id, result: { opened: true, sproutId: "srctool.graft" } });
    }
    if (method === "projects.selection") return send(frame, { id, result: { selection: { uris: window.selection } } });
    if (method === "projects.open" || method === "clipboard.write" || method === "ui.notify") {
      window.asked.push({ method, params });
      return send(frame, { id, result: null });
    }
    if (method === "events.publish") {
      if (!String(params.topic).startsWith("srctool.graft.")) return send(frame, { id, error: { code: -32000, message: "Not Graft's topic" } });
      send(frame, { id, result: null });
      for (const other of frames.values()) {
        if (other.topics.has(params.topic)) send(other, { method: "events.event", params: { topic: params.topic, payload: params.payload } });
      }
      return;
    }
    if (method === "sidecar.call") {
      const reply = await window.sidecarCall(params.method, params.params);
      return send(frame, reply.ok ? { id, result: reply.result } : { id, error: reply.error });
    }
    send(frame, { id, error: { code: -32601, message: "Method not found: " + method } });
  });

  setInterval(async () => {
    const reply = await window.sidecarCall("host.events");
    for (const { topic, payload } of reply.result || []) {
      for (const frame of frames.values()) {
        if (frame.topics.has(topic)) send(frame, { method: "events.event", params: { topic, payload } });
      }
    }
  }, 100);
</script>`;
};

export interface Shell extends Host {
  /** What another sprout does with `openers.open` (Farmhand, Tend). Answers the opener that took it. */
  openUri(uri: string): Promise<string | null>;
  /** A command chosen in the palette or the menu. */
  runCommand(id: string): Promise<void>;
  /** Loads a view's frame again with its saved state. */
  restartView(id: string): Promise<void>;
}

type ShellWindow = Window & {
  openUri(uri: string): Promise<string | null>;
  restartView(id: string): Promise<void>;
  runCommand(id: string): Promise<void>;
};

/** Opens Graft's first layout on `repo` in `page`; `others` are more projects, by id (see {@link startHost}). */
export async function startShell(
  page: Page,
  repo: Repo,
  others: Record<string, Repo> = {},
  /** Run before the views load, for what they ask at once. */
  setup?: (host: Host) => void,
): Promise<Shell> {
  const host = await startHost(repo, others);
  setup?.(host);
  await page.exposeFunction("sidecarCall", host.sidecarCall);
  const url = `${host.url}shell-host`;
  const body = shellPage(readManifest());
  await page.route(url, (route) => route.fulfill({ contentType: "text/html", body }));
  await page.goto(url);
  return {
    ...host,
    openUri: (uri) => page.evaluate((u) => (window as unknown as ShellWindow).openUri(u), uri),
    runCommand: (id) => page.evaluate((v) => (window as unknown as ShellWindow).runCommand(v), id),
    restartView: (id) => page.evaluate((v) => (window as unknown as ShellWindow).restartView(v), id),
  };
}
