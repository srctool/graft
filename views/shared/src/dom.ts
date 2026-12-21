// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** Small DOM helpers the views share. */

export type Props = { class?: string; text?: string; attrs?: Record<string, string> };

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Props = {},
  children: Node[] = [],
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (props.class) node.className = props.class;
  if (props.text !== undefined) node.textContent = props.text;
  for (const [name, value] of Object.entries(props.attrs ?? {})) node.setAttribute(name, value);
  for (const child of children) node.append(child);
  return node;
}

/** A text button with an explicit accessible name. */
export function button(text: string, label: string, run: () => void): HTMLButtonElement {
  const b = el("button", { text, attrs: { type: "button", "aria-label": label } });
  b.addEventListener("click", run);
  return b;
}
