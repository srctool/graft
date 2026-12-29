// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A stand-in for Croft's host, for the view tests: it serves the built view in a sandboxed frame, answers the few
 * plugin API calls the view makes, and forwards `sidecar.call` to the real `graft-sidecar` binary over stdio, which
 * runs the real `git` on a throwaway repository. Nothing in the path is mocked except the host itself.
 *
 * It stands in for `sprout dev --browser` (Croft's fake host), which can't be used yet: it gives the sidecar a root
 * as `croft://local/<id>/`, and the sidecar can't turn that into a folder until it asks the host for `fs.localPath`.
 * This host does that mapping by itself, so the gap is visible here and not hidden.
 */

import { type ChildProcessWithoutNullStreams, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = resolve(HERE, "../..");
const VIEWS: Record<string, string> = {
  "/view/": join(REPO_ROOT, "views/changes/dist"),
  "/diff/": join(REPO_ROOT, "views/diff/dist"),
  "/graph/": join(REPO_ROOT, "views/graph/dist"),
  "/pulls/": join(REPO_ROOT, "views/pulls/dist"),
  "/pull/": join(REPO_ROOT, "views/pull/dist"),
  "/issues/": join(REPO_ROOT, "views/issues/dist"),
  "/issue/": join(REPO_ROOT, "views/issue/dist"),
  "/work/": join(REPO_ROOT, "views/work/dist"),
  "/history/": join(REPO_ROOT, "views/history/dist"),
  "/reflog/": join(REPO_ROOT, "views/reflog/dist"),
  "/compare/": join(REPO_ROOT, "views/compare/dist"),
};
const SIDECAR =
  process.env.GRAFT_SIDECAR ??
  join(REPO_ROOT, "target/debug", process.platform === "win32" ? "graft-sidecar.exe" : "graft-sidecar");

/** The environment git and the sidecar run in: nothing of the developer's own configuration, keychain or agent. */
export function sandboxEnv(home: string): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env };
  env.SSH_AUTH_SOCK = undefined;
  return {
    ...env,
    HOME: home,
    USERPROFILE: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    GIT_CONFIG_GLOBAL: join(home, ".gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_TERMINAL_PROMPT: "0",
  };
}

export interface Repo {
  dir: string;
  home: string;
  git(...args: string[]): string;
  write(path: string, content: string): void;
}

/** A throwaway repository with `files` committed. */
export function makeRepo(files: Record<string, string>): Repo {
  const base = mkdtempSync(join(tmpdir(), "graft-e2e-"));
  const home = join(base, "home");
  const dir = join(base, "repo");
  mkdirSync(home);
  mkdirSync(dir);
  const env = sandboxEnv(home);
  // A test watches the repository while Graft works in it: its `git status` must not take `index.lock` from Graft.
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: dir, env: { ...env, GIT_OPTIONAL_LOCKS: "0" }, encoding: "utf8" });
  const write = (path: string, content: string) => {
    const full = join(dir, path);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, content);
  };
  git("init", "-q", "-b", "main");
  git("config", "user.name", "Graft Test");
  git("config", "user.email", "test@example.invalid");
  git("config", "commit.gpgsign", "false");
  for (const [path, content] of Object.entries(files)) write(path, content);
  if (Object.keys(files).length > 0) {
    git("add", "-A");
    git("commit", "-q", "-m", "initial");
  }
  return { dir, home, git, write };
}

/** A folder with no repository in it. */
export function makePlainFolder(): Repo {
  const base = mkdtempSync(join(tmpdir(), "graft-e2e-"));
  const home = join(base, "home");
  const dir = join(base, "folder");
  mkdirSync(home);
  mkdirSync(dir);
  return {
    dir,
    home,
    git: () => {
      throw new Error("not a repository");
    },
    write: (path, content) => writeFileSync(join(dir, path), content),
  };
}

interface Reply {
  ok: boolean;
  result?: unknown;
  error?: { code: number; message: string; data?: unknown };
}

/** The sidecar process and its `Content-Length` framing. */
class SidecarProcess {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, (message: Record<string, unknown>) => void>();
  #buffer = Buffer.alloc(0);
  #next = 1;
  /** What the sidecar asks of the host (`fs.localPath`, `events.subscribe`) and tells it (`events.publish`). */
  onFromSidecar: (message: Record<string, unknown>) => unknown = () => null;

