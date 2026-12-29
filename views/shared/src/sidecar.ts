// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What a view needs from the sidecar: one method call at a time, typed by `GraftMethods`. */

import type { GraftMethods } from "@srctool/graft-protocol";
import { RpcFailure, type ViewHost } from "./host.ts";
import { showTrust } from "./trust.ts";

export interface Sidecar {
  call<M extends keyof GraftMethods>(method: M, params: GraftMethods[M]["params"]): Promise<GraftMethods[M]["result"]>;
}

/** The sidecar through the host: the host forwards `sidecar.call` to the sprout's own sidecar process. */
export function hostSidecar(host: ViewHost): Sidecar {
  return {
    async call(method, params) {
      try {
        return await host.request("sidecar.call", { method, params });
      } catch (error) {
        if (error instanceof RpcFailure && error.code === "GIT-R-REPO-UNTRUSTED") {
          const command = error.data?.command;
          if (typeof command === "string") showTrust(host, command);
        }
        throw error;
      }
    },
  };
}

/** A sidecar that opens the session (`graft.open`) once, before its first call: a part of a view may be used before the list has loaded. */
export function opening(sidecar: Sidecar, root: string): Sidecar {
  let opened: Promise<unknown> | null = null;
  return {
    async call(method, params) {
      opened ??= sidecar.call("graft.open", { root }).catch((error) => {
        opened = null;
        throw error;
      });
      await opened;
      return sidecar.call(method, params);
    },
  };
}
