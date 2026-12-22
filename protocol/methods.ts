// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The S1 methods and events between Graft's views and `graft-sidecar` (Sidecar Protocol note).
 *
 * `schema/s1.json` is the definition; this file is the TypeScript view of it. `scripts/check.py` and a test in
 * `graft-sidecar` fail when a method or event is in one and not the other, and the test validates the sidecar's
 * real answers against the schema.
 *
 * Paths are relative to the root with `/` separators. A path that is not valid UTF-8 comes with `pathB64` (its
 * exact bytes, base64) and `path` is then a readable stand-in that must not be sent back; send `pathB64`.
 * Requests give `path` or `pathB64`; `pathB64` wins.
 */

/**
 * A project root: a `croft://local/<project>/` URI (the sidecar asks the host for its folder with `fs.localPath`), a
 * `file://` URI or a path. Events name the root the way `graft.open` was given it.
 */
export type Root = string;

/** A path as it travels: `pathB64` appears only when the bytes are not UTF-8. */
export interface WirePath {
  path: string;
  pathB64?: string;
}

/** A path in a request. */
export interface PathRef {
  path?: string;
  pathB64?: string;
}

export interface Snapshot {
  head: string | null;
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  upstreamGone: boolean;
  operation: "merge" | "rebase" | "cherryPick" | "revert" | "bisect" | null;
  /** Rises when HEAD, a ref, the counts or the operation change. */
  refsVersion: number;
  /** Rises when the list of changed files changes. */
  statusVersion: number;
}

// ------------------------------------------------------------------ session

export interface RootParams {
  root: Root;
}
export type EmptyResult = Record<string, never>;

export interface OpenResult {
  sessionId: string;
  isRepo: boolean;
  gitVersion: string;
  snapshot: Snapshot | null;
}

// ------------------------------------------------------------- changes, commit

export interface StatusParams {
  root: Root;
  includeSubmodules?: boolean;
}

export type ChangeKind = "modified" | "typeChanged" | "added" | "deleted" | "renamed" | "copied";
export type ConflictKind =
  | "bothModified"
  | "bothAdded"
  | "bothDeleted"
  | "addedByUs"
  | "addedByThem"
  | "deletedByUs"
  | "deletedByThem";

export interface FileChange extends WirePath {
  renamedFrom?: string;
  renamedFromB64?: string;
  /** How the index differs from HEAD; null when nothing is staged for the path. */
  index: ChangeKind | null;
  /** How the working tree differs from the index. */
  worktree: ChangeKind | null;
  untracked: boolean;
  conflict: ConflictKind | null;
  submodule: { commitChanged: boolean; trackedModified: boolean; untracked: boolean } | null;
}

export interface StatusGroup {
  /** The working copy's folder under the root; empty for the repository itself, else a submodule. */
  root: string;
  rootB64?: string;
  files: FileChange[];
}

export interface StatusResult {
  groups: StatusGroup[];
  statusVersion: number;
}

export interface DiffParams extends PathRef {
  root: Root;
  /** `index`: what is staged (HEAD against the index). `worktree`: what is not (index against files). */
  side: "index" | "worktree" | { commit: string };
  /** Context lines, default 3. Pass the same value to `graft.stage` so hunk and line ids match. */
  context?: number;
}

export interface FileParams extends PathRef {
  root: Root;
  /** The same sides as `graft.diff`: the file as it is on disk, as staged, or in a commit. */
  side: "index" | "worktree" | { commit: string };
}

/**
 * A file's text. Errors say why there is none: `GIT-R-FILE-NOTFOUND` (-32002), and `GRAFT-S-FILE-NOTAFILE`,
 * `GRAFT-S-FILE-NOTTEXT` and `GRAFT-S-FILE-TOOLARGE` (-32021, with `data.size` and `data.limit`, over 8 MiB).
 */
export interface FileResult {
  /** UTF-8, without a byte-order mark. */
  text: string;
  /** Bytes on that side. */
  size: number;
}