  constructor(env: NodeJS.ProcessEnv) {
    if (!existsSync(SIDECAR))
      throw new Error(`The sidecar is not built: run \`cargo build -p graft-sidecar\` (looked for ${SIDECAR}).`);
    this.#child = spawn(SIDECAR, [], { env, stdio: ["pipe", "pipe", "pipe"] });
    this.#child.stdout.on("data", (chunk: Buffer) => this.#read(chunk));
    this.#child.stderr.on("data", () => {});
    // The test may end (and kill the sidecar) while it is still answering a request of ours.
    this.#child.stdin.on("error", () => {});
  }

  #read(chunk: Buffer): void {
    this.#buffer = Buffer.concat([this.#buffer, chunk]);
    for (;;) {
      const split = this.#buffer.indexOf("\r\n\r\n");
      if (split < 0) return;
      const header = this.#buffer.subarray(0, split).toString("ascii");
      const length = Number(/content-length:\s*(\d+)/i.exec(header)?.[1]);
      const start = split + 4;
      if (this.#buffer.length < start + length) return;
      const body = this.#buffer.subarray(start, start + length).toString("utf8");
      this.#buffer = this.#buffer.subarray(start + length);
      const message = JSON.parse(body) as Record<string, unknown>;
      if (typeof message.method === "string") {
        const result = this.onFromSidecar(message);
        if (message.id !== undefined) this.#write({ jsonrpc: "2.0", id: message.id, ...(result as object) });
        continue;
      }
      const waiting = typeof message.id === "number" ? this.#pending.get(message.id) : undefined;
      if (waiting && typeof message.id === "number") {
        this.#pending.delete(message.id);
        waiting(message);
      }
    }
  }

  request(method: string, params: unknown): Promise<Record<string, unknown>> {
    const id = this.#next++;
    return new Promise((resolveReply) => {
      this.#pending.set(id, resolveReply);
      this.#write({ jsonrpc: "2.0", id, method, params });
    });
  }

  /** A notification to the sidecar. */
  notify(method: string, params: unknown): void {
    this.#write({ jsonrpc: "2.0", method, params });
  }

  #write(message: unknown): void {
    const body = Buffer.from(JSON.stringify(message));
    this.#child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
    this.#child.stdin.write(body);
  }

  stop(): void {
    this.#child.kill();
  }
}

/** One answer of the fake GitHub: the first route whose needle is in the request's URL or body wins. */
export interface GithubRoute {
  needle: string;
  status: number;
  headers: Record<string, string>;
  /** A string is sent as text, anything else as JSON. */
  body: unknown;
}

/**
 * What Croft's `secrets` and `http.request` do for the sidecar, with a GitHub that knows a few tokens. Nothing here
 * touches the network or the real keychain.
 */
export interface FakeGithub {
  /** The keychain's entries by name. */
  vault: Map<string, string>;
  /** The tokens GitHub accepts, with the login each belongs to. */
  tokens: Map<string, string>;
  /** Answers besides `GET /user`; replace the array to change them. */
  routes: GithubRoute[];
  /** `url body` of every request the sidecar had Croft make, with the token left out. */
  requests: string[];
}

export interface Host {
  /** A page with the pull requests view alone. */
  pullsUrl: string;
  /** A page with the pull request view alone; `?uri=` is handed to it as `openers.handle`. */
  pullUrl: string;
  /** A page with the issues list alone, and one with the issue view alone. */
  issuesUrl: string;
  historyUrl: string;
  reflogUrl: string;
  compareUrl: string;
  issueUrl: string;
  workUrl: string;
  github: FakeGithub;
  url: string;
  /** A page with the graph view alone, in a frame that is 1000 by 600. */
  companionUrl: string;
  graphUrl: string;
  /** Makes the next call of `method` fail with a git error, once. */
  failNext(method: string): void;
  /** Every method the view called on the sidecar, in order. */
  calls: string[];
  /** Every answer the sidecar gave, as text: a test checks that no secret is in any of them. */
  replies: string[];
  /** Every request or notification the sidecar sent the host, in order. */
  hostCalls: string[];
  /** The status bar items the sidecar shows by `ui.statusItem`, by id (a hidden one is gone). */
  statusItems(): Record<string, { text: string; tooltip: string }>;
  /** The dock badge the sidecar sets by `ui.badge`: the count, or null when it is clear. */
  badge(): number | null;
  /** What Croft's file watcher does: tells the sidecar these paths (relative to the project) changed. */
  fsChanged(paths: string[], project?: string): void;
  /** The user selects a tab of another project: the host's `project.activated`. */
  projectActivated(id: string): void;
  close(): Promise<void>;
}

