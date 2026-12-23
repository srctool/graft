// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What a view needs from the sidecar: one method call at a time, typed by `GraftMethods`. */

import type { GraftMethods } from "@srctool/graft-protocol";
import type { ViewHost } from "./host.ts";

export interface Sidecar {
  call<M extends keyof GraftMethods>(method: M, params: GraftMethods[M]["params"]): Promise<GraftMethods[M]["result"]>;
}

/** The sidecar through the host: the host forwards `sidecar.call` to the sprout's own sidecar process. */
export function hostSidecar(host: ViewHost): Sidecar {
  return {
    call: (method, params) => host.request("sidecar.call", { method, params }),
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
