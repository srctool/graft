// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Which project a view shows. Croft's host owns projects; the selected tab's project is the active one (S1-18).
 * A view asks once (`projects.active`) and then listens to the host's `project.activated` and `project.closed`
 * events, so the panels can follow a project switch without reopening.
 *
 * The one thing a view must get right is the race: an answer to a request made for project A can arrive after the
 * user switched to B. Every change bumps a generation, and a {@link Token} taken before the request says afterwards
 * whether that answer is still wanted.
 */

import { onHostEvent, PROJECT_ACTIVATED } from "./events.ts";
import type { ViewHost } from "./host.ts";

/** Croft's host topic for a project that was closed; its payload is the `Project`, `{ id, name }`. */
export const PROJECT_CLOSED = "project.closed";

/** The project a view shows: its id, its name when the host gave one, and the root the sidecar is opened with. */
export interface ActiveProject {
  readonly id: string;
  readonly name: string | null;
  /** `croft://local/<id>/`: the sidecar asks the host (`fs.localPath`) for the folder behind it. */
  readonly root: string;
}

/** One change of the active project, handed to subscribers. `project` is null when no project is open. */
export interface ProjectChange {
  readonly generation: number;
  readonly project: ActiveProject | null;
}

/** Taken before a request; `isCurrent()` says after it whether the active project is still the one it was made for. */
export interface Token {
  readonly generation: number;
  isCurrent(): boolean;
}

/** The root `croft://local/<id>/` of a project id. */
export function projectRoot(id: string): string {
  return `croft://local/${encodeURIComponent(id)}/`;
}

/** The project a host payload (`{ id, name }`) names, or null for anything else. */
export function projectOf(payload: unknown): ActiveProject | null {
  const p = payload as { id?: unknown; name?: unknown } | null;
  if (typeof p?.id !== "string" || p.id === "") return null;
  return { id: p.id, name: typeof p.name === "string" ? p.name : null, root: projectRoot(p.id) };
}

type Listener = (change: ProjectChange) => void;

export class ProjectContext {
  readonly #host: ViewHost;
  readonly #listeners = new Set<Listener>();
  #current: ActiveProject | null = null;
  #generation = 0;
  #started: Promise<ActiveProject | null> | null = null;

  constructor(host: ViewHost) {
    this.#host = host;
  }

  /** The active project now, or null when none is open or `start` has not answered yet. */
  get current(): ActiveProject | null {
    return this.#current;
  }

  get generation(): number {
    return this.#generation;
  }

  /**
   * Asks the host for the active project and starts following it. Listens before asking, so a switch that happens
   * while the question is in flight is not lost: the event wins over the older answer. Safe to call twice.
   */
  start(): Promise<ActiveProject | null> {
    this.#started ??= this.#start();
    return this.#started;
  }

  async #start(): Promise<ActiveProject | null> {
    onHostEvent(this.#host, PROJECT_ACTIVATED, (payload) => {
      const project = projectOf(payload);
      if (project) this.#set(project);
    });
    // The closed project may have been the active one, and the host does not say which comes next: ask again.
    onHostEvent(this.#host, PROJECT_CLOSED, (payload) => {
      const closed = projectOf(payload);
      if (closed && closed.id === this.#current?.id) void this.#refresh(false);
    });
    await this.#refresh(true);
    return this.#current;
  }

  /** Asks the host again, for a view it sends no events to. A change reaches the subscribers as an event's would. */
  refresh(): Promise<void> {
    return this.#refresh(false);
  }

  /** Calls `listener` on every change of the active project, not for the project `start` found. */
  subscribe(listener: Listener): () => void {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  /** A token for the project active now. */
  token(): Token {
    const generation = this.#generation;
    return { generation, isCurrent: () => this.#generation === generation };
  }

  /** `initial`: the answer to `start`'s question, which finds the project rather than changes it. */
  async #refresh(initial: boolean): Promise<void> {
    const token = this.token();
    let active: ActiveProject | null;
    try {
      const answer = await this.#host.request<{ project?: unknown }>("projects.active");
      active = projectOf(answer?.project);
    } catch {
      // A host that can't say leaves the view as it is; the next event or the next focus tries again.
      return;
    }
    // A switch that arrived while the question was in flight is newer than this answer.
    if (!token.isCurrent()) return;
    this.#set(active, initial);
  }

  #set(next: ActiveProject | null, quiet = false): void {
    if (next?.id === this.#current?.id && (next === null) === (this.#current === null)) {
      // The same project again (a second event for the tab, or the answer after the event): nothing changed.
      if (next && this.#current && next.name !== this.#current.name) this.#current = next;
      return;
    }
    this.#current = next;
    this.#generation += 1;
    if (quiet) return;
    const change: ProjectChange = { generation: this.#generation, project: next };
    for (const listener of [...this.#listeners]) listener(change);
  }
}
