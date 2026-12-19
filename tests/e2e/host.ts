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
  const git = (...args: string[]) => execFileSync("git", args, { cwd: dir, env, encoding: "utf8" });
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

  constructor(env: NodeJS.ProcessEnv) {
    if (!existsSync(SIDECAR))
      throw new Error(`The sidecar is not built: run \`cargo build -p graft-sidecar\` (looked for ${SIDECAR}).`);
    this.#child = spawn(SIDECAR, [], { env, stdio: ["pipe", "pipe", "pipe"] });
    this.#child.stdout.on("data", (chunk: Buffer) => this.#read(chunk));
    this.#child.stderr.on("data", () => {});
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
      const waiting = typeof message.id === "number" ? this.#pending.get(message.id) : undefined;
      if (waiting && typeof message.id === "number") {
        this.#pending.delete(message.id);
        waiting(message);
      }
    }
  }

  request(method: string, params: unknown): Promise<Record<string, unknown>> {
    const id = this.#next++;
    const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    return new Promise((resolveReply) => {
      this.#pending.set(id, resolveReply);
      this.#child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
      this.#child.stdin.write(body);
    });
  }

  stop(): void {
    this.#child.kill();
  }
}

export interface Host {
  url: string;
  /** Makes the next call of `method` fail with a git error, once. */
  failNext(method: string): void;
  /** Every method the view called on the sidecar, in order. */
  calls: string[];
  /** Every answer the sidecar gave, as text: a test checks that no secret is in any of them. */
  replies: string[];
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
  function openDiff(uri) {
    pending = uri;
    if (diff.hidden) {
      diff.hidden = false;
      diff.src = "/diff/index.html";
    } else {
      send(diff, { id: "open-" + Date.now(), method: "openers.handle", params: { uris: [uri], openerId: "diff", reason: "open" } });
    }
  }
  window.addEventListener("message", async (event) => {
    const frame = event.source === changes.contentWindow ? changes : event.source === diff.contentWindow ? diff : null;
    if (!frame) return;
    const { id, method, params } = event.data;
    if (typeof method !== "string" || id === undefined) return;
    if (method === "projects.active") return send(frame, { id, result: { project: { id: "p", name: "demo" } } });
    if (method === "openers.open") { openDiff(params.uri); return send(frame, { id, result: { opened: true, sproutId: "srctool.graft" } }); }
    if (method === "sidecar.call") {
      const reply = await window.sidecarCall(params.method, params.params);
      return send(frame, reply.ok ? { id, result: reply.result } : { id, error: reply.error });
    }
    send(frame, { id, error: { code: -32601, message: "Method not found: " + method } });
  });
  for (const frame of [changes, diff]) {
    frame.addEventListener("load", () => {
      if (!frame.src) return;
      send(frame, { id: 1, method: "initialize", params: { sprout: "srctool.graft" } });
      send(frame, { method: "initialized" });
      if (frame === diff && pending) send(diff, { id: "open-first", method: "openers.handle", params: { uris: [pending], openerId: "diff", reason: "open" } });
    });
  }
</script>`;

export async function startHost(
  repo: Repo,
): Promise<Host & { sidecarCall(method: string, params: unknown): Promise<Reply> }> {
  const sidecar = new SidecarProcess(sandboxEnv(repo.home));
  await sidecar.request("initialize", { protocolVersion: "0.1" });
  const failing = new Set<string>();
  const calls: string[] = [];
  const replies: string[] = [];

  const toFolder = (root: unknown): unknown =>
    typeof root === "string" && root.startsWith(PROJECT)
      ? join(repo.dir, decodeURIComponent(root.slice(PROJECT.length)))
      : root;

  const sidecarCall = async (method: string, params: unknown): Promise<Reply> => {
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
    const mapped = { ...(params as Record<string, unknown>), root: toFolder((params as { root?: unknown }).root) };
    const reply = await sidecar.request(method, mapped);
    replies.push(JSON.stringify(reply));
    return reply.error ? { ok: false, error: reply.error as Reply["error"] } : { ok: true, result: reply.result };
  };

  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://localhost");
    // The frame is sandboxed, so its origin is opaque and every script and style it loads needs CORS.
    res.setHeader("Access-Control-Allow-Origin", "*");
    if (url.pathname === "/") {
      res.setHeader("Content-Type", "text/html");
      res.end(PAGE);
      return;
    }
    const prefix = Object.keys(VIEWS).find((p) => url.pathname.startsWith(p));
    const dist = prefix ? VIEWS[prefix] : undefined;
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
    calls,
    replies,
    failNext: (method) => failing.add(method),
    sidecarCall,
    close: () =>
      new Promise<void>((done) => {
        sidecar.stop();
        server.close(() => done());
      }),
  };
}