const TYPES: Record<string, string> = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".map": "application/json",
};
const PROJECT = "croft://local/p/";

const PAGE = `<!doctype html>
<meta charset="utf-8">
<title>Graft test host</title>
<style>
  html,body{margin:0;height:100%} body{display:flex}
  iframe{border:0;height:100%} #changes{width:340px;flex:none;border-right:1px solid #888} #diff{flex:1}
  #diff[hidden]{display:none}
</style>
<iframe id="changes" title="changes" sandbox="allow-scripts" src="/view/index.html"></iframe>
<iframe id="diff" title="diff" sandbox="allow-scripts" hidden></iframe>
<script>
  const changes = document.getElementById("changes");
  const diff = document.getElementById("diff");
  const send = (frame, message) => frame.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, "*");
  // What the host does for \`openers.open\`: show the diff view and hand it the URI (\`openers.handle\`).
  let pending = null;
  window.opened = [];
  function openDiff(uri) {
    pending = uri;
    if (diff.hidden) {
      diff.hidden = false;
      diff.src = "/diff/index.html";
    } else {
      send(diff, { id: "open-" + Date.now(), method: "openers.handle", params: { uris: [uri], openerId: "diff", reason: "open" } });
    }
  }
  // What a caller does with \`openers.open\` (Farmhand's Outputs and its "Review in Graft"): the host picks Graft's opener.
  window.openUri = (uri) => {
    if (new URL(uri).searchParams.has("review")) {
      send(changes, { id: "review-" + Date.now(), method: "openers.handle", params: { uris: [uri], openerId: "review", viewId: "changes", reason: "open" } });
    } else {
      openDiff(uri);
    }
  };
  window.addEventListener("message", async (event) => {
    const frame = event.source === changes.contentWindow ? changes : event.source === diff.contentWindow ? diff : null;
    if (!frame) return;
    const { id, method, params } = event.data;
    if (typeof method !== "string" || id === undefined) return;
    if (method === "projects.active") return send(frame, { id, result: { project: (await window.sidecarCall("host.active")).result } });
    if (method === "openers.open") { window.opened.push(params); if (!params.uri.endsWith("=open")) openDiff(params.uri); return send(frame, { id, result: { opened: true, sproutId: "srctool.graft" } }); }
    if (method === "events.subscribe") {
      await window.sidecarCall("host.subscribe", { topic: params.topic });
      (frame.topics ||= new Set()).add(params.topic);
      return send(frame, { id, result: null });
    }
    if (method === "sidecar.call") {
      const reply = await window.sidecarCall(params.method, params.params);
      return send(frame, reply.ok ? { id, result: reply.result } : { id, error: reply.error });
    }
    send(frame, { id, error: { code: -32601, message: "Method not found: " + method } });
  });
  // The host delivers a published event to every frame that subscribed to its topic.
  setInterval(async () => {
    const reply = await window.sidecarCall("host.events");
    for (const { topic, payload } of reply.result || []) {
      for (const frame of [changes, diff]) {
        if (frame.topics && frame.topics.has(topic)) send(frame, { method: "events.event", params: { topic, payload } });
      }
    }
  }, 100);
  for (const frame of [changes, diff]) {
    frame.addEventListener("load", () => {
      if (!frame.src) return;
      send(frame, { id: 1, method: "initialize", params: { sprout: "srctool.graft" } });
      send(frame, { method: "initialized" });
      if (frame === diff && pending) send(diff, { id: "open-first", method: "openers.handle", params: { uris: [pending], openerId: "diff", reason: "open" } });
    });
  }
</script>`;

