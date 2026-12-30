// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The changes view's DOM. It draws the store's state and sends keys and clicks back as store calls. */

import { button, el } from "@srctool/graft-shared";
import type { Tools } from "./ignore.ts";
import type { Group, ListSection, Row } from "./model.ts";
import type { ChangesStore, Problem, State } from "./store.ts";

const rowId = (index: number) => `change-row-${index}`;

const PAGE = 10;

/** A file with changes that are not staged. A conflict is resolved, and a submodule is not a file. */
const canDiscard = (row: Row) => row.section !== "staged" && row.canToggle && !row.file.submodule;

/** Draws the store into `host` and keeps drawing as it changes. Returns a function that stops it. */
export function mountChanges(
  host: HTMLElement,
  store: ChangesStore,
  open: (row: Row) => void = () => {},
  history: () => void = () => {},
  reflog: () => void = () => {},
  tools?: Tools,
  /** Beside another sprout: the list's own actions only (#330). */
  companion = false,
  trace?: (row: Row, what: "blame" | "history") => void,
  /** Makes a repository in this folder, which is not one. */
  create?: () => void,
  /** Where Undo, Redo and Refresh go: the top bar. Without it they head the list's own buttons. */
  quick?: HTMLElement,
  /** Opens a page whose left panel section shows only when it holds something. */
  page: (query: string) => void = () => {},
): () => void {
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  const toolbar = el("div", { class: "toolbar", attrs: { role: "toolbar", "aria-label": "Changes" } });
  const problem = el("div", { class: "problem-slot" });
  const review = el("div", { class: "review-slot" });
  const list = el("div", {
    class: "list",
    attrs: { role: "listbox", tabindex: "0", "aria-label": "Changed files", "aria-orientation": "vertical" },
  });
  const confirm = el("div", { class: "confirm-slot" });
  host.replaceChildren(toolbar, review, problem, confirm, list, status);

  // The toolbar's buttons are made once and only enabled or disabled: a click that lands while the list reloads
  // (the window gaining focus triggers one) would be lost if the button under the pointer were replaced.
  const refresh = button("⟳", "Refresh changes", () => void store.load());
  refresh.title = "Refresh changes";
  /** Stage all and Unstage all sit on their group's heading, made once like the buttons above the list. */
  const headingButtons = new Map<string, HTMLButtonElement>();
  const allButton = (section: "staged" | "unstaged", group: Group) => {
    const key = `${section} ${group.key}`;
    let b = headingButtons.get(key);
    if (!b) {
      const word = section === "unstaged" ? "Stage all" : "Unstage all";
      const where = group.root === "" ? "" : ` in ${group.root}`;
      b = button(word, `${word} changes${where}`, () => void store.all(section, group.key));
      headingButtons.set(key, b);
    }
    b.disabled = store.state.busy;
    return b;
  };
  const mode = button("Changelists", "Changelists", () => {
    if (!store.state.lists?.enabled) void store.setMode(true);
    else askMode();
  });
  const newList = button("New list", "New changelist", () => askName("New changelist", "", (n) => store.createList(n)));
  /** The dialogs of Ignore and Clean take the place of a question, and reload the list when they close. */
  const closeTool = () => {
    confirm.replaceChildren();
    list.focus();
    void store.load();
  };
  const askIgnore = (row: Row) => {
    asking = null;
    tools?.ignore(confirm, row.file, closeTool);
  };
  const clean = button("Clean…", "Delete untracked files", () => {
    asking = null;
    tools?.clean(confirm, closeTool);
  });
  clean.hidden = !tools;
  const edit = button("Ignore files…", "Edit the ignore files", () => {
    asking = null;
    tools?.edit(confirm, closeTool);
  });
  edit.hidden = !tools;
  const manage = button("Branches and tags…", "Branches and tags", () => {
    asking = null;
    tools?.refs?.(confirm, closeTool);
  });
  manage.hidden = !tools?.refs;
  const openStash = () => {
    asking = null;
    tools?.stash?.(confirm, closeTool);
  };
  const stash = button("Stash…", "Stash changes", openStash);
  stash.hidden = !tools?.stash;
  const openShelf = () => {
    asking = null;
    tools?.shelf?.(confirm, closeTool);
  };
  const shelve = button("Shelve…", "Shelve changes", openShelf);
  shelve.hidden = !tools?.shelf;
  const fixup = button("Fixup…", "Fixup and absorb", () => {
    asking = null;
    tools?.fixup?.(confirm, closeTool);
  });
  fixup.hidden = !tools?.fixup;
  const patches = button("Patches…", "Make or apply a patch", () => {
    asking = null;
    tools?.patches?.(confirm, closeTool);
  });
  patches.hidden = !tools?.patches;
  const config = button("Config…", "Edit the git configuration", () => {
    asking = null;
    tools?.config?.(confirm, closeTool);
  });
  config.hidden = !tools?.config;
  const rewrite = button("Rewrite history…", "Rewrite history", () => {
    asking = null;
    tools?.rewrite?.(confirm, closeTool);
  });
  rewrite.hidden = !tools?.rewrite;
  const openProfile = () => {
    asking = null;
    tools?.profile?.(confirm, closeTool);
  };
  const profile = button("Profiles…", "Profiles", openProfile);
  profile.hidden = !tools?.profile;
  const ssh = button("SSH keys…", "SSH keys", () => {
    asking = null;
    tools?.ssh?.(confirm, closeTool);
  });
  ssh.hidden = !tools?.ssh;
  const worktrees = button("Worktrees…", "Worktrees", () => {
    asking = null;
    tools?.worktrees?.(confirm, closeTool);
  });
  worktrees.hidden = !tools?.worktrees;
  const submodules = button("Submodules…", "Submodules", () => {
    asking = null;
    tools?.submodules?.(confirm, closeTool);
  });
  submodules.hidden = !tools?.submodules;
  // Mod+Alt+S, Mod+Alt+H and Mod+Alt+P, wherever the focus is in the view.
  host.ownerDocument.addEventListener("keydown", (event) => {
    if (!(event.metaKey || event.ctrlKey) || !event.altKey) return;
    const keys: Record<string, () => void> = { KeyS: openStash, KeyH: openShelf, KeyP: openProfile };
    const run = keys[event.code];
    if (run && tools) {
      event.preventDefault();
      run();
    }
  });
  const undo = button("↶", "Undo", () => void store.history("undo"));
  const redo = button("↷", "Redo", () => void store.history("redo"));
  // Mod+Z and Mod+Shift+Z, unless a text field has the keyboard: there they undo typing.
  const shortcuts = (event: KeyboardEvent) => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey || event.key.toLowerCase() !== "z") return;
    const at = event.target;
    if (at instanceof HTMLElement && (at.isContentEditable || at.matches("input, textarea, select"))) return;
    event.preventDefault();
    void store.history(event.shiftKey ? "redo" : "undo");
  };
  host.ownerDocument.addEventListener("keydown", shortcuts);
  // Everything that is not used all the time sits in one menu, named by what it works on.
  const menu = el("div", { class: "more-menu", attrs: { role: "group", "aria-label": "More actions" } });
  menu.hidden = true;
  const more = button("⋯", "More actions", () => showMenu(Boolean(menu.hidden)));
  more.className = "more";
  more.title = "More actions";
  more.setAttribute("aria-expanded", "false");
  const showMenu = (show: boolean) => {
    menu.hidden = !show;
    more.setAttribute("aria-expanded", String(show));
  };
  const menuGroup = (title: string, buttons: HTMLElement[]) =>
    el("div", { class: "more-group", attrs: { role: "group", "aria-label": title } }, [
      el("span", { class: "more-title", text: title, attrs: { "aria-hidden": "true" } }),
      ...buttons,
    ]);
  // A choice closes the menu; its own handler has run by then.
  menu.addEventListener("click", (event) => {
    if ((event.target as HTMLElement).closest("button")) showMenu(false);
  });
  const outside = (event: Event) => {
    if (!menu.hidden && !menu.contains(event.target as Node) && event.target !== more) showMenu(false);
  };
  const closeOnEscape = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || menu.hidden) return;
    event.preventDefault();
    event.stopPropagation();
    showMenu(false);
    more.focus();
  };
  host.ownerDocument.addEventListener("pointerdown", outside);
  // The whole view listens: WebKit leaves the focus where it was when a button is clicked.
  host.ownerDocument.addEventListener("keydown", closeOnEscape);
  if (companion) toolbar.append(stash, shelve, mode, newList);
  else {
    menu.append(
      menuGroup("Changes", [shelve, mode, button("Local history", "Local history", history), patches, edit, clean]),
      menuGroup("History", [
        fixup,
        rewrite,
        button("Reflog", "Reflog", reflog),
        button("Bisect…", "Bisect", () => page("bisect=open")),
      ]),
      menuGroup("Repository", [
        manage,
        button("Stacked branches…", "Stacked branches", () => page("stacks=open")),
        worktrees,
        button("New agent task…", "New agent task", () => page("agents=open&new=1")),
        submodules,
        config,
        profile,
        ssh,
      ]),
    );
    if (quick) quick.replaceChildren(undo, redo, refresh);
    toolbar.append(...(quick ? [] : [undo, redo, refresh]), stash, newList, more, menu);
  }
  /** The row "Discard" asks about. */
  let asking: string | null = null;
  const ask = (row: Row | null) => {
    asking = row?.key ?? null;
    if (!row) {
      confirm.replaceChildren();
      return;
    }
    const what = row.letter === "?" ? "Delete" : "Discard the changes to";
    confirm.replaceChildren(
      el("div", { class: "review", attrs: { role: "alertdialog", "aria-label": "Discard changes" } }, [
        el("span", { text: `${what} ${row.name}? A copy is kept in Local history.` }),
        button("Discard", `Discard ${row.name}`, () => {
          ask(null);
          list.focus();
          void store.discard(row.key);
        }),
        button("Cancel", "Cancel", () => {
          ask(null);
          list.focus();
        }),
      ]),
    );
  };
  /** A question above the list, with its own Cancel. */
  const question = (label: string, content: Node[]) => {
    asking = null;
    const cancel = button("Cancel", "Cancel", () => {
      confirm.replaceChildren();
      list.focus();
    });
    confirm.replaceChildren(
      el("div", { class: "review", attrs: { role: "alertdialog", "aria-label": label } }, [...content, cancel]),
    );
  };
  const done = (job: () => Promise<void>) => () => {
    confirm.replaceChildren();
    list.focus();
    void job();
  };
  const askMode = () =>
    question("Leave changelists", [
      el("span", { text: "Back to staged and unstaged. Stage the active list's files?" }),
      button(
        "Stage them",
        "Stage them",
        done(() => store.setMode(false, true)),
      ),
      button(
        "Leave unstaged",
        "Leave unstaged",
        done(() => store.setMode(false, false)),
      ),
    ]);
  const askName = (label: string, name: string, use: (name: string) => Promise<void>) => {
    const input = el("input", { attrs: { type: "text", "aria-label": "Changelist name", autocomplete: "off" } });
    input.value = name;
    const save = () => {
      if (input.value.trim() === "") return;
      done(() => use(input.value.trim()))();
    };
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") save();
    });
    question(label, [input, button("Save", "Save name", save)]);
    input.focus();
  };
  const askMove = (row: Row) => {
    const lists = store.state.lists?.lists ?? [];
    const pick = el(
      "select",
      { attrs: { "aria-label": "Move to changelist" } },
      lists
        .filter((l) => l.id !== row.listId)
        .map((l) => el("option", { text: l.name, attrs: { value: String(l.id) } })),
    );
    if (pick.options.length === 0) {
      question("Move file", [el("span", { text: "There is only one changelist. Make another with New list." })]);
      return;
    }
    question("Move file", [
      el("span", { text: `Move ${row.name} to` }),
      pick,
      button(
        "Move",
        `Move ${row.name}`,
        done(() => store.moveToList(row.key, Number(pick.value))),
      ),
    ]);
    pick.focus();
  };
  let drawn: Pick<State, "phase" | "groups" | "cursor" | "failure" | "excluded"> | null = null;
  let shownError: unknown = null;

  list.addEventListener("keydown", (event) => {
    // A button or radio in a list's heading handles its own keys.
    if (event.target !== list || event.altKey || event.metaKey || event.ctrlKey) return;
    const handled = ((): boolean => {
      switch (event.key) {
        case "ArrowDown":
          store.move("next");
          return true;
        case "ArrowUp":
          store.move("previous");
          return true;
        case "PageDown":
          store.move("next", PAGE);
          return true;
        case "PageUp":
          store.move("previous", PAGE);
          return true;
        case "Home":
          store.move("first");
          return true;
        case "End":
          store.move("last");
          return true;
        case "Delete":
        case "Backspace": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row && canDiscard(row)) ask(row);
          return true;
        }
        case "b":
        case "h": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row && row.letter !== "?") trace?.(row, event.key === "b" ? "blame" : "history");
          return true;
        }
        case "i": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row?.letter === "?") askIgnore(row);
          return true;
        }
        case "m": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row?.section === "list") askMove(row);
          return true;
        }
        case " ":
          void store.toggle();
          return true;
        case "Enter": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row) open(row);
          return true;
        }
        default:
          return false;
      }
    })();
    if (handled) event.preventDefault();
  });

  function showProblem(p: Problem, retry: (() => void) | null, dismiss: (() => void) | null): HTMLElement {
    const output = el("pre", { class: "output", text: p.detail ?? "", attrs: { hidden: "" } });
    const actions = el("div", { class: "actions" });
    if (retry) actions.append(button("Retry", "Retry", retry));
    if (p.detail) {
      const show = button("Show output", "Show output", () => {
        const hidden = output.toggleAttribute("hidden");
        show.textContent = hidden ? "Show output" : "Hide output";
      });
      actions.append(show);
    }
    if (dismiss) actions.append(button("Dismiss", "Dismiss", dismiss));
    return el("div", { class: "problem", attrs: { role: "alert" } }, [
      el("p", { text: p.message }),
      el("p", { class: "code", text: p.code }),
      actions,
      output,
    ]);
  }

  /** Ticked: what the next commit takes. */
  const included = (row: Row) =>
    row.section === "list" ? !store.state.excluded.has(row.key) : row.section === "staged";

  function rowNode(row: Row, index: number, active: boolean): HTMLElement {
    const node = el(
      "div",
      {
        class: `row${active ? " active" : ""}`,
        attrs: {
          id: rowId(index),
          role: "option",
          "aria-selected": String(active),
          ...(row.canToggle ? { "aria-checked": String(included(row)) } : {}),
          "aria-label": `${row.name}, ${row.label}`,
          "data-path": row.file.path,
          "data-section": row.section,
        },
      },
      [
        el("span", {
          class: `letter letter-${row.letter === "?" ? "q" : row.letter}`,
          text: row.letter,
          attrs: { title: row.label, "aria-hidden": "true" },
        }),
        el("span", { class: "name", text: row.name, attrs: { "aria-hidden": "true" } }),
        el("span", { class: "dir", text: row.dir, attrs: { "aria-hidden": "true" } }),
      ],
    );
    if (row.canToggle) {
      // Mouse only: the keyboard path is Space on the row, so the box is not another stop for a screen reader.
      let what = row.section === "staged" ? "Unstage" : "Stage";
      if (row.section === "list") what = included(row) ? "Leave out of the commit" : "Include in the commit";
      const tick = el("input", {
        class: "include",
        attrs: { type: "checkbox", tabindex: "-1", "aria-hidden": "true", title: `${what}: ${row.name}` },
      });
      tick.checked = included(row);
      tick.addEventListener("click", (event) => {
        event.stopPropagation();
        // The store decides; the list is drawn again from what it says.
        event.preventDefault();
        void store.toggle(row.key);
      });
      node.prepend(tick);
    }
    if (row.section === "list") {
      const move = el("button", {
        class: "act",
        text: "⇄",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `Move ${row.name} to another list` },
      });
      move.addEventListener("click", (event) => {
        event.stopPropagation();
        askMove(row);
      });
      node.append(move);
    }
    if (row.letter === "U") {
      // Enter on the row opens the merge editor, which has these two as well.
      const act = (text: string, title: string, run: () => void) => {
        const b = el("button", {
          class: "act resolve",
          text,
          attrs: { type: "button", tabindex: "-1", "aria-label": `${title}: ${row.name}`, title },
        });
        b.addEventListener("click", (event) => {
          event.stopPropagation();
          run();
        });
        node.append(b);
      };
      act("Ours", "Resolve with ours", () => void store.resolve(row.key, "ours"));
      act("Theirs", "Resolve with theirs", () => void store.resolve(row.key, "theirs"));
      act("Merge…", "Open the merge editor", () => open(row));
    }
    if (tools && row.letter === "?") {
      // Mouse only, like the buttons around it: I on the row is the keyboard path.
      const skip = el("button", {
        class: "act",
        text: "⊘",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `Ignore ${row.name}` },
      });
      skip.addEventListener("click", (event) => {
        event.stopPropagation();
        askIgnore(row);
      });
      node.append(skip);
    }
    if (trace && row.letter !== "?") {
      // Mouse only: B and H on the row are the keyboard path.
      const past = el("button", {
        class: "act",
        text: "◷",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `File history of ${row.name}` },
      });
      past.addEventListener("click", (event) => {
        event.stopPropagation();
        trace(row, "history");
      });
      node.append(past);
    }
    if (canDiscard(row)) {
      // Mouse only, like the button above: Delete on the row is the keyboard path.
      const undo = el("button", {
        class: "act",
        text: "↶",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `Discard ${row.name}` },
      });
      undo.addEventListener("click", (event) => {
        event.stopPropagation();
        ask(row);
      });
      node.append(undo);
    }
    node.addEventListener("click", () => {
      store.setCursor(row.key);
      list.focus();
    });
    node.addEventListener("dblclick", () => open(row));
    return node;
  }

  function section(
    title: string,
    id: string,
    rows: Row[],
    all: Row[],
    active: string | null,
    act: HTMLElement | null,
  ): HTMLElement {
    const heading = el("div", { class: "section-head" }, [
      el("span", { text: `${title} ${rows.length}`, attrs: { id } }),
      ...(act ? [act] : []),
    ]);
    const children = rows.map((row) => rowNode(row, all.indexOf(row), row.key === active));
    return el(
      "div",
      { class: "section", attrs: { role: "group", "aria-labelledby": id, "data-section": title.toLowerCase() } },
      [heading, ...children],
    );
  }

  function listNode(s: ListSection, index: number, state: State): HTMLElement {
    const { list: l, rows } = s;
    const id = `list-${index}-${l.id}`;
    const active = el("input", {
      attrs: { type: "radio", name: `active-list-${index}`, "aria-label": `Make ${l.name} the active changelist` },
    });
    active.checked = state.lists?.active === l.id;
    active.addEventListener("change", () => void store.activateList(l.id));
    const head = el("div", { class: "section-head list-head" }, [
      active,
      el("span", { class: "list-name", text: `${l.name} ${rows.length}`, attrs: { id } }),
      button("Rename", `Rename ${l.name}`, () =>
        askName("Rename changelist", l.name, (n) => store.renameList(l.id, n)),
      ),
    ]);
    // Default is the one with id 0: it is always there.
    if (l.id !== 0) head.append(button("Delete", `Delete the list ${l.name}`, () => void store.deleteList(l.id)));
    if (rows.length > 0) {
      head.append(
        button("Discard", `Discard the changes in ${l.name}`, () =>
          question("Discard changelist", [
            el("span", {
              text: `Discard every change in ${l.name} (${rows.length})? A copy is kept in Local history.`,
            }),
            button(
              "Discard",
              "Discard them",
              done(() => store.discardList(l.id)),
            ),
          ]),
        ),
      );
    }
    return el("div", { class: "section", attrs: { role: "group", "aria-labelledby": id, "data-section": "list" } }, [
      head,
      ...rows.map((row) => rowNode(row, state.rows.indexOf(row), row.key === state.cursor)),
    ]);
  }

  /** The companion keeps its headings bare, and a group with nothing to tick has no button. */
  const allOf = (section: "staged" | "unstaged", group: Group) =>
    !companion && group[section].some((r) => r.canToggle) ? allButton(section, group) : null;

  function groupNode(group: Group, index: number, many: boolean, state: State): HTMLElement[] {
    const nodes: HTMLElement[] = [];
    if (many)
      nodes.push(
        el("div", {
          class: "group-head",
          text: group.root === "" ? "Repository" : [group.root, group.on].filter(Boolean).join(": "),
          attrs: { role: "presentation" },
        }),
      );
    if (group.root !== "" && group.staged.length > 0 && tools?.commitCopy) {
      const commit = button("Commit…", `Commit in ${group.root}`, () => {
        asking = null;
        tools?.commitCopy?.(confirm, closeTool, group);
      });
      nodes.push(commit);
    }
    if (group.lists) return [...nodes, ...group.lists.map((s) => listNode(s, index, state))];
    if (group.staged.length > 0)
      nodes.push(section("Staged", `staged-${index}`, group.staged, state.rows, state.cursor, allOf("staged", group)));
    if (group.unstaged.length > 0)
      nodes.push(
        section("Unstaged", `unstaged-${index}`, group.unstaged, state.rows, state.cursor, allOf("unstaged", group)),
      );
    return nodes;
  }

  function render(state: State): void {
    refresh.disabled = state.busy;
    for (const b of headingButtons.values()) b.disabled = state.busy;
    for (const [node, name, word] of [
      [undo, state.undo, "Undo"],
      [redo, state.redo, "Redo"],
    ] as const) {
      node.disabled = state.busy || name === null;
      const label = name ? `${word} ${name}` : word;
      node.title = label;
      node.setAttribute("aria-label", label);
    }
    const listed = state.lists?.enabled ?? false;
    mode.setAttribute("aria-pressed", String(listed));
    mode.disabled = state.busy || state.phase !== "ready";
    newList.disabled = state.busy;
    newList.hidden = !listed;

    if (shownError !== state.actionError) {
      shownError = state.actionError;
      problem.replaceChildren(
        ...(state.actionError ? [showProblem(state.actionError, null, () => store.dismissActionError())] : []),
      );
    }
    const reviewKey = state.review ? `${state.review.asked}/${state.review.shown}` : "";
    if (review.dataset.key !== reviewKey) {
      review.dataset.key = reviewKey;
      const r = state.review;
      review.replaceChildren(
        ...(r
          ? [
              el("div", { class: "review", attrs: { role: "status" } }, [
                el("span", {
                  text:
                    r.shown === r.asked
                      ? `Reviewing ${r.asked} ${r.asked === 1 ? "file" : "files"} from a chat.`
                      : `Reviewing ${r.asked} files from a chat: ${r.shown} still ${r.shown === 1 ? "has" : "have"} changes.`,
                }),
                button("Show all changes", "Show all changes", () => void store.review(null)),
              ]),
            ]
          : []),
      );
    }
    list.setAttribute("aria-busy", String(state.busy || state.phase === "loading"));
    status.textContent = state.notice ?? "";

    // Draw the list only when what it shows changed.
    if (
      drawn &&
      drawn.phase === state.phase &&
      drawn.groups === state.groups &&
      drawn.cursor === state.cursor &&
      drawn.failure === state.failure &&
      drawn.excluded === state.excluded
    )
      return;
    const { phase, groups, cursor, failure, excluded } = state;
    drawn = { phase, groups, cursor, failure, excluded };
    if (asking && !state.rows.some((r) => r.key === asking)) ask(null);
    list.removeAttribute("aria-activedescendant");

    if (state.phase === "loading") {
      list.replaceChildren(
        ...Array.from({ length: 6 }, () =>
          el("div", { class: "row skeleton", attrs: { "aria-hidden": "true" } }, [el("span", { class: "bar" })]),
        ),
      );
    } else if (state.phase === "failed" && state.failure) {
      list.replaceChildren(showProblem(state.failure, () => void store.load(), null));
    } else if (state.phase === "notRepo") {
      list.replaceChildren(
        el("p", { class: "empty", text: "This folder isn't a Git repository, so there are no changes to show." }),
        ...(create ? [el("div", { class: "setup-start" }, [button("New repository…", "New repository", create)])] : []),
      );
    } else if (state.rows.length === 0 && !state.groups.some((g) => g.lists)) {
      list.replaceChildren(
        el("p", { class: "empty", text: "No changes in the working tree. Edit a file and it shows up here." }),
      );
    } else {
      const many = state.groups.length > 1;
      list.replaceChildren(...state.groups.flatMap((g, i) => groupNode(g, i, many, state)));
      const at = state.rows.findIndex((r) => r.key === state.cursor);
      if (at >= 0) {
        list.setAttribute("aria-activedescendant", rowId(at));
        document.getElementById(rowId(at))?.scrollIntoView({ block: "nearest" });
      }
    }
  }

  render(store.state);
  const unsubscribe = store.subscribe(render);
  return () => {
    host.ownerDocument.removeEventListener("keydown", shortcuts);
    host.ownerDocument.removeEventListener("pointerdown", outside);
    host.ownerDocument.removeEventListener("keydown", closeOnEscape);
    unsubscribe();
  };
}