export interface DiffLine {
  /** Present on added and removed lines; the id to stage that line. */
  id: string | null;
  kind: "context" | "added" | "removed";
  oldNo: number | null;
  newNo: number | null;
  text: string;
  noNewline: boolean;
}

export interface Hunk {
  id: string;
  header: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  section: string;
  lines: DiffLine[];
}

export interface DiffResult {
  hunks: Hunk[];
  binary: boolean;
  /** Over 20,000 lines: the hunks are left out. */
  tooLarge: boolean;
}

export interface SelectionItem extends PathRef {
  /** Hunk ids; with neither list the whole file moves. */
  hunks?: string[];
  /** Line ids. */
  lines?: string[];
}

export interface StageParams {
  root: Root;
  selection: SelectionItem[];
  context?: number;
}
export interface StageResult {
  statusVersion: number;
}

export interface CommitParams {
  root: Root;
  message?: string;
  amend?: boolean;
  signoff?: boolean;
  noVerify?: boolean;
  /** Fingerprints of findings the user chose to allow. */
  allow?: string[];
}
export interface CommitResult {
  commit: string;
}

export interface Finding extends WirePath {
  rule: string;
  check: "secrets" | "sensitiveFiles" | "largeFiles" | "conflictMarkers" | "caseCollisions";
  severity: "warn" | "block";
  line: number | null;
  masked: string | null;
  message: string;
  fingerprint: string;
}

export interface GuardParams {
  root: Root;
  scope?: "staged";
  allow?: string[];
}
export interface GuardResult {
  findings: Finding[];
  blocks: boolean;
}

// ------------------------------------------------------------- sync, branches

/** The `value` of `$/progress` while a fetch, pull or push runs and the request gave a `progressToken`. */
export interface Progress {
  phase: string;
  remote: boolean;
  percent: number | null;
  done: number | null;
  total: number | null;
  detail: string;
  finished: boolean;
}

export interface FetchParams {
  root: Root;
  /** One remote; all of them when left out. Always prunes. */
  remote?: string;
  submodules?: boolean;
  progressToken?: string | number;
}
export interface FetchResult {
  /** Refs that moved, appeared or were pruned. */
  updated: string[];
}

export interface PullParams {
  root: Root;
  mode?: "merge" | "rebase" | "ffOnly";
  autoStash?: boolean;
  progressToken?: string | number;
}
export interface PullResult {
  result: "upToDate" | "fastForward" | "merged" | "rebased" | "conflicts";
}

export interface PushParams {
  root: Root;
  /** The branch's own remote, else `origin`. */
  remote?: string;
  /** The current branch when left out. */
  branch?: string;
  setUpstream?: boolean;
  /** `--force-with-lease --force-if-includes`; there is no plain force. */
  forceWithLease?: boolean;
  progressToken?: string | number;
}
export interface PushResult {
  pushed: boolean;
  remote: string;
}

export interface Branch {
  name: string;
  fullRef: string;
  id: string;
  current: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  upstreamGone: boolean;
  tipTime: number;
  worktree: string | null;
}
export interface BranchesResult {
  recent: string[];
  local: Branch[];
  remote: Branch[];
}

export interface CheckoutParams {
  root: Root;
  /** A local branch, or a remote one such as `origin/x` (creates `x` tracking it). */
  ref: string;
  /** Create `ref` as a new branch starting here, and switch to it. */
  createFrom?: string;
}
export interface CheckoutResult {
  snapshot: Snapshot;
}

// ---------------------------------------------------------------------- graph

export interface GraphParams {
  root: Root;
  /** The first row of the window. */
  from?: number;
  count: number;
  filter?: {
    /** Only what these refs reach (solo). */
    refs?: string[];
    /** Every ref except these. */
    hidden?: string[];
  };
}

export interface RefLabel {
  name: string;
  kind: "local" | "remote" | "tag";
  current: boolean;
}