// A GitHub view alone: a list, or one pull request or issue (opened with `?uri=`). `openers.open` is recorded in `window.opened`, as the host would hand it to an opener.
type HostingView = "pulls" | "pull" | "issues" | "issue" | "history" | "reflog" | "compare" | "work";
const hostingPage = (view: HostingView) => `<!doctype html>
<meta charset="utf-8">
<title>Graft test host: ${view}</title>
<style>html,body{margin:0;height:100%} iframe{border:0;width:1000px;height:600px}</style>
<iframe id="view" title="${view}" sandbox="allow-scripts" src="/${view}/index.html"></iframe>
<script>
  const frame = document.getElementById("view");
  const uri = new URLSearchParams(location.search).get("uri");
  window.opened = [];
  const send = (message) => frame.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, "*");
  const topics = new Set();
  window.addEventListener("message", async (event) => {
    if (event.source !== frame.contentWindow) return;
    const { id, method, params, result } = event.data;
    if (id === 2 && typeof method !== "string") window.handled = result;
    if (typeof method !== "string" || id === undefined) return;
    if (method === "projects.active") return send({ id, result: { project: (await window.sidecarCall("host.active")).result } });
    if (method === "events.subscribe") {
      await window.sidecarCall("host.subscribe", { topic: params.topic });
      topics.add(params.topic);
      return send({ id, result: null });
    }
    if (method === "openers.open") { window.opened.push(params); return send({ id, result: { opened: true, sproutId: "srctool.graft" } }); }
    if (method === "sidecar.call") {
      const reply = await window.sidecarCall(params.method, params.params);
      return send(reply.ok ? { id, result: reply.result } : { id, error: reply.error });
    }
    send({ id, error: { code: -32601, message: "Method not found: " + method } });
  });
  setInterval(async () => {
    const reply = await window.sidecarCall("host.events");
    for (const { topic, payload } of reply.result || []) {
      if (topics.has(topic)) send({ method: "events.event", params: { topic, payload } });
    }
  }, 100);
  frame.addEventListener("load", () => {
    send({ id: 1, method: "initialize", params: { sprout: "srctool.graft" } });
    send({ method: "initialized" });
    if (uri) send({ id: 2, method: "openers.handle", params: { uris: [uri], openerId: "${view}", reason: "open" } });
  });
</script>`;

/** The changes panel as a companion beside another sprout: like Croft, it gets no published events. */
const COMPANION_PAGE = PAGE.replace('src="/view/index.html"', 'src="/view/companion.html"').replace(
  "if (frame.topics && frame.topics.has(topic))",
  "if (frame !== changes && frame.topics && frame.topics.has(topic))",
);

// The graph view alone, with the host calls it makes: the active project, event subscription and the sidecar.
const GRAPH_PAGE = `<!doctype html>
<meta charset="utf-8">
<title>Graft test host: graph</title>
<style>html,body{margin:0;height:100%} iframe{border:0;width:1000px;height:600px}</style>
<iframe id="graph" title="graph" sandbox="allow-scripts" src="/graph/index.html"></iframe>
<script>
  const graph = document.getElementById("graph");
  const send = (message) => graph.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, "*");
  const topics = new Set();
  window.addEventListener("message", async (event) => {
    if (event.source !== graph.contentWindow) return;
    const { id, method, params } = event.data;
    if (typeof method !== "string" || id === undefined) return;
    if (method === "projects.active") return send({ id, result: { project: (await window.sidecarCall("host.active")).result } });
    if (method === "events.subscribe") {
      await window.sidecarCall("host.subscribe", { topic: params.topic });
      topics.add(params.topic);
      return send({ id, result: null });
    }
    if (method === "sidecar.call") {
      const reply = await window.sidecarCall(params.method, params.params);
      return send(reply.ok ? { id, result: reply.result } : { id, error: reply.error });
    }
    send({ id, error: { code: -32601, message: "Method not found: " + method } });
  });
  setInterval(async () => {
    const reply = await window.sidecarCall("host.events");
    for (const { topic, payload } of reply.result || []) {
      if (topics.has(topic)) send({ method: "events.event", params: { topic, payload } });
    }
  }, 100);
  graph.addEventListener("load", () => {
    send({ id: 1, method: "initialize", params: { sprout: "srctool.graft" } });
    send({ method: "initialized" });
  });
</script>`;

