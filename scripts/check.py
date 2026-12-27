#!/usr/bin/env python3
"""Layout, manifest and licence checks that CI runs on every OS (S0-1, S0-2).

Stdlib only, so it runs on a bare runner. Grows with the sprout.
"""
import json
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
REQUIRED_DIRS = [
    "crates/graft-cli",
    "crates/graft-core",
    "crates/graft-hosting",
    "crates/graft-sidecar",
    "views/shared",
    "protocol/schema",
    "tests/fixtures",
    "tests/e2e",
    "tests/croft",
    "docs",
    "plans",
]
REQUIRED_FILES = ["sprout.toml", "LICENSE", "README.md", "CHANGELOG.md"]


def check_layout(errors: list[str]) -> None:
    for name in REQUIRED_FILES:
        if not (ROOT / name).is_file():
            errors.append(f"missing file: {name}")
    for name in REQUIRED_DIRS:
        if not (ROOT / name).is_dir():
            errors.append(f"missing directory: {name}")


def check_manifest(errors: list[str]) -> None:
    try:
        manifest = tomllib.loads((ROOT / "sprout.toml").read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        errors.append(f"sprout.toml does not parse: {exc}")
        manifest = {}
    for key in ("id", "name", "version", "api", "license"):
        if key not in manifest:
            errors.append(f"sprout.toml: missing key '{key}'")
    if manifest.get("license") != "GPL-3.0-or-later":
        errors.append("sprout.toml: license must be GPL-3.0-or-later (ADR-30)")
    if not manifest.get("parts"):
        errors.append("sprout.toml: needs at least one [[parts]] entry")


def check_licence(errors: list[str]) -> None:
    licence = (ROOT / "LICENSE").read_text(encoding="utf-8", errors="replace")
    if "GNU GENERAL PUBLIC LICENSE" not in licence:
        errors.append("LICENSE is not the GPL text")


def check_protocol(errors: list[str]) -> None:
    """The schema, methods.ts and the sidecar's own list name the same methods and events (S1-9)."""
    try:
        schema = json.loads((ROOT / "protocol/schema/s1.json").read_text(encoding="utf-8"))
        source = (ROOT / "protocol/methods.ts").read_text(encoding="utf-8")
        sidecar = (ROOT / "crates/graft-sidecar/src/lib.rs").read_text(encoding="utf-8")
    except (OSError, json.JSONDecodeError) as exc:
        errors.append(f"protocol: cannot read the protocol files: {exc}")
        return

    def listed(text: str, marker: str) -> set[str]:
        start = text.find(marker)
        if start < 0:
            errors.append(f"protocol: no `{marker}` found")
            return set()
        end = text.find("]", start + len(marker))
        return set(re.findall(r'"([^"]+)"', text[start + len(marker) : end]))

    methods = set(schema.get("x-methods", {}))
    events = {name for name in schema.get("x-events", {}) if name.startswith("srctool.graft.")}
    for label, found in (
        ("methods.ts METHODS", listed(source, "export const METHODS = [")),
        ("sidecar METHODS", listed(sidecar, "pub const METHODS: &[&str] = &[")),
    ):
        if found != methods:
            errors.append(f"protocol: {label} differs from the schema: {sorted(found ^ methods)}")
    for label, found in (
        ("methods.ts EVENTS", listed(source, "export const EVENTS = [")),
        ("sidecar EVENTS", listed(sidecar, "pub const EVENTS: &[&str] = &[")),
    ):
        if found != events:
            errors.append(f"protocol: {label} differs from the schema: {sorted(found ^ events)}")
    defs = schema.get("$defs", {})
    for name, types in schema.get("x-methods", {}).items():
        for part in ("params", "result"):
            if types.get(part) not in defs:
                errors.append(f"protocol: {name} {part} names a missing definition: {types.get(part)}")
    for reference in set(re.findall(r'"\$ref":\s*"#/\$defs/([^"]+)"', json.dumps(schema))):
        if reference not in defs:
            errors.append(f"protocol: $ref to a missing definition: {reference}")


CHECKS = {
    "layout": check_layout,
    "manifest": check_manifest,
    "licence": check_licence,
    "protocol": check_protocol,
}


def main(argv: list[str]) -> int:
    """No argument runs every check (the `check` job); one name runs just that one (the `manifest` job)."""
    names = argv or list(CHECKS)
    unknown = [n for n in names if n not in CHECKS]
    if unknown:
        print(f"unknown check: {', '.join(unknown)}; choose from {', '.join(CHECKS)}")
        return 2
    errors: list[str] = []
    for name in names:
        CHECKS[name](errors)
    for error in errors:
        print(f"FAIL {error}")
    if errors:
        return 1
    print(f"ok: {', '.join(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