/** A line touching the row's node: from the top of the row into the node, or from the node to the bottom. */
export interface Edge {
  kind: "top" | "bottom";
  from: number;
  to: number;
  color: number;
}

/** A line passing straight through `lane` on rows `first..=last`; it may start above the window. */
export interface Run {
  lane: number;
  first: number;
  last: number;
  color: number;
}

export interface GraphRow {
  index: number;
  hash: string;
  parents: string[];
  lane: number;
  color: number;
  /** Lanes the row spans. */
  width: number;
  edges: Edge[];
  refs: RefLabel[];
  subject: string;
  author: { name: string; email: string; type: "person" | "aiAssisted" | "bot" };
  authorTime: number;
  committer: string;
  committerTime: number;
}

export interface GraphResult {
  rows: GraphRow[];
  runs: Run[];
  total: number;
  complete: boolean;
}

export interface DetailsParams {
  root: Root;
  hash: string;
}

export interface Signature {
  name: string;
  email: string;
  time: number;
  offsetMinutes: number;
}

export interface CommitFile extends WirePath {
  oldPath?: string;
  oldPathB64?: string;
  status: "added" | "copied" | "deleted" | "modified" | "renamed" | "typeChanged" | "unmerged" | "unknown";
  additions: number | null;
  deletions: number | null;
  binary: boolean;
  submodule: boolean;
}

export interface DetailsResult {
  id: string;
  parents: string[];
  author: Signature;
  committer: Signature;
  signature:
    | "none"
    | "good"
    | "goodUnknownValidity"
    | "expiredSignature"
    | "expiredKey"
    | "revokedKey"
    | "bad"
    | "cannotCheck";
  trailers: { key: string; value: string }[];
  subject: string;
  /** The whole message, subject first. */
  message: string;
  files: CommitFile[];
}

// ----------------------------------------------------------- the hosting account

/**
 * Who is signed in to GitHub. The token is never here: it lives in Croft's keychain (`secrets`, "github-token")
 * and in the sidecar's memory, and no method, event or error returns it.
 */
export interface HostingAccount {
  signedIn: boolean;
  login: string | null;
  avatarUrl: string | null;
  /** A token is stored but GitHub refuses it (revoked or expired): the account is signed out until a new one. */
  tokenRejected: boolean;
  /** The GitHub CLI is installed and signed in to github.com, so `signIn { source: "gh" }` can take its token. */
  ghAvailable: boolean;
}

/**
 * A personal access token the user typed, or `source: "gh"` for the GitHub CLI's. Errors (-32030): `GRAFT-S-HOSTING-`
 * `BADTOKEN` (not a token's shape, or GitHub refuses it), `NETWORK`, `DENIED` (Croft did not allow
 * api.github.com), `NOKEYCHAIN`, `NOGH`, `GITHUB` (another status, in `data.status`).
 */
export interface SignInParams {
  token?: string;
  source?: "gh";
}

// -------------------------------------------------------------- the registry

/** Every method: its parameters and its result. */
export interface GraftMethods {
  "graft.open": { params: RootParams; result: OpenResult };
  "graft.close": { params: RootParams; result: EmptyResult };
  "graft.activate": { params: RootParams; result: EmptyResult };
  "graft.snapshot": { params: RootParams; result: Snapshot };
  "graft.status": { params: StatusParams; result: StatusResult };
  "graft.diff": { params: DiffParams; result: DiffResult };
  "graft.file": { params: FileParams; result: FileResult };
  "graft.stage": { params: StageParams; result: StageResult };
  "graft.unstage": { params: StageParams; result: StageResult };
  "graft.commit": { params: CommitParams; result: CommitResult };
  "graft.guardCheck": { params: GuardParams; result: GuardResult };
  "graft.fetch": { params: FetchParams; result: FetchResult };
  "graft.pull": { params: PullParams; result: PullResult };
  "graft.push": { params: PushParams; result: PushResult };
  "graft.branches": { params: RootParams; result: BranchesResult };
  "graft.checkout": { params: CheckoutParams; result: CheckoutResult };
  "graft.graph": { params: GraphParams; result: GraphResult };
  "graft.commit.details": { params: DetailsParams; result: DetailsResult };
  "graft.hosting.account": { params: EmptyResult; result: HostingAccount };
  "graft.hosting.signIn": { params: SignInParams; result: HostingAccount };
  "graft.hosting.signOut": { params: EmptyResult; result: HostingAccount };
}

