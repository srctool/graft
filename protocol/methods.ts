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
  operation: "merge" | "rebase" | "cherryPick" | "revert" | "am" | "bisect" | null;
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
  /** The branch checked out, null when detached; with the commit and the counts against its upstream. */
  branch?: string | null;
  head?: string | null;
  ahead?: number | null;
  behind?: number | null;
  files: FileChange[];
}

export interface StatusResult {
  groups: StatusGroup[];
  statusVersion: number;
}

export interface DiffParams extends PathRef {
  root: Root;
  /** `index`: what is staged (HEAD against the index). `worktree`: what is not (index against files). */
  /** `{ since }`: what was committed after that commit, up to `HEAD`. */
  side: "index" | "worktree" | { commit: string } | { since: string };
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

export interface CloneParams {
  url: string;
  /** A full path, or one under `~/`. It does not exist yet, or is empty. */
  folder: string;
  profile?: string;
  options?: { depth?: number; singleBranch?: boolean; submodules?: boolean; blobless?: boolean };
  /** The view's own id for this clone, to stop it with `graft.clone.cancel`. */
  operation?: string;
  /** Progress arrives as `$/progress` with the same value as a `fetch`'s. */
  progressToken?: string | number;
}

export type NoResult = null;

export interface ReposParams {
  /** `croft://` roots, one for each repository. */
  roots: string[];
}

export interface ReposState {
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  upstreamGone: boolean;
  changes: number;
  operation: string | null;
}

export interface ReposRow {
  root: string;
  isRepo: boolean;
  state?: ReposState;
  outcome?: "fetched" | "pulled" | "upToDate" | "skipped" | "failed";
  /** Why it was skipped or failed. */
  reason?: string;
}

export interface ReposResult {
  repos: ReposRow[];
}

export interface HostingReposParams {
  /** Part of a repository's name; with it, `page` is ignored. */
  query?: string;
  page?: number;
}

export interface RepoChoice {
  fullName: string;
  description: string;
  private: boolean;
  cloneUrl: string;
  sshUrl: string;
}

export interface HostingReposResult {
  items: RepoChoice[];
  next: number | null;
  /** The search stopped before the account's last repository. */
  truncated: boolean;
}

export interface CloneCancelParams {
  operation: string;
}

export interface InitParams {
  /** A full path, one under `~/`, or a `croft://` folder. */
  folder: string;
  profile?: string;
  options?: { branch?: string; gitignore?: string; readme?: boolean; firstCommit?: boolean };
}

/** Where the repository now is, as a path on this machine. */
export interface FolderResult {
  folder: string;
}

export type CloneDefaultsParams = Record<string, never>;

export interface CloneDefaults {
  profiles: { id: string; name: string; cloneFolder: string }[];
  gitignores: string[];
}

export interface BlameParams extends PathRef {
  root: Root;
  /** The commit to blame; the file on disk when absent. */
  rev?: string;
}

export interface BlameCommit {
  /** All zeros for lines that are not committed yet. */
  hash: string;
  author: string;
  email: string;
  /** Unix seconds. */
  time: number;
  subject: string;
}

export interface BlameLine {
  /** Index into `commits`. */
  commit: number;
  originalLine: number;
  finalLine: number;
  /** The file's name in that commit. */
  path: string;
  pathB64?: string;
  /** The version before the commit that wrote the line, for "blame before this commit". */
  previous: { hash: string; path: string; pathB64?: string } | null;
  text: string;
}

/** Errors: those of `graft.file`, and `GRAFT-S-FILE-BINARY` (-32021). */
export interface BlameResult {
  commits: BlameCommit[];
  lines: BlameLine[];
}

export interface FileHistoryParams extends PathRef {
  root: Root;
  /** Where the history starts; `HEAD` when absent. */
  rev?: string;
  /** 500 when absent, at most 5000. */
  limit?: number;
}

export interface FileCommit extends BlameCommit {
  /** git's letter: `A`, `M`, `D`, `R`, `C` or `T`. */
  status: string;
  path: string;
  pathB64?: string;
  previousPath: string | null;
  previousPathB64?: string;
}

export interface FileHistoryResult {
  /** Newest first, following renames. */
  commits: FileCommit[];
}

/** An image of the repository (png, jpg, gif, webp, svg), for a rendered Markdown file. */
export interface FileImageResult {
  base64: string;
  mime: string;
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
  scope?: "staged" | "range";
  /** With `scope: "range"`: `A..B`. */
  range?: string;
  allow?: string[];
}
export interface GuardResult {
  findings: Finding[];
  blocks: boolean;
}

// ------------------------------------------------------------- bisect

export interface BisectStartParams {
  root: Root;
  bad: string;
  good: string;
  termOld?: string;
  termNew?: string;
  firstParent?: boolean;
  /** In the current working tree rather than a temporary one. */
  here?: boolean;
}
export interface BisectMarkParams {
  root: Root;
  mark: "good" | "bad" | "skip";
  rev?: string;
}
export interface BisectReplayParams {
  root: Root;
  log: string;
  here?: boolean;
}
export interface BisectCommit {
  id: string;
  subject: string;
}
export interface Bisect {
  folder: string;
  temporary: boolean;
  termOld: string;
  termNew: string;
  current: BisectCommit | null;
  /** Commits left to try after this one, and about how many steps that is. */
  left: number;
  steps: number;
  range: BisectCommit[];
  found: BisectCommit | null;
  log: string;
}
export interface BisectState {
  bisect: Bisect | null;
}

// ------------------------------------------------------------- project boards

export interface ProjectsParams {
  repo: HostedRepo;
}
export interface Project {
  id: string;
  number: number;
  title: string;
  closed: boolean;
}
export interface ProjectsResult {
  projects: Project[];
  rateLimit: RateLimit;
}
export interface BoardParams {
  repo: HostedRepo;
  id: string;
}
export interface BoardCard {
  kind: "issue" | "pull" | "draft";
  title: string;
  number: number | null;
  /** `owner/name` of where an issue or pull request is. */
  repo: string | null;
  state: string | null;
}
export interface BoardColumn {
  name: string;
  cards: BoardCard[];
}
export interface Board {
  title: string;
  columns: BoardColumn[];
  hidden: number;
  truncated: boolean;
  rateLimit: RateLimit;
}

// ------------------------------------------------------------- history rewriting

export interface RewriteOperationParams {
  root: Root;
  kind: "author" | "removePath" | "replaceText" | "stripLarge";
  path?: string;
  /** One expression a line: `old==>new`. */
  text?: string;
  size?: string;
  /** The author's old email address. */
  from?: string;
  name?: string;
  email?: string;
}
export interface RewriteBackup {
  id: string;
  time: number;
  refs: number;
}
export interface RewriteState {
  installed: boolean;
  backups: RewriteBackup[];
}
export interface RewritePreview {
  commits: number | null;
  /** Branches that will need a force push. */
  pushed: string[];
}
export interface RewriteDone {
  backup: string;
}
export interface RewriteBackupParams {
  root: Root;
  backup: string;
}
export interface RewriteExtractParams {
  root: Root;
  folder: string;
  /** The new repository's folder name, beside this one. */
  name: string;
}
export interface RewriteExtracted {
  path: string;
}

// ------------------------------------------------------------- git config

export type ConfigScope = "system" | "global" | "local" | "worktree";
export interface ConfigEntry {
  scope: ConfigScope;
  origin: string;
  key: string;
  value: string | null;
  /** The value holds a password, which is not sent. */
  masked: boolean;
  overridden: boolean;
  editable: boolean;
  type: string | null;
  doc: string | null;
}
export interface ConfigInclude {
  condition: string | null;
  path: string;
  origin: string;
  applies: boolean;
}
export interface ConfigListing {
  entries: ConfigEntry[];
  includes: ConfigInclude[];
}
export interface ConfigSetParams {
  root: Root;
  scope: "global" | "local" | "worktree";
  key: string;
  value: string;
  add?: boolean;
  /** The value this one takes the place of, when a key has several. */
  replaces?: string;
  enableWorktree?: boolean;
}
export interface ConfigUnsetParams {
  root: Root;
  scope: "global" | "local" | "worktree";
  key: string;
  value?: string;
}
export interface ConfigAttributesParams {
  root: Root;
  path: string;
}
export interface ConfigAttribute {
  name: string;
  value: string;
}
export interface ConfigAttributes {
  attributes: ConfigAttribute[];
}
export interface ConfigHook {
  name: string;
  runs: boolean;
  manager: string | null;
}
export interface ConfigHooks {
  folder: string;
  hooks: ConfigHook[];
}

// ------------------------------------------------------------- patches

export interface PatchCreateParams {
  root: Root;
  from: "changes" | "commits" | "range";
  /** With `commits`: oldest first, the order they apply in. */
  commits?: string[];
  /** With `changes`: only these; all changes when empty. */
  paths?: PathRef[];
  base?: string;
  target?: string;
  /** With `range`: one mail per commit, keeping authors, rather than one diff. */
  mails?: boolean;
  /** Write a file in the project instead of answering with the text. */
  save?: boolean;
}
export interface PatchMade {
  file: string | null;
  patch: string | null;
  size: number;
}
export interface PatchTextParams {
  root: Root;
  patch: string;
}
export interface PatchFile {
  path: string;
  pathB64?: string;
  /** `null` for a binary file. */
  added: number | null;
  removed: number | null;
}
export interface PatchPreview {
  kind: "mail" | "diff";
  files: PatchFile[];
  subjects: string[];
  clean: boolean;
}
export interface PatchApplyParams {
  root: Root;
  patch: string;
  as: "commits" | "worktree" | "shelf";
  /** The shelf's name. */
  name?: string;
}
export interface PatchApplied {
  result: "done" | "conflicts";
}
export interface PatchFetchParams {
  root: Root;
  url: string;
}
export interface PatchFetched {
  patch: string;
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

export interface Worktree {
  path: string;
  /** The commit checked out; null for a bare entry or a branch with no commit. */
  head: string | null;
  branch: string | null;
  /** The working tree the asked root is in. */
  current: boolean;
  main: boolean;
  bare: boolean;
  detached: boolean;
  /** The lock's reason, empty when none was given; null when not locked. */
  locked: string | null;
  prunable: string | null;
}

export interface WorktreesResult {
  worktrees: Worktree[];
}

export interface FileRef {
  path?: string;
  /** For a path that is not UTF-8. */
  pathB64?: string;
}

export interface HistoryEntry {
  /** A commit: `graft.commit.details` lists its files, `graft.diff` shows one. */
  id: string;
  time: number;
  /** `changes`, `manual`, or `before <operation>`. */
  trigger: string;
  label: string | null;
  head: string | null;
}

export interface HistoryListParams {
  root: Root;
  limit?: number;
}

export interface HistoryListResult {
  entries: HistoryEntry[];
}

export interface HistoryFile {
  path: string;
  pathB64?: string;
  /** How the folder now differs from the snapshot: `added` files were made after it. */
  change: "modified" | "deleted" | "added";
}

export interface HistoryFilesParams {
  root: Root;
  id: string;
}

export interface HistoryFilesResult {
  files: HistoryFile[];
}

export interface Changelist {
  id: number;
  name: string;
  description: string;
  /** The commit message being written for it. */
  draft: string;
  files: WirePath[];
}

/** The whole state: every `graft.changelists.*` call but `commit` answers with it. */
export interface Changelists {
  /** Whether the repository shows changelists in place of staged and unstaged. */
  enabled: boolean;
  active: number;
  lists: Changelist[];
}

export interface SetModeParams {
  root: Root;
  enabled: boolean;
  /** Turning changelists off: stage the active list's files. */
  stageActive?: boolean;
}

export interface CreateListParams {
  root: Root;
  name: string;
  description?: string;
}

export interface EditListParams {
  root: Root;
  id: number;
  name?: string;
  description?: string;
  draft?: string;
}

export interface ListIdParams {
  root: Root;
  id: number;
}

export interface MoveFilesParams {
  root: Root;
  files: FileRef[];
  to: number;
}

export interface CommitListParams {
  root: Root;
  id: number;
  /** Only these of the list's files; all of them when absent. */
  files?: FileRef[];
  message?: string;
  amend?: boolean;
  signoff?: boolean;
  noVerify?: boolean;
  allow?: string[];
}

export interface SnapshotNowParams {
  root: Root;
  label?: string;
}

export interface SnapshotNowResult {
  /** Null when nothing changed since the last one and no label was given. */
  entry: HistoryEntry | null;
}

export interface RestoreParams {
  root: Root;
  id: string;
  /** None: the whole tree. */
  files?: FileRef[];
}

export interface DiscardParams {
  root: Root;
  files: FileRef[];
  /** Back to the last commit, staged changes too; otherwise back to what is staged. */
  toHead?: boolean;
}

export interface CheckoutParams {
  root: Root;
  /** A local branch, or a remote one such as `origin/x` (creates `x` tracking it). */
  ref: string;
  /** Create `ref` as a new branch starting here, and switch to it. */
  createFrom?: string;
}
export interface BranchCreateParams {
  root: Root;
  name: string;
  start?: string;
}

export interface BranchRenameParams {
  root: Root;
  name: string;
  to: string;
  onRemote: boolean;
}

export interface BranchDeleteParams {
  root: Root;
  name: string;
  force: boolean;
}

export interface BranchUpstreamParams {
  root: Root;
  name: string;
  upstream?: string;
}

export interface RemoteBranchParams {
  root: Root;
  remote: string;
  name: string;
  expected: string;
}

export interface TagCreateParams {
  root: Root;
  name: string;
  target?: string;
  message?: string;
  sign: boolean;
}

export interface TagParams {
  root: Root;
  name: string;
}

export interface TagPushParams {
  root: Root;
  remote: string;
  name?: string;
}

export interface TagRemoteParams {
  root: Root;
  remote: string;
  name: string;
}

export interface TagInfo {
  name: string;
  /** The commit it names; an annotated tag is followed to its commit. */
  commit: string;
}

export interface TagsResult {
  tags: TagInfo[];
  remotes: string[];
}

export interface LostCommit {
  id: string;
  subject: string;
}

export interface BranchDeleteResult {
  /** `false`: nothing was deleted, because `unmerged` would be on no other branch. */
  deleted: boolean;
  unmerged: LostCommit[];
}

export interface MergeParams {
  root: Root;
  ref: string;
  noFf: boolean;
  squash: boolean;
}

export interface RebaseParams {
  root: Root;
  onto: string;
}

export interface CommitsParams {
  root: Root;
  commits: string[];
}

export interface ResetParams {
  root: Root;
  target: string;
  mode: "soft" | "mixed" | "hard";
}

export interface ResetPreviewParams {
  root: Root;
  target: string;
}

export interface OperationParams {
  root: Root;
  action: "continue" | "skip" | "abort";
}

export interface IntegrateResult {
  /** `staged`: a squash merge's changes wait to be committed. `conflicts`: it stopped for the user. */
  result: "done" | "upToDate" | "staged" | "conflicts" | "stopped";
}

export interface ResetPreviewResult {
  /** The commits that leave the branch, newest first; `total` counts them all. */
  commits: LostCommit[];
  total: number;
  /** Some are on the upstream already: a push would need force. */
  pushed: boolean;
  /** Tracked files with uncommitted changes, which a hard reset overwrites. */
  changed: number;
}

export interface OperationProgress {
  operation: "merge" | "rebase" | "cherryPick" | "revert" | "am" | "bisect";
  step: number | null;
  steps: number | null;
  conflicts: number;
}

export interface OperationStatusResult {
  progress: OperationProgress | null;
}

export interface RebasePlanParams {
  root: Root;
  /** The oldest commit to replay. */
  from: string;
}

export interface RebaseCommit {
  id: string;
  subject: string;
  message: string;
}

export interface RebasePlanResult {
  /** `HEAD` when the list was read. */
  head: string;
  /** Oldest first, as they are replayed. */
  commits: RebaseCommit[];
  /** Some are on the upstream already. */
  pushed: boolean;
}

export type RebaseAction = "pick" | "reword" | "edit" | "squash" | "fixup" | "drop";

export interface RebaseStep {
  id: string;
  action: RebaseAction;
  /** The new message of a `reword`, or of the commit a `squash` makes. */
  message?: string;
}

export interface RebaseInteractiveParams {
  root: Root;
  from: string;
  head: string;
  steps: RebaseStep[];
}

export interface ConflictParams {
  root: Root;
  file: PathRef;
}

export interface ConflictTakeParams extends ConflictParams {
  side: "ours" | "theirs";
}

export interface ConflictResolveParams extends ConflictParams {
  content: string;
  /** The result as the editor was opened: a file that changed since is not overwritten. */
  before: string;
}

export type ConflictVersion = { state: "text"; text: string } | { state: "absent" } | { state: "binary" };

export interface ConflictResult {
  base: ConflictVersion;
  ours: ConflictVersion;
  theirs: ConflictVersion;
  /** The file on disk, with git's markers. */
  result: ConflictVersion;
  /** The user's configured merge tool. */
  tool: string | null;
}

export interface StashEntry {
  id: string;
  /** The commit it was made on. */
  base: string;
  time: number;
  message: string;
  branch: string | null;
}

export interface StashListResult {
  /** Newest first. */
  stashes: StashEntry[];
  /** Dropped or cleared in the last 30 days. */
  dropped: StashEntry[];
}

export interface StashParams {
  root: Root;
  /** The stash's commit hash. */
  id: string;
}

export interface StashFile {
  path: string;
  pathB64?: string;
  /** Git's status letter; `?` for a file that was untracked. */
  status: string;
  /** The commit whose diff shows the file. */
  commit: string;
}

export interface StashFilesResult {
  files: StashFile[];
}

export interface StashPushParams {
  root: Root;
  message?: string;
  includeUntracked?: boolean;
  keepIndex?: boolean;
  /** Only these files; absent takes everything. */
  files?: PathRef[];
}

export interface StashSelectionParams {
  root: Root;
  selection: SelectionItem[];
  /** The context the hunk and line ids were read with. */
  context?: number;
  message?: string;
}

export interface StashApplyParams extends StashParams {
  /** Drop it too, unless it conflicts. */
  pop?: boolean;
  /** Restore what was staged as staged. */
  index?: boolean;
}

export interface StashApplyResult {
  result: "done" | "conflicts";
}

export interface StashBranchParams extends StashParams {
  name: string;
}

export interface StashRenameParams extends StashParams {
  message: string;
}

export interface Shelf {
  id: string;
  /** The shelf commit; its diff against `base` is the shelf. */
  commit: string;
  base: string;
  time: number;
  name: string;
  description: string;
  branch: string | null;
  changelist: string | null;
  files: number;
  /** Made by a newer Graft: it can only be read. */
  newer: boolean;
}

export interface ShelfListResult {
  /** Newest first. */
  shelves: Shelf[];
  /** Deleted in the last 30 days. */
  deleted: Shelf[];
}

export interface ShelfParams {
  root: Root;
  id: string;
}

export interface ShelfFile {
  path: string;
  pathB64?: string;
  status: string;
}

export interface ShelfFilesResult {
  files: ShelfFile[];
}

export interface ShelveParams {
  root: Root;
  selection: SelectionItem[];
  /** The context the hunk and line ids were read with. */
  context?: number;
  name: string;
  description?: string;
  changelist?: string;
  /** Copy without removing from the working tree. */
  keep?: boolean;
  /** Take untracked files over 50 MB too. */
  allowLarge?: boolean;
}

export interface ShelfIdResult {
  id: string;
}

export interface ShelfRestoreParams extends ShelfParams {
  /** Absent: everything. */
  selection?: SelectionItem[];
  context?: number;
  /** Unshelve: what was restored leaves the shelf. */
  remove?: boolean;
}

export interface ShelfRestoreResult {
  result: "done" | "conflicts";
}

export interface ShelfNameParams extends ShelfParams {
  name: string;
}

export interface ShelfRenameParams extends ShelfNameParams {
  description?: string;
}

export interface ShelfMergeParams extends ShelfNameParams {
  other: string;
}

export interface ShelfExportResult {
  /** The patch file written at the top of the working tree. */
  file: string;
}

export interface ShelfImportParams {
  root: Root;
  name: string;
  patch: string;
}

export type SigningFormat = "none" | "gpg" | "ssh";

export interface ProfileRule {
  kind: "path" | "remote";
  pattern: string;
}

export interface ProfileInput {
  id?: string;
  name: string;
  userName: string;
  userEmail: string;
  signing?: SigningFormat;
  signingKey?: string;
  sshKey?: string;
  cloneFolder?: string;
  rules?: ProfileRule[];
}

export interface Profile {
  version: number;
  id: string;
  name: string;
  userName: string;
  userEmail: string;
  signing: SigningFormat;
  signingKey: string;
  sshKey: string;
  cloneFolder: string;
  rules: ProfileRule[];
}

export interface ProfileSaveParams {
  root: string;
  profile: ProfileInput;
}

export interface ProfileParams {
  root: string;
  id: string;
}

export interface ProfileApplyParams {
  root: string;
  before: string;
}

export interface ProfilePinParams {
  root: string;
  id?: string;
}

export interface ProfileIdentity {
  profile: string | null;
  pinned: string | null;
  userName: string | null;
  userEmail: string | null;
  overridden: boolean;
}

export interface ProfileChange {
  before: string;
  after: string;
}

export interface ProfileState {
  profiles: Profile[];
  identity: ProfileIdentity;
  pending: ProfileChange | null;
}

export interface SshKey {
  path: string;
  public: string;
  kind: string;
  fingerprint: string;
  comment: string;
  inAgent: boolean;
}

export interface SshKeys {
  keys: SshKey[];
}

export interface SshGenerateParams {
  name: string;
  comment: string;
  passphrase: string;
}

export interface SshAddParams {
  path: string;
  passphrase: string;
}

export interface SshTestParams {
  host: string;
  key?: string;
}

export interface SshHostParams {
  host: string;
}

export interface SshTrustParams {
  host: string;
  line: string;
}

export interface SshTestResult {
  result: "authenticated" | "unknownHost" | "denied" | "failed";
  login: string | null;
  detail: string | null;
}

export interface SshHostKey {
  line: string;
  fingerprint: string;
  verified: boolean | null;
}

export type EmptyParams = Record<string, never>;

export interface WorktreeDetail extends Worktree {
  /** Changed and untracked files; null for a bare entry or a folder that is not there. */
  changes: number | null;
  ahead: number | null;
  behind: number | null;
}

export interface WorktreeDetails {
  worktrees: WorktreeDetail[];
}

export interface AgentFile {
  path: string;
  /** Null for a binary file. */
  additions: number | null;
  deletions: number | null;
  untracked: boolean;
  /** Another agent's worktree changes this file too. */
  overlaps: boolean;
}

/** A linked working tree and what it has done against its base branch. */
export interface AgentWorktree {
  path: string;
  branch: string | null;
  base: string;
  mergeBase: string;
  commits: number;
  files: AgentFile[];
  /** Unix seconds of the last write to a changed file. */
  changedAt: number | null;
}

export interface AgentList {
  agents: AgentWorktree[];
}

export interface AgentNewParams {
  root: string;
  base: string;
  branch: string;
}

export type HunkRevertParams = PathRef & {
  root: string;
  hunk: string;
  /** The hunk is of what was committed after this commit; without it, of what is not staged. */
  since?: string;
};

export interface ReviewComment {
  id: number;
  branch: string;
  path: string;
  line: number;
  text: string;
  resolved: boolean;
}

export interface ReviewComments {
  comments: ReviewComment[];
}

export interface ReviewAddParams {
  root: string;
  branch: string;
  path: string;
  line: number;
  text: string;
}

export interface ReviewResolveParams {
  root: string;
  id: number;
}

export type PipelineState = "queued" | "running" | "awaiting" | "success" | "failure" | "cancelled" | "skipped";

export interface Pipeline {
  id: number;
  name: string;
  title: string;
  number: number;
  branch: string | null;
  sha: string;
  event: string;
  actor: string | null;
  state: PipelineState;
  url: string;
  createdAt: string;
  updatedAt: string;
}

export interface PipelineStep {
  name: string;
  state: PipelineState;
  seconds: number | null;
}

export interface PipelineJob {
  id: number;
  name: string;
  state: PipelineState;
  seconds: number | null;
  url: string;
  steps: PipelineStep[];
}

export interface PipelineAnnotation {
  job: string;
  level: string;
  path: string;
  line: number;
  message: string;
}

export interface PipelineWorkflow {
  id: number;
  name: string;
  path: string;
}

export interface PipelineDeployment {
  environmentId: number;
  environment: string;
  canApprove: boolean;
}

export interface PipelineInput {
  name: string;
  description: string;
  required: boolean;
  default: string;
  kind: string;
  options: string[];
}

export interface PipelineListParams {
  repo: HostedRepo;
  workflow?: number;
  branch?: string;
  status?: string;
  actor?: string;
  event?: string;
}

export interface PipelineRunParams {
  repo: HostedRepo;
  id: number;
}

export interface PipelineActParams extends PipelineRunParams {
  action: "rerun" | "rerunFailed" | "rerunDebug" | "cancel" | "approve" | "approveDeployment";
  environment?: number;
}

export interface PipelineInputsParams {
  repo: HostedRepo;
  path: string;
  ref: string;
}

export interface PipelineDispatchParams {
  repo: HostedRepo;
  workflow: number;
  ref: string;
  inputs?: Record<string, string>;
}

export interface StackNewParams {
  root: Root;
  name: string;
}

export interface StackParentParams {
  root: Root;
  branch: string;
  /** Null takes the branch out of its stack. */
  parent: string | null;
}

export interface StackBranchParams {
  root: Root;
  branch: string;
}

export interface StackHostedParams extends StackBranchParams {
  repo: HostedRepo;
}

export interface StackBranch {
  name: string;
  parent: string;
  head: string;
  commits: number;
  needsRestack: boolean;
  upstream: "none" | "same" | "ahead" | "behind" | "diverged";
  /** The other working tree it is checked out in. */
  elsewhere: string | null;
}

export interface Stack {
  trunk: string;
  /** Each after its parent. */
  branches: StackBranch[];
}

export interface StackList {
  current: string | null;
  stacks: Stack[];
  /** What the last action did, or "". */
  note: string;
}

export interface BranchPull {
  number: number;
  state: string;
  base: string;
  url: string;
}

export interface StackPulls {
  pulls: Record<string, BranchPull>;
}

export interface StackSubmitted extends StackPulls {
  note: string;
}

export interface FixupCommit {
  id: string;
  subject: string;
  pushed: boolean;
  /** A `fixup!`, `squash!` or `amend!` commit waiting to be squashed. */
  fixup: boolean;
}

export interface FixupCommits {
  /** The branch's own commits, newest first. */
  commits: FixupCommit[];
}

export interface FixupCommitParams {
  root: Root;
  target: string;
  mode: "fixup" | "amend" | "reword";
  message?: string;
}

export interface FixupDone {
  result: "done" | "conflicts";
}

export interface AbsorbHunk {
  path: string;
  /** The first line as HEAD has it; 0 for a whole file. */
  line: number;
  preview: string;
  target: string | null;
}

export interface AbsorbPlan {
  token: string;
  hunks: AbsorbHunk[];
  commits: FixupCommit[];
}

export interface AbsorbRunParams {
  root: Root;
  token: string;
  /** One per hunk; null stays staged. */
  targets: Array<string | null>;
}

export interface PipelineStatesParams {
  repo: HostedRepo;
}

export interface PipelineList {
  pipelines: Pipeline[];
  workflows: PipelineWorkflow[];
}

export interface PipelineDetail {
  pipeline: Pipeline;
  jobs: PipelineJob[];
  annotations: PipelineAnnotation[];
  deployments: PipelineDeployment[];
}

export interface PipelineInputs {
  /** Null: the workflow can't be started by hand. */
  inputs: PipelineInput[] | null;
}

export interface PipelineStates {
  /** The check rollup of branch tips, by commit. */
  commits: Record<string, PipelineState>;
}

export interface AgentMade extends AgentList {
  path: string;
}

export interface WorktreeAddParams {
  root: string;
  mode: "new" | "existing" | "detached";
  name: string;
  start?: string;
  path?: string;
}

export interface WorktreeMoveParams {
  root: string;
  path: string;
  to: string;
}

export interface WorktreeLockParams {
  root: string;
  path: string;
  reason?: string;
}

export interface WorktreeRemoveParams {
  root: string;
  path: string;
  force?: boolean;
}

export interface WorktreeRepairParams {
  root: string;
  path?: string;
}

export interface Submodule {
  path: string;
  url: string;
  branch: string | null;
  /** 0 for the repository's own; more for one inside another. */
  depth: number;
  initialized: boolean;
  recorded: string | null;
  head: string | null;
  ahead: number | null;
  behind: number | null;
  dirty: boolean;
  conflict: boolean;
  urlDiffers: boolean;
}

export interface SubmoduleList {
  submodules: Submodule[];
}

export interface SubmoduleUpdateParams {
  root: string;
  path?: string;
  remote?: boolean;
}

export interface SubmoduleAddParams {
  root: string;
  url: string;
  path: string;
  branch?: string;
}

export interface SubmodulePathParams {
  root: string;
  path: string;
}

export interface SubmoduleSetParams {
  root: string;
  path: string;
  url?: string;
  branch?: string;
}

export interface PullReviewParams {
  repo: HostedRepo;
  number: number;
  event: "approve" | "requestChanges" | "comment";
  body?: string;
}

export interface PullMergeParams {
  repo: HostedRepo;
  number: number;
  method: "merge" | "squash" | "rebase";
  /** The head that was looked at: a newer one is not merged. */
  sha: string;
  /** The head branch to delete once merged. */
  deleteBranch?: string;
}

export interface PullMergeResult {
  branchDeleted: boolean;
}

export interface PullCreateParams {
  root: string;
  repo: HostedRepo;
  title: string;
  base: string;
  body?: string;
  draft?: boolean;
}

export interface PullCreateResult {
  number: number;
}

export interface PullCheckoutParams {
  root: string;
  repo: HostedRepo;
  number: number;
}

export interface PullCheckoutResult {
  branch: string;
}

export interface IssueCreateParams {
  repo: HostedRepo;
  title: string;
  body?: string;
}

export interface IssueCreateResult {
  number: number;
}

export interface IssueCommentParams {
  repo: HostedRepo;
  number: number;
  body: string;
}

export interface IssueUpdateParams {
  repo: HostedRepo;
  number: number;
  title?: string;
  body?: string;
  state?: "open" | "closed";
}

export interface IssueStartWorkParams {
  root: string;
  repo: HostedRepo;
  number: number;
  title: string;
}

export interface IssueStartWorkResult {
  branch: string;
  /** Whether the user was added to the issue's assignees. */
  assigned: boolean;
}

export interface WorkParams {
  /** The project whose profile's account is used. */
  root?: string;
}

export interface WorkItem {
  kind: "pull" | "issue";
  /** `owner/name`. */
  repo: string;
  number: number;
  title: string;
  url: string;
  author: string | null;
  updatedAt: string;
  draft: boolean;
  checks: string | null;
  review: string | null;
}

export interface WorkListResult {
  review: WorkItem[];
  mine: WorkItem[];
  assigned: WorkItem[];
  mentioned: WorkItem[];
}

export interface WorkNotification {
  id: string;
  reason: string;
  title: string;
  repo: string;
  url: string;
  updatedAt: string;
}

export interface WorkNotificationsResult {
  items: WorkNotification[];
}

export interface WorkMarkReadParams {
  root?: string;
  id: string;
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
    /** Follow only the first parent of each merge. */
    firstParent?: boolean;
    /** Every ref except these. */
    hidden?: string[];
  };
}

export interface RefLabel {
  name: string;
  kind: "local" | "remote" | "tag" | "stash" | "shelf";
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

export type SearchKind = "message" | "author" | "path" | "content" | "hash" | "authorType";

export interface GraphFindParams {
  root: Root;
  kind: SearchKind;
  /** For `authorType`: `person`, `aiAssisted` or `bot`. */
  query: string;
  filter?: GraphParams["filter"];
}

export interface GraphFindResult {
  /** Positions in the filtered history, newest first; at most 1000 of the `total`. */
  indices: number[];
  total: number;
}

export interface ReflogListParams {
  root: Root;
  /** `HEAD` or `refs/heads/…`; every one of them when absent. */
  ref?: string;
  from?: number;
  count: number;
}

/** One move of `HEAD` or of a local branch. */
export interface ReflogEntry {
  ref: string;
  new: string;
  /** Null for the ref's oldest entry, which the reflog doesn't say. */
  old: string | null;
  /** Unix seconds. */
  time: number;
  message: string;
}

export interface ReflogListResult {
  /** Newest first. */
  entries: ReflogEntry[];
  total: number;
}

/** A commit no ref and no reflog points to. */
export interface LostCommit {
  hash: string;
  time: number;
  author: string;
  subject: string;
}

export interface ReflogLostResult {
  commits: LostCommit[];
}

/** A local branch something other than Graft moved off commits it had, or deleted with commits nothing else holds. */
export interface Rewrite {
  branch: string;
  was: string;
  /** Null when the branch was deleted. */
  now: string | null;
  dropped: number;
}

export interface ReflogRewritesResult {
  rewrites: Rewrite[];
}

export interface ReflogDismissParams {
  root: Root;
  branch: string;
}

export interface ReflogBranchParams {
  root: Root;
  name: string;
  commit: string;
}

export interface ReflogCheckoutParams {
  root: Root;
  commit: string;
}

export interface ReflogRestoreParams {
  root: Root;
  /** A local branch, by its short name. */
  branch: string;
  commit: string;
}

export interface CompareParams {
  root: Root;
  /** A branch, tag or commit: the side compared against. */
  base: string;
  target: string;
  /** The trees as they are now, rather than what the target changed since the merge base. */
  direct?: boolean;
}

export interface CompareCommit {
  hash: string;
  time: number;
  author: string;
  subject: string;
}

export interface CompareResult {
  /** The two commits compared. */
  base: string;
  target: string;
  /** Null when they share no history. */
  mergeBase: string | null;
  ahead: number;
  behind: number;
  /** The newest 500 of each side. */
  aheadCommits: CompareCommit[];
  behindCommits: CompareCommit[];
  files: CommitFile[];
  /** What a merge of the target into the base would leave in conflict; null when it can't be tried. */
  conflicts: WirePath[] | null;
}

export interface ComparePatchParams extends CompareParams {
  file: PathRef;
  /** Where the file was before a rename. */
  oldFile?: PathRef;
}

export interface ComparePatchResult {
  patch: string;
}

export type IgnoreTarget = "repository" | "exclude" | "global";
export type Ignored = "no" | "also" | "only";

export interface IgnorePreviewParams {
  root: Root;
  pattern: string;
}

export interface IgnorePreviewResult {
  /** The untracked files the pattern alone would ignore; the first 200 of `total`. */
  files: WirePath[];
  total: number;
}

export interface IgnoreAddParams {
  root: Root;
  pattern: string;
  target: IgnoreTarget;
}

export interface IgnoreAddResult {
  /** The file the pattern is in. */
  file: string;
}

export interface IgnoreReadParams {
  root: Root;
  target: IgnoreTarget;
}

export interface IgnoreReadResult {
  file: string;
  /** Empty when there is no file yet. */
  content: string;
}

export interface IgnoreSaveParams {
  root: Root;
  target: IgnoreTarget;
  content: string;
  /** The text it was opened with: a file changed since is left alone (`GRAFT-S-IGNORE-CHANGED`). */
  before: string;
}

export type IgnoreTemplatesParams = Record<string, never>;

export interface IgnoreTemplatesResult {
  /** The bundled `github/gitignore` templates. */
  names: string[];
}

export interface IgnoreTemplateParams {
  name: string;
}

export interface IgnoreTemplateResult {
  content: string;
}

export interface IgnorePathParams {
  root: Root;
  file: PathRef;
}

export interface IgnoreWhyResult {
  reason: { source: string; line: number; pattern: string } | null;
}

export interface CleanListParams {
  root: Root;
  ignored: Ignored;
}

export interface CleanEntry extends WirePath {
  size: number;
  folder: boolean;
  /** A repository of its own. */
  repository: boolean;
  ignored: boolean;
}

export interface CleanListResult {
  /** Largest first. */
  entries: CleanEntry[];
}

export interface CleanRunParams {
  root: Root;
  ignored: Ignored;
  files: PathRef[];
}

export interface OpLogHead {
  /** The full ref HEAD is on; null when detached. */
  branch: string | null;
  id: string | null;
}

export interface OpLogEntry {
  id: number;
  time: number;
  /** The request that did it, such as `graft.commit`. */
  action: string;
  commands: { argv: string[]; code: number | null; stderr: string }[];
  headBefore: OpLogHead;
  headAfter: OpLogHead;
  /** The local branches and tags it moved; null where one did not exist. */
  refs: { name: string; before: string | null; after: string | null }[];
  /** For an undo or a redo: the entry it undid or redid. */
  of?: number;
}

export interface OpLogListParams {
  root: Root;
  limit: number;
}

export interface OpLogListResult {
  /** Newest first. */
  entries: OpLogEntry[];
  /** What `graft.undo` and `graft.redo` would act on. */
  undo: OpLogEntry | null;
  redo: OpLogEntry | null;
}

export interface UndoResult {
  /** The action that was undone or redone. */
  action: string;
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
/** The repository asked about, which picks the profile's account. */
export interface AccountParams {
  root?: string;
}

export interface SignInParams {
  root?: string;
  token?: string;
  source?: "gh";
}

// ------------------------------------------------------------- reading GitHub (S1b-10)

/** A repository on a host. Only `github.com` is served in S1b. */
export interface HostedRepo {
  host: string;
  owner: string;
  name: string;
}

export interface Person {
  login: string;
  avatarUrl: string | null;
}

export interface Label {
  name: string;
  /** Six hex digits, no `#`. */
  color: string;
}

export type CheckState =
  | "queued"
  | "running"
  | "success"
  | "failure"
  | "neutral"
  | "skipped"
  | "cancelled"
  | "actionRequired";

export interface ChecksSummary {
  state: CheckState;
}

/** One row of the pull request list. Times are the ISO-8601 text GitHub sent. */
export interface ChangeRequest {
  number: number;
  title: string;
  state: "open" | "closed" | "merged";
  draft: boolean;
  author: Person | null;
  headRef: string;
  baseRef: string;
  headSha: string | null;
  /** The head branch's repository when it is another one (a fork). */
  headRepo: HostedRepo | null;
  labels: Label[];
  comments: number;
  review: "approved" | "changesRequested" | "reviewRequired" | "none";
  checks: ChecksSummary | null;
  createdAt: string;
  updatedAt: string;
  url: string;
}

export interface Issue {
  number: number;
  title: string;
  state: "open" | "closed";
  author: Person | null;
  labels: Label[];
  assignees: Person[];
  comments: number;
  createdAt: string;
  updatedAt: string;
  url: string;
}

export interface Check {
  name: string;
  state: CheckState;
  summary: string | null;
  url: string | null;
  startedAt: string | null;
  completedAt: string | null;
  required: boolean;
}

export interface ChangedFile {
  path: string;
  previousPath: string | null;
  status: "added" | "removed" | "modified" | "renamed" | "copied";
  additions: number;
  deletions: number;
  /** The unified diff of the file; null for a binary file or one GitHub found too large. */
  patch: string | null;
}

export interface Commit {
  sha: string;
  headline: string;
  author: Person | null;
  authoredAt: string | null;
}

export type TimelineItem =
  | { kind: "comment"; author: Person | null; body: string; createdAt: string }
  | {
      kind: "review";
      author: Person | null;
      verdict: "approved" | "changesRequested" | "commented" | "dismissed" | "pending";
      body: string;
      createdAt: string;
    }
  | {
      kind: "event";
      actor: Person | null;
      event: "closed" | "merged" | "reopened" | "readyForReview" | "convertedToDraft" | "labeled" | "unlabeled";
      /** A label's name, for `labeled` and `unlabeled`. */
      detail: string | null;
      createdAt: string;
    };

export interface IssueRef {
  number: number;
  title: string;
  url: string;
}

/** What GitHub allows and what is left, as of its last answer; `null` before any. Every read answer carries it. */
export type RateLimit = { limit: number; remaining: number; resetsAt: number } | null;

export interface HostingRepoResult {
  /** The repository the folder's remotes name (`upstream`, else `origin`), or null with none on github.com. */
  remote: HostedRepo | null;
  /** The repository whose pull requests and issues are listed: a fork's parent. Equals `remote` when signed out. */
  target: HostedRepo | null;
  defaultBranch: string | null;
  rateLimit: RateLimit;
}

/** A page; `next` goes back as `after`. */
export interface Paged<T> {
  items: T[];
  next: string | null;
  total: number | null;
  rateLimit: RateLimit;
}

export type PullsPage = Paged<ChangeRequest>;
export type IssuesPage = Paged<Issue>;
export type CommitsPage = Paged<Commit>;
export type FilesPage = Paged<ChangedFile>;

export interface ListParams {
  repo: HostedRepo;
  /** Default "open"; "closed" for pull requests includes merged ones. */
  listing?: "open" | "closed" | "all";
  /** "author" is the signed-in account's own; "reviewRequested" is pull requests only, "assigned" issues only. */
  filter?: "all" | "author" | "reviewRequested" | "assigned";
  after?: string;
}

export interface NumberParams {
  repo: HostedRepo;
  number: number;
}

export interface PagedParams {
  repo: HostedRepo;
  number: number;
  after?: string;
}

export interface HostedFileParams {
  repo: HostedRepo;
  path: string;
  /** A commit or branch: the pull request's `headSha`. */
  ref: string;
}

export interface PullDetailResult {
  request: ChangeRequest;
  /** Markdown, as written. */
  body: string;
  mergeable: "mergeable" | "conflicting" | "unknown";
  reviewers: Person[];
  assignees: Person[];
  milestone: string | null;
  additions: number;
  deletions: number;
  changedFiles: number;
  commits: number;
  closingIssues: IssueRef[];
  timeline: TimelineItem[];
  /** There is more conversation than the first hundred entries. */
  timelineTruncated: boolean;
  rateLimit: RateLimit;
}

export interface IssueDetailResult {
  issue: Issue;
  body: string;
  milestone: string | null;
  timeline: TimelineItem[];
  timelineTruncated: boolean;
  rateLimit: RateLimit;
}

export interface ChecksResult {
  summary: ChecksSummary | null;
  checks: Check[];
  rateLimit: RateLimit;
}

/** `GRAFT-S-HOSTING-NOTFOUND`, `-NOTTEXT` and `-TOOLARGE` say why a file did not come. */
export interface HostedFileResult {
  text: string;
  size: number;
  rateLimit: RateLimit;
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
  "graft.file.image": { params: FileParams; result: FileImageResult };
  "graft.blame": { params: BlameParams; result: BlameResult };
  "graft.fileHistory": { params: FileHistoryParams; result: FileHistoryResult };
  "graft.stage": { params: StageParams; result: StageResult };
  "graft.unstage": { params: StageParams; result: StageResult };
  "graft.commit": { params: CommitParams; result: CommitResult };
  "graft.bisect.state": { params: RootParams; result: BisectState };
  "graft.bisect.start": { params: BisectStartParams; result: BisectState };
  "graft.bisect.mark": { params: BisectMarkParams; result: BisectState };
  "graft.bisect.reset": { params: RootParams; result: BisectState };
  "graft.bisect.replay": { params: BisectReplayParams; result: BisectState };
  "graft.patch.create": { params: PatchCreateParams; result: PatchMade };
  "graft.patch.preview": { params: PatchTextParams; result: PatchPreview };
  "graft.patch.apply": { params: PatchApplyParams; result: PatchApplied };
  "graft.patch.fetch": { params: PatchFetchParams; result: PatchFetched };
  "graft.config.list": { params: RootParams; result: ConfigListing };
  "graft.config.set": { params: ConfigSetParams; result: ConfigListing };
  "graft.config.unset": { params: ConfigUnsetParams; result: ConfigListing };
  "graft.config.attributes": { params: ConfigAttributesParams; result: ConfigAttributes };
  "graft.config.hooks": { params: RootParams; result: ConfigHooks };
  "graft.rewrite.state": { params: RootParams; result: RewriteState };
  "graft.rewrite.preview": { params: RewriteOperationParams; result: RewritePreview };
  "graft.rewrite.run": { params: RewriteOperationParams; result: RewriteDone };
  "graft.rewrite.restore": { params: RewriteBackupParams; result: RewriteState };
  "graft.rewrite.forget": { params: RewriteBackupParams; result: RewriteState };
  "graft.rewrite.extract": { params: RewriteExtractParams; result: RewriteExtracted };
  "graft.repos.overview": { params: ReposParams; result: ReposResult };
  "graft.repos.fetch": { params: ReposParams; result: ReposResult };
  "graft.repos.pull": { params: ReposParams; result: ReposResult };
  "graft.projects.list": { params: ProjectsParams; result: ProjectsResult };
  "graft.projects.board": { params: BoardParams; result: Board };
  "graft.guardCheck": { params: GuardParams; result: GuardResult };
  "graft.fetch": { params: FetchParams; result: FetchResult };
  "graft.pull": { params: PullParams; result: PullResult };
  "graft.push": { params: PushParams; result: PushResult };
  "graft.branches": { params: RootParams; result: BranchesResult };
  "graft.tags": { params: RootParams; result: TagsResult };
  "graft.branch.create": { params: BranchCreateParams; result: EmptyResult };
  "graft.branch.rename": { params: BranchRenameParams; result: EmptyResult };
  "graft.branch.delete": { params: BranchDeleteParams; result: BranchDeleteResult };
  "graft.branch.upstream": { params: BranchUpstreamParams; result: EmptyResult };
  "graft.branch.deleteRemote": { params: RemoteBranchParams; result: EmptyResult };
  "graft.tag.create": { params: TagCreateParams; result: EmptyResult };
  "graft.tag.delete": { params: TagParams; result: EmptyResult };
  "graft.tag.checkout": { params: TagParams; result: CheckoutResult };
  "graft.tag.push": { params: TagPushParams; result: EmptyResult };
  "graft.tag.deleteRemote": { params: TagRemoteParams; result: EmptyResult };
  "graft.merge": { params: MergeParams; result: IntegrateResult };
  "graft.rebase": { params: RebaseParams; result: IntegrateResult };
  "graft.cherryPick": { params: CommitsParams; result: IntegrateResult };
  "graft.revert": { params: CommitsParams; result: IntegrateResult };
  "graft.reset": { params: ResetParams; result: EmptyResult };
  "graft.reset.preview": { params: ResetPreviewParams; result: ResetPreviewResult };
  "graft.operation.status": { params: RootParams; result: OperationStatusResult };
  "graft.operation.resume": { params: OperationParams; result: IntegrateResult };
  "graft.rebase.plan": { params: RebasePlanParams; result: RebasePlanResult };
  "graft.rebase.interactive": { params: RebaseInteractiveParams; result: IntegrateResult };
  "graft.conflict.read": { params: ConflictParams; result: ConflictResult };
  "graft.conflict.take": { params: ConflictTakeParams; result: EmptyResult };
  "graft.conflict.resolve": { params: ConflictResolveParams; result: EmptyResult };
  "graft.conflict.mergetool": { params: ConflictParams; result: EmptyResult };
  "graft.stash.list": { params: RootParams; result: StashListResult };
  "graft.stash.files": { params: StashParams; result: StashFilesResult };
  "graft.stash.push": { params: StashPushParams; result: EmptyResult };
  "graft.stash.pushSelection": { params: StashSelectionParams; result: EmptyResult };
  "graft.stash.apply": { params: StashApplyParams; result: StashApplyResult };
  "graft.stash.drop": { params: StashParams; result: EmptyResult };
  "graft.stash.clear": { params: RootParams; result: EmptyResult };
  "graft.stash.restore": { params: StashParams; result: EmptyResult };
  "graft.stash.branch": { params: StashBranchParams; result: EmptyResult };
  "graft.stash.rename": { params: StashRenameParams; result: EmptyResult };
  "graft.shelf.list": { params: RootParams; result: ShelfListResult };
  "graft.shelf.files": { params: ShelfParams; result: ShelfFilesResult };
  "graft.shelf.shelve": { params: ShelveParams; result: ShelfIdResult };
  "graft.shelf.restore": { params: ShelfRestoreParams; result: ShelfRestoreResult };
  "graft.shelf.toBranch": { params: ShelfNameParams; result: ShelfRestoreResult };
  "graft.shelf.rename": { params: ShelfRenameParams; result: EmptyResult };
  "graft.shelf.merge": { params: ShelfMergeParams; result: ShelfIdResult };
  "graft.shelf.delete": { params: ShelfParams; result: EmptyResult };
  "graft.shelf.undelete": { params: ShelfParams; result: EmptyResult };
  "graft.shelf.export": { params: ShelfParams; result: ShelfExportResult };
  "graft.shelf.import": { params: ShelfImportParams; result: ShelfIdResult };
  "graft.clone": { params: CloneParams; result: FolderResult };
  "graft.clone.cancel": { params: CloneCancelParams; result: NoResult };
  "graft.clone.defaults": { params: CloneDefaultsParams; result: CloneDefaults };
  "graft.init": { params: InitParams; result: FolderResult };
  "graft.profile.list": { params: RootParams; result: ProfileState };
  "graft.profile.save": { params: ProfileSaveParams; result: ProfileState };
  "graft.profile.delete": { params: ProfileParams; result: ProfileState };
  "graft.profile.apply": { params: ProfileApplyParams; result: ProfileState };
  "graft.profile.pin": { params: ProfilePinParams; result: ProfileState };
  "graft.profile.dropLocal": { params: RootParams; result: ProfileState };
  "graft.ssh.keys": { params: EmptyParams; result: SshKeys };
  "graft.ssh.generate": { params: SshGenerateParams; result: SshKeys };
  "graft.ssh.add": { params: SshAddParams; result: SshKeys };
  "graft.ssh.test": { params: SshTestParams; result: SshTestResult };
  "graft.ssh.scan": { params: SshHostParams; result: SshHostKey };
  "graft.ssh.trust": { params: SshTrustParams; result: EmptyResult };
  "graft.agents.list": { params: RootParams; result: AgentList };
  "graft.agents.new": { params: AgentNewParams; result: AgentMade };
  "graft.hunk.revert": { params: HunkRevertParams; result: EmptyResult };
  "graft.review.list": { params: RootParams; result: ReviewComments };
  "graft.review.add": { params: ReviewAddParams; result: ReviewComments };
  "graft.review.resolve": { params: ReviewResolveParams; result: ReviewComments };
  "graft.worktree.details": { params: RootParams; result: WorktreeDetails };
  "graft.worktree.add": { params: WorktreeAddParams; result: WorktreeDetails };
  "graft.worktree.move": { params: WorktreeMoveParams; result: WorktreeDetails };
  "graft.worktree.lock": { params: WorktreeLockParams; result: WorktreeDetails };
  "graft.worktree.remove": { params: WorktreeRemoveParams; result: WorktreeDetails };
  "graft.worktree.prune": { params: RootParams; result: WorktreeDetails };
  "graft.worktree.repair": { params: WorktreeRepairParams; result: WorktreeDetails };
  "graft.submodule.list": { params: RootParams; result: SubmoduleList };
  "graft.submodule.update": { params: SubmoduleUpdateParams; result: SubmoduleList };
  "graft.submodule.sync": { params: RootParams; result: SubmoduleList };
  "graft.submodule.add": { params: SubmoduleAddParams; result: SubmoduleList };
  "graft.submodule.remove": { params: SubmodulePathParams; result: SubmoduleList };
  "graft.submodule.set": { params: SubmoduleSetParams; result: SubmoduleList };
  "graft.submodule.stage": { params: SubmodulePathParams; result: SubmoduleList };
  "graft.pulls.review": { params: PullReviewParams; result: EmptyResult };
  "graft.pulls.merge": { params: PullMergeParams; result: PullMergeResult };
  "graft.pulls.create": { params: PullCreateParams; result: PullCreateResult };
  "graft.pulls.checkout": { params: PullCheckoutParams; result: PullCheckoutResult };
  "graft.issues.create": { params: IssueCreateParams; result: IssueCreateResult };
  "graft.issues.comment": { params: IssueCommentParams; result: EmptyResult };
  "graft.issues.update": { params: IssueUpdateParams; result: EmptyResult };
  "graft.issues.startWork": { params: IssueStartWorkParams; result: IssueStartWorkResult };
  "graft.work.list": { params: WorkParams; result: WorkListResult };
  "graft.work.notifications": { params: WorkParams; result: WorkNotificationsResult };
  "graft.work.markRead": { params: WorkMarkReadParams; result: EmptyResult };
  "graft.checkout": { params: CheckoutParams; result: CheckoutResult };
  "graft.worktree.list": { params: RootParams; result: WorktreesResult };
  "graft.graph": { params: GraphParams; result: GraphResult };
  "graft.graph.find": { params: GraphFindParams; result: GraphFindResult };
  "graft.reflog.list": { params: ReflogListParams; result: ReflogListResult };
  "graft.reflog.lost": { params: RootParams; result: ReflogLostResult };
  "graft.reflog.rewrites": { params: RootParams; result: ReflogRewritesResult };
  "graft.reflog.dismiss": { params: ReflogDismissParams; result: EmptyResult };
  "graft.reflog.branch": { params: ReflogBranchParams; result: CheckoutResult };
  "graft.reflog.checkout": { params: ReflogCheckoutParams; result: CheckoutResult };
  "graft.reflog.restore": { params: ReflogRestoreParams; result: CheckoutResult };
  "graft.compare": { params: CompareParams; result: CompareResult };
  "graft.compare.patch": { params: ComparePatchParams; result: ComparePatchResult };
  "graft.ignore.preview": { params: IgnorePreviewParams; result: IgnorePreviewResult };
  "graft.ignore.add": { params: IgnoreAddParams; result: IgnoreAddResult };
  "graft.ignore.untrack": { params: IgnorePathParams; result: EmptyResult };
  "graft.ignore.read": { params: IgnoreReadParams; result: IgnoreReadResult };
  "graft.ignore.save": { params: IgnoreSaveParams; result: EmptyResult };
  "graft.ignore.templates": { params: IgnoreTemplatesParams; result: IgnoreTemplatesResult };
  "graft.ignore.template": { params: IgnoreTemplateParams; result: IgnoreTemplateResult };
  "graft.ignore.why": { params: IgnorePathParams; result: IgnoreWhyResult };
  "graft.clean.list": { params: CleanListParams; result: CleanListResult };
  "graft.clean.run": { params: CleanRunParams; result: EmptyResult };
  "graft.oplog.list": { params: OpLogListParams; result: OpLogListResult };
  "graft.undo": { params: RootParams; result: UndoResult };
  "graft.redo": { params: RootParams; result: UndoResult };
  "graft.commit.details": { params: DetailsParams; result: DetailsResult };
  "graft.changelists.get": { params: RootParams; result: Changelists };
  "graft.changelists.setMode": { params: SetModeParams; result: Changelists };
  "graft.changelists.create": { params: CreateListParams; result: Changelists };
  "graft.changelists.edit": { params: EditListParams; result: Changelists };
  "graft.changelists.delete": { params: ListIdParams; result: Changelists };
  "graft.changelists.activate": { params: ListIdParams; result: Changelists };
  "graft.changelists.move": { params: MoveFilesParams; result: Changelists };
  "graft.changelists.commit": { params: CommitListParams; result: CommitResult };
  "graft.history.list": { params: HistoryListParams; result: HistoryListResult };
  "graft.history.files": { params: HistoryFilesParams; result: HistoryFilesResult };
  "graft.history.snapshot": { params: SnapshotNowParams; result: SnapshotNowResult };
  "graft.history.restore": { params: RestoreParams; result: EmptyResult };
  "graft.discard": { params: DiscardParams; result: EmptyResult };
  "graft.hosting.account": { params: AccountParams; result: HostingAccount };
  "graft.hosting.signIn": { params: SignInParams; result: HostingAccount };
  "graft.hosting.signOut": { params: AccountParams; result: HostingAccount };
  "graft.hosting.repos": { params: HostingReposParams; result: HostingReposResult };
  "graft.hosting.repo": { params: RootParams; result: HostingRepoResult };
  "graft.pulls.list": { params: ListParams; result: PullsPage };
  "graft.pulls.get": { params: NumberParams; result: PullDetailResult };
  "graft.pulls.commits": { params: PagedParams; result: CommitsPage };
  "graft.pulls.files": { params: PagedParams; result: FilesPage };
  "graft.pipelines.list": { params: PipelineListParams; result: PipelineList };
  "graft.pipelines.get": { params: PipelineRunParams; result: PipelineDetail };
  "graft.pipelines.act": { params: PipelineActParams; result: EmptyResult };
  "graft.pipelines.inputs": { params: PipelineInputsParams; result: PipelineInputs };
  "graft.pipelines.dispatch": { params: PipelineDispatchParams; result: EmptyResult };
  "graft.pipelines.states": { params: PipelineStatesParams; result: PipelineStates };
  "graft.stack.list": { params: RootParams; result: StackList };
  "graft.stack.new": { params: StackNewParams; result: StackList };
  "graft.stack.parent": { params: StackParentParams; result: StackList };
  "graft.stack.restack": { params: StackBranchParams; result: StackList };
  "graft.stack.sync": { params: StackBranchParams; result: StackList };
  "graft.stack.push": { params: StackBranchParams; result: StackList };
  "graft.stack.remove": { params: StackBranchParams; result: StackList };
  "graft.stack.pulls": { params: StackHostedParams; result: StackPulls };
  "graft.stack.submit": { params: StackHostedParams; result: StackSubmitted };
  "graft.fixup.commits": { params: RootParams; result: FixupCommits };
  "graft.fixup.commit": { params: FixupCommitParams; result: FixupDone };
  "graft.fixup.squash": { params: RootParams; result: FixupDone };
  "graft.absorb.plan": { params: RootParams; result: AbsorbPlan };
  "graft.absorb.run": { params: AbsorbRunParams; result: FixupDone };
  "graft.pulls.checks": { params: NumberParams; result: ChecksResult };
  "graft.issues.list": { params: ListParams; result: IssuesPage };
  "graft.issues.get": { params: NumberParams; result: IssueDetailResult };
  "graft.hosting.file": { params: HostedFileParams; result: HostedFileResult };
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
  "graft.file.image",
  "graft.blame",
  "graft.fileHistory",
  "graft.stage",
  "graft.unstage",
  "graft.commit",
  "graft.bisect.state",
  "graft.bisect.start",
  "graft.bisect.mark",
  "graft.bisect.reset",
  "graft.bisect.replay",
  "graft.patch.create",
  "graft.patch.preview",
  "graft.patch.apply",
  "graft.patch.fetch",
  "graft.config.list",
  "graft.config.set",
  "graft.config.unset",
  "graft.config.attributes",
  "graft.config.hooks",
  "graft.rewrite.state",
  "graft.rewrite.preview",
  "graft.rewrite.run",
  "graft.rewrite.restore",
  "graft.rewrite.forget",
  "graft.rewrite.extract",
  "graft.projects.list",
  "graft.repos.overview",
  "graft.repos.fetch",
  "graft.repos.pull",
  "graft.projects.board",
  "graft.guardCheck",
  "graft.fetch",
  "graft.pull",
  "graft.push",
  "graft.branches",
  "graft.clone",
  "graft.clone.cancel",
  "graft.clone.defaults",
  "graft.init",
  "graft.profile.list",
  "graft.profile.save",
  "graft.profile.delete",
  "graft.profile.apply",
  "graft.profile.pin",
  "graft.profile.dropLocal",
  "graft.ssh.keys",
  "graft.ssh.generate",
  "graft.ssh.add",
  "graft.ssh.test",
  "graft.ssh.scan",
  "graft.ssh.trust",
  "graft.worktree.details",
  "graft.worktree.add",
  "graft.worktree.move",
  "graft.worktree.lock",
  "graft.worktree.remove",
  "graft.worktree.prune",
  "graft.worktree.repair",
  "graft.agents.list",
  "graft.agents.new",
  "graft.hunk.revert",
  "graft.review.list",
  "graft.review.add",
  "graft.review.resolve",
  "graft.submodule.list",
  "graft.submodule.update",
  "graft.submodule.sync",
  "graft.submodule.add",
  "graft.submodule.remove",
  "graft.submodule.set",
  "graft.submodule.stage",
  "graft.pulls.review",
  "graft.pulls.merge",
  "graft.pulls.create",
  "graft.pulls.checkout",
  "graft.issues.create",
  "graft.issues.comment",
  "graft.issues.update",
  "graft.issues.startWork",
  "graft.work.list",
  "graft.work.notifications",
  "graft.work.markRead",
  "graft.checkout",
  "graft.shelf.list",
  "graft.shelf.files",
  "graft.shelf.shelve",
  "graft.shelf.restore",
  "graft.shelf.toBranch",
  "graft.shelf.rename",
  "graft.shelf.merge",
  "graft.shelf.delete",
  "graft.shelf.undelete",
  "graft.shelf.export",
  "graft.shelf.import",
  "graft.stash.list",
  "graft.stash.files",
  "graft.stash.push",
  "graft.stash.pushSelection",
  "graft.stash.apply",
  "graft.stash.drop",
  "graft.stash.clear",
  "graft.stash.restore",
  "graft.stash.branch",
  "graft.stash.rename",
  "graft.conflict.read",
  "graft.conflict.take",
  "graft.conflict.resolve",
  "graft.conflict.mergetool",
  "graft.rebase.plan",
  "graft.rebase.interactive",
  "graft.merge",
  "graft.rebase",
  "graft.cherryPick",
  "graft.revert",
  "graft.reset",
  "graft.reset.preview",
  "graft.operation.status",
  "graft.operation.resume",
  "graft.tags",
  "graft.branch.create",
  "graft.branch.rename",
  "graft.branch.delete",
  "graft.branch.upstream",
  "graft.branch.deleteRemote",
  "graft.tag.create",
  "graft.tag.delete",
  "graft.tag.checkout",
  "graft.tag.push",
  "graft.tag.deleteRemote",
  "graft.worktree.list",
  "graft.graph",
  "graft.graph.find",
  "graft.reflog.list",
  "graft.reflog.lost",
  "graft.reflog.rewrites",
  "graft.reflog.dismiss",
  "graft.reflog.branch",
  "graft.reflog.checkout",
  "graft.reflog.restore",
  "graft.compare",
  "graft.compare.patch",
  "graft.ignore.preview",
  "graft.ignore.add",
  "graft.ignore.untrack",
  "graft.ignore.why",
  "graft.ignore.read",
  "graft.ignore.save",
  "graft.ignore.templates",
  "graft.ignore.template",
  "graft.clean.list",
  "graft.clean.run",
  "graft.oplog.list",
  "graft.undo",
  "graft.redo",
  "graft.commit.details",
  "graft.changelists.get",
  "graft.changelists.setMode",
  "graft.changelists.create",
  "graft.changelists.edit",
  "graft.changelists.delete",
  "graft.changelists.activate",
  "graft.changelists.move",
  "graft.changelists.commit",
  "graft.history.list",
  "graft.history.files",
  "graft.history.snapshot",
  "graft.history.restore",
  "graft.discard",
  "graft.hosting.account",
  "graft.hosting.signIn",
  "graft.hosting.signOut",
  "graft.hosting.repo",
  "graft.hosting.repos",
  "graft.pulls.list",
  "graft.pulls.get",
  "graft.pulls.commits",
  "graft.pulls.files",
  "graft.pipelines.list",
  "graft.pipelines.get",
  "graft.pipelines.act",
  "graft.pipelines.inputs",
  "graft.pipelines.dispatch",
  "graft.pipelines.states",
  "graft.stack.list",
  "graft.stack.new",
  "graft.stack.parent",
  "graft.stack.restack",
  "graft.stack.sync",
  "graft.stack.push",
  "graft.stack.remove",
  "graft.stack.pulls",
  "graft.stack.submit",
  "graft.fixup.commits",
  "graft.fixup.commit",
  "graft.fixup.squash",
  "graft.absorb.plan",
  "graft.absorb.run",
  "graft.pulls.checks",
  "graft.issues.list",
  "graft.issues.get",
  "graft.hosting.file",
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
  /** With `GIT-R-REPO-UNTRUSTED`: the command that trusts the folder, when it is safe to paste. */
  command?: string;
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