/** `http.request` for the sidecar: `GET /user` by token, else the first route that matches. */
function fakeGithub(github: FakeGithub, params: Record<string, unknown>): { result: unknown } {
  const url = String(params.url);
  const headers = (params.headers ?? {}) as Record<string, string>;
  const body = (params.body as { data?: string } | undefined)?.data;
  const sent = body ? Buffer.from(body, "base64").toString("utf8") : "";
  const token = /^Bearer (.+)$/.exec(headers.Authorization ?? "")?.[1] ?? "";
  github.requests.push(`${url} ${sent}`);
  const login = github.tokens.get(token);
  let status = 200;
  let extra: Record<string, string> = {};
  let payload: unknown;
  if (url.endsWith("/user")) {
    if (login) payload = { login, avatar_url: "https://avatars.example/u/1", id: 1 };
    else {
      status = 401;
      payload = { message: "Bad credentials" };
    }
  } else if (!login) {
    status = 401;
    payload = { message: "Bad credentials" };
  } else if (/\/repos\/srctool\/graft$/.test(url)) {
    payload = { full_name: "srctool/graft", default_branch: "main" };
  } else {
    const route = github.routes.find((r) => url.includes(r.needle) || sent.includes(r.needle));
    if (!route) throw new Error(`no fake GitHub route for ${url} ${sent.slice(0, 200)}`);
    status = route.status;
    extra = route.headers;
    payload = route.body;
  }
  const data = typeof payload === "string" ? payload : JSON.stringify(payload);
  return {
    result: {
      status,
      headers: { "content-type": "application/json", ...extra },
      body: { data, encoding: "utf8" },
    },
  };
}

/**
 * `others` are more projects the user can switch to, by project id: `host.projectActivated("q")` selects the one
 * whose repository is `others.q`, and the views then see `croft://local/q/` as the project root.
 */