/**
 * What the sidecar sends. `srctool.graft.*` events leave as `events.publish { topic, payload }` requests to the
 * host (Croft allows a sprout only topics that start with its id), which hands them to the sprout's views that
 * subscribed to the topic as `events.event`; `$/progress` is a plain notification.
 */
export interface GraftEvents {
  /** HEAD, refs, the operation or the counts changed. */
  "srctool.graft.snapshotChanged": Snapshot & { root: Root };
  /** The list of changed files changed: read `graft.status` again. */
  "srctool.graft.statusChanged": { root: Root; statusVersion: number };
  /** The account signed in or out: read `graft.hosting.account` again. */
  "srctool.graft.hostingChanged": { signedIn: boolean; login: string | null };
  "$/progress": { token: string | number; value: Progress };
}

export const METHODS = [
  "graft.open",
  "graft.close",
  "graft.activate",
  "graft.snapshot",
  "graft.status",
  "graft.diff",
  "graft.file",
  "graft.stage",
  "graft.unstage",
  "graft.commit",
  "graft.guardCheck",
  "graft.fetch",
  "graft.pull",
  "graft.push",
  "graft.branches",
  "graft.checkout",
  "graft.graph",
  "graft.commit.details",
  "graft.hosting.account",
  "graft.hosting.signIn",
  "graft.hosting.signOut",
] as const satisfies readonly (keyof GraftMethods)[];

export const EVENTS = [
  "srctool.graft.snapshotChanged",
  "srctool.graft.statusChanged",
  "srctool.graft.hostingChanged",
] as const satisfies readonly (keyof GraftEvents)[];

/** JSON-RPC `error.code` values, with the `data.code` each carries (see `graft-sidecar/src/error.rs`). */
export const ERRORS = {
  cancelled: -32001,
  notFound: -32002,
  conflict: -32003,
  /** Croft could not place a `croft://` root (`GRAFT-S-ROOT-UNRESOLVED`). */
  notAvailable: -32004,
  guardBlocked: -32010,
  pushRejected: -32011,
  dirtyWorktree: -32012,
  authFailed: -32013,
  notFastForward: -32014,
  invalidName: -32015,
  nothingToCommit: -32016,
  cannotStageInParts: -32017,
  inOtherWorktree: -32018,
  gitFailed: -32019,
  gitUnavailable: -32020,
} as const;

export interface ErrorData {
  /** `MODULE-LAYER-FUNCTION-TYPE`, such as `GIT-R-PUSH-REJ`. */
  code: string;
  /** For logs and "Show output": argv, exit code and redacted stderr. */
  detail?: unknown;
  /** With `ERRORS.guardBlocked`. */
  findings?: Finding[];
  /** With `GRAFT-S-HOSTING-GITHUB`: the HTTP status GitHub answered with. */
  status?: number;
  /** With `GRAFT-S-HOSTING-RATELIMIT`: when the allowance renews, in seconds since 1970. */
  resetsAt?: number;
  /** With `GRAFT-S-HOSTING-FORBIDDEN`: the organisation needs the token authorised for single sign-on. */
  sso?: boolean;
  /** With `ERRORS.pushRejected`. */
  rejections?: {
    localRef: string;
    remoteRef: string;
    kind: "nonFastForward" | "staleLease" | "remoteUpdated" | "tagExists" | "remoteRejected" | "other";
    reason: string;
  }[];
}
