// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A view's JSON-RPC connection to the host, over `postMessage` to the frame's parent (the shell bridge).
 *
 * This is the small part of Croft's `@srctool/sprout` (`connectView`) that Graft's views use. That package is not
 * published yet; when it is, this file is replaced by it and nothing else changes (`Sidecar` is the only seam).
 */

import type { ErrorData } from "@srctool/graft-protocol";

/** One end of a message channel. */
export interface Transport {
  send(message: unknown): void;
  onMessage(listener: (message: unknown) => void): void;
}

/** A JSON-RPC error answer. `data.code` is Graft's `MODULE-LAYER-FUNCTION-TYPE` code when the sidecar sent it. */
export class RpcFailure extends Error {
  readonly rpcCode: number;
  readonly data: Partial<ErrorData> | undefined;

  constructor(rpcCode: number, message: string, data?: Partial<ErrorData>) {
    super(message);
    this.name = "RpcFailure";
    this.rpcCode = rpcCode;
    this.data = data;
  }

  /** The `MODULE-LAYER-FUNCTION-TYPE` code to show next to the message. */
  get code(): string {
    return this.data?.code ?? `RPC${this.rpcCode}`;
  }
}

/** The frame's parent window: the shell checks `event.source`, and this listens only to the parent. */
export function parentTransport(win: Window = window): Transport {
  const listeners: Array<(message: unknown) => void> = [];
  win.addEventListener("message", (event) => {
    if (event.source !== win.parent) return;
    for (const listener of listeners) listener(event.data);
  });
  return {
    // A sandboxed frame has an opaque origin, so the target origin is `*`; the shell checks the source.
    send: (message) => win.parent.postMessage(message, "*"),
    onMessage: (listener) => {
      listeners.push(listener);
    },
  };
}

interface Pending {
  resolve(value: unknown): void;
  reject(error: unknown): void;
}

type Handler = (params: unknown) => unknown;

export class ViewHost {
  readonly #transport: Transport;
  readonly #pending = new Map<number, Pending>();
  readonly #handlers = new Map<string, Handler>();
  #next = 1;

  constructor(transport: Transport = parentTransport()) {
    this.#transport = transport;
    transport.onMessage((message) => this.#receive(message));
    // The host starts every half with `initialize`, then `initialized`; a view has nothing to add.
    this.handle("initialize", () => ({ capabilities: {} }));
    this.handle("shutdown", () => null);
  }

  /** Answers a request, or reacts to a notification, from the host (`lifecycle.shown`, `lifecycle.saveState`). */
  handle(method: string, handler: Handler): void {
    this.#handlers.set(method, handler);
  }

  request<T = unknown>(method: string, params?: unknown): Promise<T> {
    const id = this.#next++;
    return new Promise<T>((resolve, reject) => {
      this.#pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.#transport.send({ jsonrpc: "2.0", id, method, ...(params === undefined ? {} : { params }) });
    });
  }

  #receive(message: unknown): void {
    if (typeof message !== "object" || message === null) return;
    const m = message as Record<string, unknown>;
    if (typeof m.method === "string") {
      void this.#serve(m.method, m.params, m.id);
      return;
    }
    if (typeof m.id !== "number") return;
    const pending = this.#pending.get(m.id);
    if (!pending) return;
    this.#pending.delete(m.id);
    const error = m.error as { code?: number; message?: string; data?: Partial<ErrorData> } | undefined;
    if (error) pending.reject(new RpcFailure(error.code ?? -32603, error.message ?? "Request failed", error.data));
    else pending.resolve(m.result);
  }

  async #serve(method: string, params: unknown, id: unknown): Promise<void> {
    const handler = this.#handlers.get(method);
    if (id === undefined || id === null) {
      if (handler) await Promise.resolve(handler(params)).catch(() => {});
      return;
    }
    try {
      if (!handler) throw new RpcFailure(-32601, `Method not found: ${method}`);
      const result = await handler(params);
      this.#transport.send({ jsonrpc: "2.0", id, result: result ?? null });
    } catch (error) {
      const failure = error instanceof RpcFailure ? error : new RpcFailure(-32603, String(error));
      this.#transport.send({ jsonrpc: "2.0", id, error: { code: failure.rpcCode, message: failure.message } });
    }
  }
}