export async function startHost(
  repo: Repo,
  others: Record<string, Repo> = {},
): Promise<Host & { sidecarCall(method: string, params: unknown): Promise<Reply> }> {
  const sidecar = new SidecarProcess(sandboxEnv(repo.home));
  await sidecar.request("initialize", { protocolVersion: "0.1" });
  const failing = new Set<string>();
  const calls: string[] = [];
  // The folders behind the projects the host knows, by root; the active project is the selected tab's.
  const folders = new Map<string, string>([[PROJECT, repo.dir]]);
  for (const [id, other] of Object.entries(others)) folders.set(`croft://local/${id}/`, other.dir);
  let active = "p";
  const replies: string[] = [];

  // What Croft does for a sidecar: place the project's folder (`fs.localPath`), accept a watch, and hand the
  // events the sidecar publishes to the views that subscribed.
  const hostCalls: string[] = [];
  const queued: { topic: string; payload: unknown }[] = [];
  const subscribed = new Set<string>();
  const items: Record<string, { text: string; tooltip: string }> = {};
  let badge: number | null = null;
  const github: FakeGithub = { vault: new Map(), tokens: new Map(), routes: [], requests: [] };
  sidecar.onFromSidecar = (message) => {
    const method = message.method as string;
    const params = (message.params ?? {}) as Record<string, unknown>;
    hostCalls.push(method);
    if (method === "fs.localPath") {
      // Croft places any folder under a project's address, a submodule's included.
      const uri = String(params.uri);
      const [root, folder] = [...folders].find(([r]) => uri === r || uri.startsWith(r)) ?? [];
      const path =
        root === undefined || folder === undefined
          ? undefined
          : join(folder, ...uri.slice(root.length).split("/").map(decodeURIComponent));
      return path !== undefined ? { result: { path } } : { error: { code: -32002, message: "No such project." } };
    }
    if (method === "fs.watch") return { result: { watchId: `w:${String(params.uri)}` } };
    if (method === "ui.statusItem") {
      const id = String(params.id);
      if (params.hidden === true) delete items[id];
      else items[id] = { text: String(params.text ?? ""), tooltip: String(params.tooltip ?? "") };
    }
    if (method === "secrets.get") return { result: { value: github.vault.get(String(params.name)) ?? null } };
    if (method === "secrets.set") {
      github.vault.set(String(params.name), String(params.value));
      return { result: null };
    }
    if (method === "secrets.delete") {
      github.vault.delete(String(params.name));
      return { result: null };
    }
    if (method === "http.request") return fakeGithub(github, params);
    if (method === "ui.badge") badge = typeof params.count === "number" ? params.count : null;
    if (method === "events.publish") {
      // Croft lets a sprout publish only topics that start with its id.
      if (!String(params.topic).startsWith("srctool.graft.")) {
        return { error: { code: -32000, message: 'Topics of srctool.graft start with "srctool.graft.".' } };
      }
      queued.push({ topic: String(params.topic), payload: params.payload });
    }
    return { result: null };
  };

  const sidecarCall = async (method: string, params: unknown): Promise<Reply> => {
    // The page asks for the events that arrived since it last asked, and delivers them to its frames.
    if (method === "host.events") return { ok: true, result: queued.splice(0) };
    if (method === "host.active") return { ok: true, result: { id: active, name: active } };
    if (method === "host.projects") {
      const ids = [...folders.keys()].map((root) => /local\/([^/]+)\//.exec(root)?.[1] ?? "");
      return { ok: true, result: ids.map((id) => ({ id, name: id })) };
    }
    if (method === "host.subscribe") {
      subscribed.add(String((params as { topic: string }).topic));
      return { ok: true, result: null };
    }
    calls.push(method);
    if (failing.delete(method)) {
      return {
        ok: false,
        error: {
          code: -32019,
          message: "Git couldn't read the status.",
          data: { code: "GIT-X-RUN-FAIL", detail: "git status exited with code 128" },
        },
      };
    }
    const reply = await sidecar.request(method, params);
    replies.push(JSON.stringify(reply));
    return reply.error ? { ok: false, error: reply.error as Reply["error"] } : { ok: true, result: reply.result };
  };

  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://localhost");
    // The frame is sandboxed, so its origin is opaque and every script and style it loads needs CORS.
    res.setHeader("Access-Control-Allow-Origin", "*");
    if (
      url.pathname === "/" ||
      url.pathname === "/companion-host" ||
      url.pathname === "/graph-host" ||
      url.pathname === "/pulls-host" ||
      url.pathname === "/pull-host" ||
      url.pathname === "/issues-host" ||
      url.pathname === "/issue-host" ||
      url.pathname === "/work-host" ||
      url.pathname === "/history-host" ||
      url.pathname === "/reflog-host" ||
      url.pathname === "/compare-host"
    ) {
      res.setHeader("Content-Type", "text/html");
      res.end(
        url.pathname === "/"
          ? PAGE
          : url.pathname === "/companion-host"
            ? COMPANION_PAGE
            : url.pathname === "/graph-host"
              ? GRAPH_PAGE
              : hostingPage(url.pathname.slice(1, -"-host".length) as HostingView),
      );
      return;
    }
    // `shell.ts` asks for a view by the path `sprout.toml` names, `/views/<name>/dist/<file>`.
    const built = /^\/views\/[a-z-]+\/dist\//.exec(url.pathname)?.[0];
    const prefix = built ?? Object.keys(VIEWS).find((p) => url.pathname.startsWith(p));
    const dist = built ? join(REPO_ROOT, built.slice(1, -1)) : prefix ? VIEWS[prefix] : undefined;
    const file = dist && prefix ? join(dist, normalize(url.pathname.slice(prefix.length))) : "";
    if (!dist || !file.startsWith(dist + sep) || !existsSync(file)) {
      res.statusCode = 404;
      res.end("not found");
      return;
    }
    res.setHeader("Content-Type", TYPES[extname(file)] ?? "application/octet-stream");
    res.end(readFileSync(file));
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;

  return {
    url: `http://127.0.0.1:${port}/`,
    companionUrl: `http://127.0.0.1:${port}/companion-host`,
    graphUrl: `http://127.0.0.1:${port}/graph-host`,
    pullsUrl: `http://127.0.0.1:${port}/pulls-host`,
    pullUrl: `http://127.0.0.1:${port}/pull-host`,
    issuesUrl: `http://127.0.0.1:${port}/issues-host`,
    issueUrl: `http://127.0.0.1:${port}/issue-host`,
    workUrl: `http://127.0.0.1:${port}/work-host`,
    historyUrl: `http://127.0.0.1:${port}/history-host`,
    reflogUrl: `http://127.0.0.1:${port}/reflog-host`,
    compareUrl: `http://127.0.0.1:${port}/compare-host`,
    github,
    calls,
    replies,
    hostCalls,
    statusItems: () => ({ ...items }),
    badge: () => badge,
    fsChanged: (paths, project = "p") => {
      const root = `croft://local/${project}/`;
      const uris = paths.map((p) => root + p);
      sidecar.notify("fs.changed", { watchId: `w:${root}`, root, paths: uris, kind: "modified" });
      // The views hear it too, as the host's own `fs.changed` topic.
      queued.push({ topic: "fs.changed", payload: { root, paths: uris, kind: "modified" } });
    },
    projectActivated: (id) => {
      active = id;
      queued.push({ topic: "project.activated", payload: { id, name: id } });
    },
    failNext: (method) => failing.add(method),
    sidecarCall,
    close: () =>
      new Promise<void>((done) => {
        sidecar.stop();
        server.close(() => done());
      }),
  };
}
