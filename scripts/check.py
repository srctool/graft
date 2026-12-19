#!/usr/bin/env python3
"""Layout, manifest and licence checks that CI runs on every OS (S0-1, S0-2).

Stdlib only, so it runs on a bare runner. Grows with the sprout.
"""
import pathlib
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
REQUIRED_DIRS = [
    "crates/graft-core",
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


def main() -> int:
    errors = []
    for name in REQUIRED_FILES:
        if not (ROOT / name).is_file():
            errors.append(f"missing file: {name}")
    for name in REQUIRED_DIRS:
        if not (ROOT / name).is_dir():
            errors.append(f"missing directory: {name}")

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

    licence = (ROOT / "LICENSE").read_text(encoding="utf-8", errors="replace")
    if "GNU GENERAL PUBLIC LICENSE" not in licence:
        errors.append("LICENSE is not the GPL text")

    for error in errors:
        print(f"FAIL {error}")
    if errors:
        return 1
    print("ok: layout, manifest and licence")
    return 0


if __name__ == "__main__":
    sys.exit(main())
